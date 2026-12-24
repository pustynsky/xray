use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;

use serde::Serialize;
use serde_json::{Value, json};

use super::{HandlerContext, WorkspaceStatus, current_content_build_failure};
use crate::{clean_path, is_inside_git_dir, path_eq, path_identity_key};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ReadStatus {
    Readable,
    OutsideWorkspace,
    NotFound,
    NotRegularFile,
    TooLarge,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Status {
    NotReady,
    Disabled,
    Failed,
    Ready,
    Stale,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Rules {
    hidden: bool,
    no_ignore: bool,
    respect_git_exclude: bool,
}

struct Tier {
    status: Status,
    members: HashSet<PathBuf>,
    extensions: Vec<String>,
    rules: Option<Rules>,
}

impl Tier {
    fn unavailable(status: Status) -> Self {
        Self { status, members: HashSet::new(), extensions: Vec::new(), rules: None }
    }

    fn published(stale: bool, rules: Rules, extensions: &[String]) -> Self {
        Self {
            status: if stale { Status::Stale } else { Status::Ready },
            members: HashSet::new(),
            extensions: extensions.to_vec(),
            rules: Some(rules),
        }
    }

    fn describe(
        &self,
        key: &Path,
        read: ReadStatus,
        extension_supported: bool,
        reads_bytes: bool,
        rule_exclusion: impl FnOnce(Rules) -> Option<&'static str>,
    ) -> Value {
        let (indexed, reason) = if read == ReadStatus::OutsideWorkspace {
            (Some(false), Some("outsideWorkspace"))
        } else if let Some(rules) = self.rules {
            if self.members.contains(key) {
                (Some(true), None)
            } else {
                let reason = if is_inside_git_dir(key) {
                    "insideGitDir"
                } else if !extension_supported {
                    "extensionNotIndexed"
                } else if read == ReadStatus::NotFound {
                    "notFound"
                } else if let Some(exclusion) = rule_exclusion(rules) {
                    exclusion
                } else if reads_bytes && read == ReadStatus::Failed {
                    "readFailure"
                } else if reads_bytes && read == ReadStatus::TooLarge {
                    "fileTooLarge"
                } else if reads_bytes && read == ReadStatus::NotRegularFile {
                    "notRegularFile"
                } else {
                    "notInIndex"
                };
                (Some(false), Some(reason))
            }
        } else {
            let reason = match self.status {
                Status::Disabled => "indexDisabled",
                Status::Failed => "indexUnavailable",
                _ => "indexNotReady",
            };
            (None, Some(reason))
        };
        let mut output = json!({"indexed": indexed, "status": self.status});
        if let Some(reason) = reason {
            output["reason"] = json!(reason);
        }
        output
    }
}

fn content_tier(ctx: &HandlerContext, root: &str, keys: &HashSet<PathBuf>) -> Tier {
    let not_ready = || Tier::unavailable(if current_content_build_failure(ctx).is_some() {
        Status::Failed
    } else {
        Status::NotReady
    });
    if !ctx.content_ready.load(Ordering::Acquire) {
        return not_ready();
    }
    let Ok(index) = ctx.index.read() else {
        return Tier::unavailable(Status::Failed);
    };
    if !ctx.content_ready.load(Ordering::Acquire) || !path_eq(&index.root, root) {
        drop(index);
        return not_ready();
    }
    let mut tier = Tier::published(
        ctx.content_building.load(Ordering::Acquire) || index.is_stale() || index.worker_panics > 0,
        Rules { hidden: index.hidden, no_ignore: index.no_ignore, respect_git_exclude: index.respect_git_exclude },
        &index.extensions,
    );
    if let Some(by_path) = &index.path_to_id {
        tier.members.extend(keys.iter().filter(|key| by_path.contains_key(*key)).cloned());
    } else {
        tier.members.extend(index.files.iter().filter(|file| !file.is_empty())
            .map(|file| path_identity_key(Path::new(file))).filter(|key| keys.contains(key)));
    }
    tier
}

fn definition_tier(ctx: &HandlerContext, root: &str, keys: &HashSet<PathBuf>) -> Tier {
    let Some(index) = &ctx.def_index else {
        return Tier::unavailable(Status::Disabled);
    };
    if !ctx.def_ready.load(Ordering::Acquire) {
        return Tier::unavailable(Status::NotReady);
    }
    let Ok(index) = index.read() else {
        return Tier::unavailable(Status::Failed);
    };
    if !ctx.def_ready.load(Ordering::Acquire) || !path_eq(&index.root, root) {
        return Tier::unavailable(Status::NotReady);
    }
    let mut tier = Tier::published(
        ctx.def_building.load(Ordering::Acquire) || index.worker_panics > 0 || index.freshness_reason().is_some(),
        Rules { hidden: true, no_ignore: false, respect_git_exclude: index.respect_git_exclude },
        &index.extensions,
    );
    for key in keys {
        // Bulk builds assign path IDs before reading. A successful zero-symbol
        // parse has an empty-file record (bulk) or an input fingerprint (incremental).
        if let Some((stored_path, file_id)) = index.path_to_id.get_key_value(key)
            && (index.file_index.contains_key(file_id)
                || index.input_fingerprints.contains_key(&crate::definitions::definition_input_key(stored_path))
                || index.empty_file_ids.iter().any(|(id, _)| id == file_id))
        {
            tier.members.insert(key.clone());
        }
    }
    tier
}

fn file_list_tier(ctx: &HandlerContext, root: &str, keys: &HashSet<PathBuf>) -> Tier {
    let Ok(building) = ctx.file_index_build_gate.building.lock() else {
        return Tier::unavailable(Status::Failed);
    };
    let Ok(index) = ctx.file_index.read() else {
        return Tier::unavailable(Status::Failed);
    };
    let stale = *building || ctx.file_index_dirty.load(Ordering::Relaxed);
    drop(building);
    let Some(index) = index.as_ref().filter(|idx| path_eq(&idx.root, root)) else {
        return Tier::unavailable(Status::NotReady);
    };
    let mut tier = Tier::published(
        stale,
        Rules { hidden: index.hidden, no_ignore: index.no_ignore, respect_git_exclude: index.respect_git_exclude },
        &[],
    );
    tier.members.extend(index.entries.iter().map(|entry| path_identity_key(Path::new(&entry.path)))
        .filter(|key| keys.contains(key)));
    tier
}

struct RuleProbe<'a> {
    root: &'a str,
    keys: &'a HashSet<PathBuf>,
    ancestors: HashSet<PathBuf>,
    walks: HashMap<Option<Rules>, Option<HashSet<PathBuf>>>,
}

impl RuleProbe<'_> {
    fn exclusion(&mut self, rules: Rules, key: &Path) -> Option<&'static str> {
        let include_hidden = Rules { hidden: true, ..rules };
        if self.admitted(Some(rules))?.contains(key) {
            return None;
        }
        if !rules.hidden && self.admitted(Some(include_hidden))?.contains(key) {
            return Some("hiddenByIndexRules");
        }
        self.admitted(None)?.contains(key).then_some("ignoredByIndexRules")
    }

    fn admitted(&mut self, rules: Option<Rules>) -> Option<&HashSet<PathBuf>> {
        self.walks.entry(rules).or_insert_with(|| {
            let ancestors = self.ancestors.clone();
            let mut builder = ignore::WalkBuilder::new(self.root);
            builder.follow_links(true)
                .hidden(rules.is_some_and(|p| !p.hidden))
                .ignore(rules.is_some())
                .git_ignore(rules.is_some_and(|p| !p.no_ignore))
                .git_global(rules.is_some_and(|p| !p.no_ignore))
                .git_exclude(rules.is_some_and(|p| p.respect_git_exclude))
                .filter_entry(move |entry| ancestors.contains(&path_identity_key(entry.path())));
            let mut admitted = HashSet::new();
            for result in builder.build() {
                let entry = result.ok()?;
                if entry.error().is_some() {
                    // An incomplete walk cannot prove why an entry was omitted.
                    return None;
                }
                let key = path_identity_key(entry.path());
                if self.keys.contains(&key) {
                    admitted.insert(key);
                }
            }
            Some(admitted)
        }).as_ref()
    }
}

fn lookup_key(path: &Path, root: &Path) -> PathBuf {
    let key = path_identity_key(path);
    if !key.components().any(|part| part == Component::ParentDir) {
        return key;
    }
    if let Ok(path) = path.canonicalize() {
        return path_identity_key(Path::new(&clean_path(&path.to_string_lossy())));
    }
    // A deleted member cannot be canonicalized. Only collapse traversal
    // within the same workspace when matching its published logical path.
    let Ok(relative) = key.strip_prefix(root) else {
        return key;
    };
    let mut suffix = PathBuf::new();
    for part in relative.components() {
        match part {
            Component::Normal(name) => suffix.push(name),
            Component::ParentDir => {
                if !suffix.pop() {
                    return key;
                }
            }
            Component::CurDir => {}
            _ => return key,
        }
    }
    root.join(suffix)
}

pub(super) fn attach_coverage(
    ctx: &HandlerContext,
    root: &str,
    generation: u64,
    paths: &[(PathBuf, PathBuf)],
    entries: &mut [(Value, ReadStatus)],
) {
    let root_key = path_identity_key(Path::new(root));
    let keys: Vec<_> = paths.iter().zip(entries.iter()).map(|((_, path), (_, read))| {
        if *read == ReadStatus::OutsideWorkspace { PathBuf::new() } else { lookup_key(path, &root_key) }
    }).collect();
    let targets: HashSet<_> = keys.iter().filter(|key| !key.as_os_str().is_empty()).cloned().collect();
    let bound = || {
        ctx.workspace.read().is_ok_and(|ws| {
            ws.generation == generation && ws.status == WorkspaceStatus::Resolved && path_eq(&ws.canonical_dir, root)
        })
    };
    let unavailable = || Tier::unavailable(Status::NotReady);
    let (content, definitions, file_list) = if bound() {
        let observed = (
            content_tier(ctx, root, &targets),
            definition_tier(ctx, root, &targets),
            file_list_tier(ctx, root, &targets),
        );
        if bound() { observed } else { (unavailable(), unavailable(), unavailable()) }
    } else {
        (unavailable(), unavailable(), unavailable())
    };
    let mut rules = RuleProbe {
        root,
        keys: &targets,
        ancestors: targets.iter().flat_map(|key| key.ancestors().map(Path::to_path_buf)).collect(),
        walks: HashMap::new(),
    };
    for (key, (entry, read)) in keys.iter().zip(entries.iter_mut()) {
        let content_ext = key.extension().and_then(|ext| ext.to_str())
            .is_some_and(|ext| content.extensions.iter().any(|allowed| ext.eq_ignore_ascii_case(allowed)));
        let definition_ext = crate::definitions::is_definition_source(key, &definitions.extensions);
        entry["indexedByFileList"] = json!(file_list.status == Status::Ready && file_list.members.contains(key));
        entry["coverage"] = json!({
            "content": content.describe(key, *read, content_ext, true, |policy| rules.exclusion(policy, key)),
            "definitions": definitions.describe(key, *read, definition_ext, true, |policy| rules.exclusion(policy, key)),
            "fileList": file_list.describe(key, *read, true, false, |policy| rules.exclusion(policy, key)),
            "readStatus": read,
        });
    }
}
