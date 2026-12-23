#![allow(clippy::field_reassign_with_default)] // tests prefer mutate-after-default for readability
use super::*;
use std::collections::HashMap;
use serde_json::{json, Value};

#[cfg(feature = "lang-rust")]
fn workspace_scope_indexes(dir: &str) -> (ContentIndex, crate::definitions::DefinitionIndex) {
    let content = crate::index::build_content_index(&crate::ContentIndexArgs {
        dir: dir.to_string(), ext: "rs".into(), threads: 1, ..Default::default()
    }).unwrap();
    let definitions = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
        dir: dir.to_string(), ext: "rs".into(), threads: 1, respect_git_exclude: false,
    });
    (build_watch_index_from(content), definitions)
}

#[cfg(feature = "lang-rust")]
fn workspace_scope_fixture() -> (tempfile::TempDir, [String; 2], crate::mcp::handlers::HandlerContext) {
    let tmp = tempfile::tempdir().unwrap();
    let roots = ["a", "b"].map(|name| {
        let path = tmp.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("probe.rs"), format!("fn marker_{name}() {{}}\n")).unwrap();
        crate::clean_path(&std::fs::canonicalize(path).unwrap().to_string_lossy())
    });
    let mut ctx = crate::mcp::handlers::HandlerContext::default();
    ctx.index_base = tmp.path().join("indexes");
    let (content, definitions) = workspace_scope_indexes(&roots[0]);
    *ctx.index.write().unwrap() = content;
    ctx.def_index = Some(Arc::new(RwLock::new(definitions)));
    (tmp, roots, ctx)
}

#[cfg(feature = "lang-rust")]
thread_local! {
    static CHANGE_BEFORE_VALIDATION: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(feature = "lang-rust")]
pub(super) fn change_prepared_input(paths: &[PathBuf]) {
    if let Some(path) = CHANGE_BEFORE_VALIDATION.take() {
        assert!(paths.iter().any(|p| crate::path_identity_key(p) == crate::path_identity_key(&path)),
            "expected {path:?} among {paths:?}");
        std::fs::write(path, "fn stablefinal() {}\n").unwrap();
    }
}

#[cfg(feature = "lang-rust")]
mod convergence {
    use super::*;
    use crate::mcp::handlers::{HandlerContext, dispatch_tool};
    use notify::event::{CreateKind, Flag, ModifyKind, RemoveKind};

    struct Fixture {
        _tmp: tempfile::TempDir,
        dir: String,
        ctx: HandlerContext,
        scope: code_xray::IndexMutationScope,
        extensions: Vec<String>,
    }

    impl Fixture {
        fn new() -> Self {
            let (_tmp, [dir, _], mut ctx) = workspace_scope_fixture();
            ctx.workspace.write().unwrap().set_dir(dir.clone());
            ctx.server_ext = "rs".into();
            ctx.def_extensions = vec!["rs".into()];
            let scope = code_xray::IndexMutationScope::for_root(&dir);
            Self { _tmp, dir, ctx, scope, extensions: vec!["rs".into()] }
        }

        fn path(&self) -> PathBuf {
            PathBuf::from(&self.dir).join("probe.rs")
        }

        fn flush(&self, batch: &mut WatcherBatch) -> bool {
            flush_watcher_batch(
                &self.ctx.index, &self.ctx.def_index, batch,
                &self.dir, &self.extensions, &self.extensions, false, &self.ctx.trigram_build_gate,
                &self.scope,
            ).healthy
        }

        fn receive(&self, batch: &mut WatcherBatch, event: Event, now: Instant) -> Option<bool> {
            batch.receive(
                &event, &self.ctx.watcher_stats, &self.ctx.file_index_dirty, &self.ctx.def_index,
                &self.dir, &self.extensions, &self.extensions, false, &self.scope, || now,
                |batch| self.flush(batch),
            )
        }

        fn tick(&self) -> Option<RescanOutcome> {
            let ctx = &self.ctx;
            periodic_rescan_interval(ctx.periodic_rescan_enabled, ctx.rescan_interval_sec).map(|_| {
                periodic_rescan_once(
                    &ctx.index, &ctx.def_index, &ctx.file_index, &ctx.file_index_dirty, &self.dir,
                    &self.extensions, &self.extensions, &ctx.watcher_stats, false,
                    &ctx.autosave_dirty, &ctx.trigram_build_gate,
                )
            })
        }

        fn assert_symbol(&self, name: &str, present: bool) {
            let query = |tool, args| {
                let result = dispatch_tool(&self.ctx, tool, &args);
                assert!(!result.is_error, "{}", result.content[0].text);
                serde_json::from_str::<Value>(&result.content[0].text).unwrap()
            };
            let grep = query("xray_grep", json!({"terms":[name], "substring":false}));
            let defs = query("xray_definitions", json!({"name":[name], "exactNameOnly":true}));
            assert_eq!(grep["summary"]["totalFiles"], usize::from(present), "{name}: {grep}");
            assert_eq!(defs["summary"]["totalResults"], usize::from(present), "{name}: {defs}");
            if present {
                assert_eq!(defs["definitions"][0]["name"], name);
                for path in [&grep["files"][0]["path"], &defs["definitions"][0]["file"]] {
                    assert_eq!(Path::new(path.as_str().unwrap()), self.path());
                }
            }
        }
    }

    #[test]
    fn idx551_directory_only_events_update_descendants_without_certifying_a_scan() {
        let f = Fixture::new();
        let root = Path::new(&f.dir);
        let old = root.join("old");
        let new = root.join("new.rs");
        let relative = "nested/idx551.rs";
        let mut batch = WatcherBatch::default();
        std::fs::create_dir_all(old.join("nested")).unwrap();
        std::fs::write(old.join(relative), "fn idx551_only_directory() {}\n").unwrap();
        let now = Instant::now();
        let create = Event::new(EventKind::Create(CreateKind::File)).add_path(old.join(relative));
        assert_eq!(f.receive(&mut batch, create, now), None);
        assert!(f.flush(&mut batch));
        let definitions = f.ctx.def_index.as_ref().unwrap();
        let content_watermark = 100;
        let definition_watermark = 101;
        f.ctx.index.write().unwrap().created_at = content_watermark;
        definitions.write().unwrap().created_at = definition_watermark;
        let mut previous_generations = (f.ctx.index.read().unwrap().publication_generation,
            definitions.read().unwrap().definition_generation);

        let assert_path = |parent: Option<&Path>| {
            let query = |tool, args| {
                let result = dispatch_tool(&f.ctx, tool, &args);
                assert!(!result.is_error, "{}", result.content[0].text);
                serde_json::from_str::<Value>(&result.content[0].text).unwrap()
            };
            let grep = query("xray_grep", json!({
                "terms": ["idx551_only_directory"], "substring": false, "filesOnly": true,
            }));
            let defs = query("xray_definitions", json!({
                "name": ["idx551_only_directory"], "exactNameOnly": true,
            }));
            for (result, entries_key, path_key) in [(&grep, "files", "path"), (&defs, "definitions", "file")] {
                let entries = result[entries_key].as_array().unwrap();
                assert_eq!(entries.len(), usize::from(parent.is_some()), "{result}");
                if let Some(parent) = parent {
                    let path = Path::new(entries[0][path_key].as_str().unwrap());
                    assert_eq!(crate::path_identity_key(path), crate::path_identity_key(&parent.join(relative)));
                }
            }
            f.assert_symbol("marker_a", true);
        };
        assert_path(Some(&old));

        std::fs::rename(&old, &new).unwrap();
        let rename = Event::new(EventKind::Modify(ModifyKind::Name(notify::event::RenameMode::Both)))
            .add_path(old).add_path(new.clone());
        assert_eq!(f.receive(&mut batch, rename, now), None);
        assert!(batch.dirty.is_empty(), "a directory suffix is not a file event");
        assert!(f.flush(&mut batch));
        assert_path(Some(&new));

        let mut assert_publication = || {
            let content = f.ctx.index.read().unwrap();
            let definitions = definitions.read().unwrap();
            assert_eq!(content.created_at, content_watermark);
            assert_eq!(definitions.created_at, definition_watermark);
            assert!(content.publication_generation > previous_generations.0);
            assert!(definitions.definition_generation > previous_generations.1);
            previous_generations = (content.publication_generation, definitions.definition_generation);
        };
        assert_publication();
        std::fs::remove_dir_all(&new).unwrap();
        let remove = Event::new(EventKind::Remove(RemoveKind::Folder)).add_path(new);
        assert_eq!(f.receive(&mut batch, remove, now), None);
        assert!(f.flush(&mut batch));
        assert_path(None);
        assert_publication();
    }

    #[test]
    fn idx551_directory_retry_preserves_newer_edit_and_other_file_updates() {
        let f = Fixture::new();
        let old = Path::new(&f.dir).join("old");
        let new = Path::new(&f.dir).join("new");
        let original = old.join("probe.rs");
        let moved = new.join("probe.rs");
        let mut batch = WatcherBatch::default();
        let now = Instant::now();
        std::fs::create_dir(&old).unwrap();
        std::fs::write(&original, "fn idx551_old() {}\n").unwrap();
        let create = Event::new(EventKind::Create(CreateKind::File)).add_path(original.clone());
        assert_eq!(f.receive(&mut batch, create, now), None);
        assert!(f.flush(&mut batch));

        std::fs::write(&original, "fn idx551_prepared() {}\n").unwrap();
        std::fs::rename(&old, &new).unwrap();
        let rename = Event::new(EventKind::Modify(ModifyKind::Name(notify::event::RenameMode::Both)))
            .add_path(old).add_path(new);
        assert_eq!(f.receive(&mut batch, rename, now), None);

        let control = f.path();
        let empty = Path::new(&f.dir).join("empty");
        std::fs::create_dir(&empty).unwrap();
        std::fs::write(&control, "fn idx551_control() {}\n").unwrap();
        let write = Event::new(EventKind::Create(CreateKind::Any)).add_path(empty).add_path(control);
        assert_eq!(f.receive(&mut batch, write, now), None);

        let index = Arc::clone(&f.ctx.index);
        let def_index = f.ctx.def_index.clone();
        let extensions = f.extensions.clone();
        let path = moved.clone();
        install_definition_update_before_write_hook(Arc::new(
            DefinitionUpdateBeforeWriteHook::with_action(&moved, vec![1], Arc::new(move |_| {
                remove_definition_update_before_write_hook(&path);
                std::fs::write(&path, "fn idx551_edit_wins() {}\n").unwrap();
                let result = reindex_paths_sync(&index, &def_index, std::slice::from_ref(&path), &[], &extensions);
                assert_eq!(result.content_updated, 1);
            })),
        ));
        let assert_content = |old_present| {
            let content = f.ctx.index.read().unwrap();
            assert!(content.index.contains_key("idx551_edit_wins"));
            assert!(content.index.contains_key("idx551_control"));
            assert!(!content.index.contains_key("idx551_prepared"));
            assert_eq!(content.index.contains_key("idx551_old"), old_present);
        };
        assert!(f.flush(&mut batch));
        assert_content(true);
        assert!(!batch.is_empty(), "the interrupted directory delta must be retried");
        assert!(f.flush(&mut batch));
        assert_content(false);
        assert!(batch.is_empty());
        let index = f.ctx.def_index.as_ref().unwrap().read().unwrap();
        assert!(index.name_index.contains_key("idx551_edit_wins"));
        assert!(!index.name_index.contains_key("idx551_old"));
        assert!(!index.name_index.contains_key("idx551_prepared"));
    }

    #[test]
    fn idx551_malformed_root_ignore_preserves_valid_rules_and_rename() {
        let f = Fixture::new();
        let root = Path::new(&f.dir);
        let old = root.join("old");
        let new = root.join("new");
        let mut batch = WatcherBatch::default();
        let now = Instant::now();
        std::fs::create_dir(&old).unwrap();
        let file = old.join("descendant.rs");
        std::fs::write(&file, "fn idx551_walk_marker() {}\n").unwrap();
        std::fs::write(old.join("excluded.rs"), "fn idx551_excluded() {}\n").unwrap();
        let create = Event::new(EventKind::Create(CreateKind::File)).add_path(file);
        assert_eq!(f.receive(&mut batch, create, now), None);
        assert!(f.flush(&mut batch));

        let assert_indexed = |path: PathBuf, expected| {
            let key = crate::path_identity_key(&path);
            let content = f.ctx.index.read().unwrap();
            let definitions = f.ctx.def_index.as_ref().unwrap().read().unwrap();
            assert_eq!(content.path_to_id.as_ref().unwrap().contains_key(&key), expected, "{key:?}");
            assert_eq!(definitions.path_to_id.contains_key(&key), expected, "{key:?}");
        };
        assert_indexed(old.join("descendant.rs"), true);

        std::fs::write(root.join(".ignore"), "excluded.rs\n[z-a]\n").unwrap();
        std::fs::rename(&old, &new).unwrap();
        let rename = Event::new(EventKind::Modify(ModifyKind::Name(notify::event::RenameMode::Both)))
            .add_path(old.clone()).add_path(new.clone());
        assert_eq!(f.receive(&mut batch, rename, now), None);
        assert!(f.flush(&mut batch));

        assert_indexed(old.join("descendant.rs"), false);
        assert_indexed(new.join("descendant.rs"), true);
        assert_indexed(new.join("excluded.rs"), false);
        assert!(batch.is_empty());
    }

    #[test]
    #[cfg(any(unix, windows))]
    fn idx551_persistent_walk_gap_does_not_republish_healthy_paths() {
        let f = Fixture::new();
        let root = Path::new(&f.dir);
        let old = root.join("old");
        let new = root.join("new");
        let work = root.join("work");
        let blocked = work.join("blocked");
        let stale = blocked.join("stale.rs");
        let mut batch = WatcherBatch::default();
        let now = Instant::now();
        std::fs::create_dir_all(&blocked).unwrap();
        std::fs::create_dir(&old).unwrap();
        for file in [old.join("moved.rs"), work.join("healthy.rs"), stale.clone()] {
            std::fs::write(&file, "fn idx551_walk_marker() {}\n").unwrap();
            let create = Event::new(EventKind::Create(CreateKind::File)).add_path(file);
            assert_eq!(f.receive(&mut batch, create, now), None);
        }
        assert!(f.flush(&mut batch));
        std::fs::remove_dir_all(&blocked).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&work, &blocked).unwrap();
        #[cfg(windows)]
        if !crate::test_symlinks::created(
            std::os::windows::fs::symlink_dir(&work, &blocked),
            &work, &blocked, crate::test_symlinks::required(),
        ) {
            return;
        }

        std::fs::rename(&old, &new).unwrap();
        let rename = Event::new(EventKind::Modify(ModifyKind::Name(notify::event::RenameMode::Both)))
            .add_path(old.clone()).add_path(new.clone());
        assert_eq!(f.receive(&mut batch, rename, now), None);
        let directory = Event::new(EventKind::Create(CreateKind::Folder)).add_path(work.clone());
        assert_eq!(f.receive(&mut batch, directory, now), None);
        assert!(f.flush(&mut batch));

        let assert_indexed = |path: &Path, expected| {
            let key = crate::path_identity_key(path);
            let content = f.ctx.index.read().unwrap();
            let definitions = f.ctx.def_index.as_ref().unwrap().read().unwrap();
            assert_eq!(content.path_to_id.as_ref().unwrap().contains_key(&key), expected, "{key:?}");
            assert_eq!(definitions.path_to_id.contains_key(&key), expected, "{key:?}");
        };
        let generations = || (f.ctx.index.read().unwrap().publication_generation,
            f.ctx.def_index.as_ref().unwrap().read().unwrap().definition_generation);
        assert_indexed(&old.join("moved.rs"), false);
        assert_indexed(&new.join("moved.rs"), true);
        assert_indexed(&stale, true);
        let first = generations();
        let retry = batch.directory_retry.as_mut().expect("retain unreadable subtree");
        assert_eq!(retry.paths.len(), 1);
        assert!(retry.paths.contains_key(&crate::path_identity_key(&blocked)));
        let first_delay = retry.delay;
        retry.due = now;
        assert!(f.flush(&mut batch));
        assert_eq!(generations(), first, "a persistent gap must not republish healthy files");

        #[cfg(unix)]
        std::fs::remove_file(&blocked).unwrap();
        #[cfg(windows)]
        std::fs::remove_dir(&blocked).unwrap();
        let retry = batch.directory_retry.as_mut().expect("retain still unreadable subtree");
        assert!(retry.delay > first_delay);
        retry.due = now;
        assert!(f.flush(&mut batch));
        assert_indexed(&stale, false);
        assert_indexed(&work.join("healthy.rs"), true);
        assert_indexed(&new.join("moved.rs"), true);
        assert!(batch.is_empty());
    }

    #[test]
    fn separate_events_follow_final_disk_state() {
        let f = Fixture::new();
        let mut batch = WatcherBatch::default();
        let start = Instant::now();
        let path = f.path();
        let create = Event::new(EventKind::Create(CreateKind::File)).add_path(path.clone());
        let remove = Event::new(EventKind::Remove(RemoveKind::File)).add_path(path.clone());
        f.assert_symbol("marker_a", true);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(f.receive(&mut batch, remove.clone(), start), None);
        std::fs::write(&path, "fn replacement() {}\n").unwrap();
        assert_eq!(f.receive(&mut batch, create.clone(), start), None);
        assert!(batch.removed.is_empty());
        assert!(f.flush(&mut batch));
        f.assert_symbol("marker_a", false);
        f.assert_symbol("replacement", true);

        let mut batch = WatcherBatch::default();
        std::fs::write(&path, "fn transient() {}\n").unwrap();
        assert_eq!(f.receive(&mut batch, create, start), None);
        std::fs::remove_file(path).unwrap();
        assert_eq!(f.receive(&mut batch, remove, start), None);
        assert!(batch.dirty.is_empty());
        assert!(f.flush(&mut batch));
        f.assert_symbol("replacement", false);
        f.assert_symbol("transient", false);
    }

    #[test]
    fn continuous_events_flush_before_idle_and_reset_deadline() {
        let f = Fixture::new();
        let mut batch = WatcherBatch::default();
        let start = Instant::now();
        let event = Event::new(EventKind::Modify(ModifyKind::Any)).add_path(f.path());
        std::fs::write(f.path(), "fn intermediate() {}\n").unwrap();
        for ms in (0..3000).step_by(100).chain([2999]) {
            assert_eq!(f.receive(&mut batch, event.clone(), start + Duration::from_millis(ms)), None);
        }
        f.assert_symbol("marker_a", true);
        std::fs::write(f.path(), "fn published() {}\n").unwrap();
        assert_eq!(f.receive(&mut batch, event.clone(), start + Duration::from_secs(3)), Some(true));
        f.assert_symbol("published", true);
        f.assert_symbol("intermediate", false);
        f.assert_symbol("marker_a", false);
        assert_eq!(f.receive(&mut batch, event, start + Duration::from_millis(3100)), None);
        std::fs::remove_file(f.path()).unwrap();
        let remove = Event::new(EventKind::Remove(RemoveKind::File)).add_path(f.path());
        assert_eq!(f.receive(&mut batch, remove, start + Duration::from_millis(3200)), None);
        assert!(f.flush(&mut batch));
        f.assert_symbol("published", false);
    }

    #[test]
    fn watcher_targeted_definition_update_preserves_missed_edit() {
        assert_targeted_definition_update_preserves_missed_edit(false, false);
    }

    #[test]
    fn sync_targeted_definition_update_preserves_missed_edit() {
        assert_targeted_definition_update_preserves_missed_edit(true, false);
    }

    #[test]
    fn sync_targeted_definition_update_preserves_missed_edit_after_content_recovery() {
        assert_targeted_definition_update_preserves_missed_edit(true, true);
    }

    fn assert_targeted_definition_update_preserves_missed_edit(sync_edit: bool, content_first: bool) {
        fn query(ctx: &HandlerContext, tool: &str, args: Value) -> Value {
            let result = dispatch_tool(ctx, tool, &args);
            assert!(!result.is_error, "{tool}: {}", result.content[0].text);
            serde_json::from_str(&result.content[0].text).unwrap()
        }

        fn assert_graph(ctx: &HandlerContext, name: &str, caller: Option<&str>) {
            let definitions = query(ctx, "xray_definitions", json!({"name":[name], "exactNameOnly":true}));
            assert_eq!(definitions["summary"]["totalResults"], usize::from(caller.is_some()),
                "definition {name}: {definitions}");
            let callers = query(ctx, "xray_callers", json!({"method":[name], "depth":1, "ext":["rs"]}));
            if let Some(caller) = caller {
                assert_eq!(definitions["definitions"][0]["name"], name);
                assert_eq!(callers["callTree"].as_array().unwrap().len(), 1, "{name}: {callers}");
                assert_eq!(callers["callTree"][0]["method"], caller, "{name}: {callers}");
            } else {
                assert!(callers["callTree"].as_array().is_none_or(Vec::is_empty), "{name}: {callers}");
            }
        }

        fn assert_token(ctx: &HandlerContext, name: &str, present: bool) {
            let grep = query(ctx, "xray_grep", json!({"terms":[name], "substring":false}));
            assert_eq!(grep["summary"]["totalFiles"], usize::from(present), "{name}: {grep}");
        }

        fn reload(f: &mut Fixture) {
            let base = f.ctx.index_base.clone();
            crate::save_content_index(&f.ctx.index.read().unwrap(), &base).unwrap();
            crate::definitions::save_definition_index(
                &f.ctx.def_index.as_ref().unwrap().read().unwrap(), &base,
            ).unwrap();
            let mut ctx = HandlerContext::default();
            ctx.index_base = base;
            ctx.workspace.write().unwrap().set_dir(f.dir.clone());
            ctx.server_ext = "rs".into();
            ctx.def_extensions = f.extensions.clone();
            ctx.periodic_rescan_enabled = true;
            *ctx.index.write().unwrap() = build_watch_index_from(
                crate::load_content_index(&f.dir, "rs", &ctx.index_base).unwrap(),
            );
            ctx.def_index = Some(Arc::new(RwLock::new(
                crate::definitions::load_definition_index(&f.dir, "rs", &ctx.index_base).unwrap(),
            )));
            f.ctx = ctx;
        }

        let mut f = Fixture::new();
        let a = f.path();
        let b = Path::new(&f.dir).join("missed.rs");
        let c = Path::new(&f.dir).join("control.rs");
        let original_a = "fn old_a() {}\nfn call_a() { old_a(); }\n";
        let new_a = "fn new_a() {}\nfn call_a() { new_a(); }\n";
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let set_mtime = |path: &Path, seconds| {
            std::fs::File::options().write(true).open(path).unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
                .unwrap();
        };
        for (path, source) in [
            (&a, original_a),
            (&b, "fn old_b() {}\nfn call_b() { old_b(); }\n"),
            (&c, "fn control() {}\nfn call_control() { control(); }\n"),
        ] {
            std::fs::write(path, source).unwrap();
            set_mtime(path, now - 120);
        }
        let (mut content, mut definitions) = workspace_scope_indexes(&f.dir);
        content.created_at = now - 60;
        definitions.created_at = now - 60;
        let generation = definitions.definition_generation;
        *f.ctx.index.write().unwrap() = content;
        *f.ctx.def_index.as_ref().unwrap().write().unwrap() = definitions;
        assert_graph(&f.ctx, "old_b", Some("call_b"));

        std::fs::write(&b, "fn new_b() {}\nfn call_b() { new_b(); }\n").unwrap();
        set_mtime(&b, now - 30);
        if sync_edit {
            let edit = query(&f.ctx, "xray_edit", json!({
                "path": "probe.rs", "edits": [{"search": original_a.trim_end(), "replace": new_a.trim_end()}],
            }));
            assert_eq!(edit["reindexStatus"], "completed", "{edit}");
            assert_eq!(edit["definitionGeneration"], generation + 1, "{edit}");
        } else {
            std::fs::write(&a, new_a).unwrap();
            let mut batch = WatcherBatch::default();
            let event = Event::new(EventKind::Modify(ModifyKind::Any)).add_path(a.clone());
            assert_eq!(f.receive(&mut batch, event, Instant::now()), None);
            assert!(f.flush(&mut batch));
        }
        set_mtime(&a, now - 10);
        assert_eq!(f.ctx.def_index.as_ref().unwrap().read().unwrap().definition_generation, generation + 1);
        assert_token(&f.ctx, "new_a", true);
        assert_graph(&f.ctx, "new_a", Some("call_a"));
        assert_token(&f.ctx, "new_b", false);
        assert_graph(&f.ctx, "old_b", Some("call_b"));
        if content_first {
            assert_eq!(reconcile_content_index(&f.ctx.index, &f.dir, &f.extensions, false), (0, 2, 0));
            assert_token(&f.ctx, "new_b", true);
        }

        reload(&mut f);
        let persisted = query(&f.ctx, "xray_definitions", json!({"name":["old_b"], "exactNameOnly":true}));
        assert_eq!(persisted["summary"]["totalResults"], 1, "{persisted}");
        let outcome = f.tick().unwrap();
        assert_eq!(outcome.content_modified, if content_first { 0 } else { 2 });
        let assert_recovered = |ctx: &HandlerContext| {
            for (name, caller) in [
                ("new_a", Some("call_a")), ("new_b", Some("call_b")),
                ("old_a", None), ("old_b", None), ("control", Some("call_control")),
            ] {
                assert_token(ctx, name, caller.is_some());
                assert_graph(ctx, name, caller);
            }
        };
        assert_recovered(&f.ctx);
        assert!(outcome.index_changed);
        reload(&mut f);
        assert_recovered(&f.ctx);
        assert!(!f.tick().unwrap().index_changed);
    }

    #[test]
    fn pathless_rescan_needs_periodic_reconciliation() {
        let mut f = Fixture::new();
        let mut batch = WatcherBatch::default();
        std::fs::write(f.path(), "fn recovered() {}\n").unwrap();
        let modified = SystemTime::now() + Duration::from_secs(60);
        std::fs::File::options().write(true).open(f.path()).unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(modified)).unwrap();
        f.ctx.periodic_rescan_enabled = false;
        let signal = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert_eq!(f.receive(&mut batch, signal.clone(), Instant::now()), None);
        assert!(batch.dirty.is_empty() && batch.removed.is_empty());
        assert!(f.tick().is_none());
        f.assert_symbol("marker_a", true);
        f.assert_symbol("recovered", false);

        f.ctx.periodic_rescan_enabled = true;
        assert_eq!(f.receive(&mut batch, signal, Instant::now()), None);
        assert_eq!(f.ctx.watcher_stats.events_empty_paths.load(Ordering::Relaxed), 2);
        f.assert_symbol("recovered", false);
        assert!(f.tick().unwrap().index_changed);
        f.assert_symbol("recovered", true);
        f.assert_symbol("marker_a", false);
        let ignore = PathBuf::from(&f.dir).join(".ignore");
        std::fs::write(&ignore, "probe.rs\n").unwrap();
        assert!(f.tick().unwrap().index_changed);
        f.assert_symbol("recovered", false);
        std::fs::remove_file(ignore).unwrap();
        assert!(f.tick().unwrap().index_changed);
        f.assert_symbol("recovered", true);
    }

    #[test]
    fn unstable_definition_is_deferred_then_converges() {
        let f = Fixture::new();
        let path = f.path();
        let defs = f.ctx.def_index.as_ref().unwrap();
        let generation = defs.read().unwrap().definition_generation;
        std::fs::write(&path, "fn partialsymbol() {}\n").unwrap();
        let mut batch = WatcherBatch::default();
        batch.dirty.insert(path.clone());
        CHANGE_BEFORE_VALIDATION.set(Some(path.clone()));
        assert!(f.flush(&mut batch));
        assert_eq!(batch.dirty.len(), 1);
        assert_eq!(crate::path_identity_key(batch.dirty.iter().next().unwrap()), crate::path_identity_key(&path));
        {
            let index = defs.read().unwrap();
            assert_eq!(index.definition_generation, generation);
            assert!(index.name_index.contains_key("marker_a"));
            assert!(!index.name_index.contains_key("partialsymbol"));
            assert!(!index.name_index.contains_key("stablefinal"));
        }
        assert!(f.flush(&mut batch));
        assert!(batch.dirty.is_empty() && batch.removed.is_empty());
        f.assert_symbol("marker_a", false);
        f.assert_symbol("partialsymbol", false);
        f.assert_symbol("stablefinal", true);
        let (_, clean) = workspace_scope_indexes(&f.dir);
        let names = |index: &DefinitionIndex| index.name_index.keys().cloned().collect::<HashSet<_>>();
        assert_eq!(names(&defs.read().unwrap()), names(&clean));
    }
}

#[test]
#[cfg(feature = "lang-rust")]
fn definition_freshness_is_visible_until_atomic_publish() {
    let (_tmp, roots, ctx) = workspace_scope_fixture();
    let path = PathBuf::from(&roots[0]).join("probe.rs");
    let generation = |ctx: &crate::mcp::handlers::HandlerContext| {
        ctx.def_index.as_ref().unwrap().read().unwrap().definition_generation
    };
    let before = generation(&ctx);
    let query = || {
        [
            ("xray_callers", serde_json::json!({"method": ["marker_a"], "depth": 1, "ext": ["rs"]})),
            ("xray_definitions", serde_json::json!({"name": ["fresh_caller"], "exactNameOnly": true})),
        ].map(|(tool, args)| {
            let response = crate::mcp::handlers::dispatch_tool(&ctx, tool, &args);
            assert!(!response.is_error, "{}", response.content[0].text);
            serde_json::from_str::<Value>(&response.content[0].text).unwrap()
        })
    };
    let check_pending = |answers: [Value; 2]| {
        for answer in answers {
            let status = &answer["resultStatus"];
            assert_eq!(status["indexGeneration"], before, "{answer}");
            assert_eq!(status["status"], "partial", "{answer}");
            assert_eq!(status["complete"], false, "{answer}");
            assert_eq!(status["safeForExhaustiveClaims"], false, "{answer}");
            assert_eq!(status["totalKnown"], false, "{answer}");
            assert!(status["reasons"].as_array().unwrap().iter().any(|r| r == "index_update_in_progress"));
        }
    };
    assert_eq!(query()[0]["resultStatus"]["status"], "not_found");
    std::fs::write(&path, "fn marker_a() {}\nfn fresh_caller() { marker_a(); }\n").unwrap();
    let scope = code_xray::IndexMutationScope::for_worker(&roots[0], Arc::clone(&ctx.watcher_generation), 0);
    observe_definition_paths(&ctx.def_index, [&path], Some(&scope), true);
    check_pending(query());

    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel();
    let resume_rx = std::sync::Mutex::new(resume_rx);
    let timeout = Duration::from_secs(5);
    install_definition_update_before_write_hook(Arc::new(
        DefinitionUpdateBeforeWriteHook::with_action(&path, vec![1], Arc::new(move |_| {
            ready_tx.send(()).unwrap();
            let _ = resume_rx.lock().unwrap().recv_timeout(timeout);
        })),
    ));
    std::thread::scope(|threads| {
        let worker = threads.spawn(|| process_watcher_batch_with_scope(
            &ctx.index, &ctx.def_index, &mut HashSet::from([path.clone()]), &mut HashSet::new(),
            &roots[0], &["rs".into()], &["rs".into()], false, &ctx.trigram_build_gate, &scope,
        ));
        ready_rx.recv_timeout(timeout).unwrap();
        check_pending(query());
        resume_tx.send(()).unwrap();
        assert!(worker.join().unwrap().index_changed);
    });
    remove_definition_update_before_write_hook(&path);
    let [callers, definitions] = query();
    for answer in [&callers, &definitions] {
        assert_eq!(answer["resultStatus"]["indexGeneration"], before + 1);
        assert_eq!(answer["resultStatus"]["status"], "complete");
    }
    assert_eq!(callers["callTree"][0]["method"], "fresh_caller");
    assert_eq!(definitions["definitions"][0]["name"], "fresh_caller");

    // A dirty event whose file disappears before parsing removes the indexed graph.
    std::fs::remove_file(&path).unwrap();
    let cleanup = update_definition_index(&ctx.def_index, &[], std::slice::from_ref(&path));
    assert!(cleanup.applied_changes);
    assert_eq!(generation(&ctx), before + 2);
    assert_eq!(query()[1]["resultStatus"]["indexGeneration"], before + 2);
}

#[test]
fn definition_freshness_newer_path_observation_survives_old_acknowledgement() {
    let index = DefinitionIndex::default();
    let a = PathBuf::from("a.rs");
    let b = PathBuf::from("b.rs");
    let first = index.freshness.observe([&a, &b], true);
    let newer = index.freshness.observe([&a], true);
    index.freshness.acknowledge(&first, &HashSet::new());
    assert!(!index.freshness.contains(&b));
    assert_eq!(index.freshness_reason(), Some("index_update_in_progress"));
    index.freshness.acknowledge(&newer, &HashSet::new());
    assert_eq!(index.freshness_reason(), None);
}

#[test]
#[cfg(feature = "lang-rust")]
fn test_watcher_workspace_scope_rejects_prepared_work_and_round_trip() {
    for mode in ["event", "rescan", "definitions"] {
        for round_trip in [false, true] {
            let (_tmp, roots, ctx) = workspace_scope_fixture();
            let path = PathBuf::from(&roots[0]).join("probe.rs");
            std::fs::write(&path, "fn stale_a() {}\n").unwrap();
            let scope = code_xray::IndexMutationScope::for_worker(
                &roots[0], Arc::clone(&ctx.watcher_generation), 0,
            );
            let prepared = Arc::new(std::sync::Barrier::new(2));
            let resume = Arc::new(std::sync::Barrier::new(2));
            let action_prepared = Arc::clone(&prepared);
            let action_resume = Arc::clone(&resume);
            install_definition_update_before_write_hook(Arc::new(
                DefinitionUpdateBeforeWriteHook::with_action(&path, vec![1], Arc::new(move |_| {
                    action_prepared.wait();
                    action_resume.wait();
                })),
            ));
            std::thread::scope(|threads| {
                let worker = threads.spawn(|| {
                    match mode {
                        "event" => {
                            process_watcher_batch_with_scope(
                                &ctx.index, &ctx.def_index, &mut HashSet::from([path.clone()]),
                                &mut HashSet::new(), &roots[0], &["rs".into()], &["rs".into()],
                                false, &ctx.trigram_build_gate, &scope,
                            ).index_changed
                        }
                        "rescan" => periodic_rescan_once_with_scope(
                            &ctx.index, &ctx.def_index, &ctx.file_index, &ctx.file_index_dirty,
                            &roots[0], &["rs".into()], &["rs".into()], &ctx.watcher_stats,
                            false, &ctx.autosave_dirty, &ctx.trigram_build_gate, &scope,
                        ).index_changed,
                        _ => update_definition_index_with_scope(
                            &ctx.def_index, &[], std::slice::from_ref(&path), Some(&scope),
                        ).applied_changes,
                    }
                });
                prepared.wait();
                let final_root = if round_trip { &roots[0] } else { &roots[1] };
                if round_trip { std::fs::write(&path, "fn current_a() {}\n").unwrap(); }
                let (content, definitions) = workspace_scope_indexes(final_root);
                let mut live_content = ctx.index.write().unwrap();
                let mut live_definitions = ctx.def_index.as_ref().unwrap().write().unwrap();
                *live_content = content;
                *live_definitions = definitions;
                ctx.watcher_generation.fetch_add(if round_trip { 2 } else { 1 }, Ordering::AcqRel);
                resume.wait();
                drop(live_definitions);
                drop(live_content);
                worker.join().unwrap();
            });
            remove_definition_update_before_write_hook(&path);
            let content = ctx.index.read().unwrap();
            assert!(!content.index.contains_key("stale_a"), "{mode}, round_trip={round_trip}");
            assert!(!ctx.def_index.as_ref().unwrap().read().unwrap().name_index.contains_key("stale_a"));
        }
    }
}

#[test]
#[cfg(feature = "lang-rust")]
fn test_watcher_workspace_scope_autosave_reload_and_companion_mismatch() {
    let (_tmp, roots, ctx) = workspace_scope_fixture();
    let stale = code_xray::IndexMutationScope::for_worker(
        &roots[0], Arc::clone(&ctx.watcher_generation), 0,
    );
    let (content, _) = workspace_scope_indexes(&roots[1]);
    *ctx.index.write().unwrap() = content;
    ctx.watcher_generation.store(1, Ordering::Release);
    let current = code_xray::IndexMutationScope::for_worker(
        &roots[1], Arc::clone(&ctx.watcher_generation), 1,
    );
    let path = PathBuf::from(&roots[1]).join("fresh.rs");
    std::fs::write(&path, "fn fresh_b() {}\n").unwrap();
    let outcome = process_watcher_batch_with_scope(
        &ctx.index, &ctx.def_index, &mut HashSet::from([path]), &mut HashSet::new(),
        &roots[1], &["rs".into()], &["rs".into()], false, &ctx.trigram_build_gate, &current,
    );
    assert!(outcome.index_changed);
    assert!(ctx.index.read().unwrap().index.contains_key("fresh_b"));
    assert!(!ctx.def_index.as_ref().unwrap().read().unwrap().name_index.contains_key("fresh_b"));
    assert!(!periodic_autosave_with_scope(&ctx.index, &ctx.def_index, &ctx.index_base, Some(&stale)));
    assert!(!crate::index::content_index_path_for(&roots[1], "rs", &ctx.index_base).exists());
    assert!(!periodic_autosave_with_scope(&ctx.index, &ctx.def_index, &ctx.index_base, Some(&current)));
    assert!(!crate::definitions::definition_index_path_for(&roots[0], "rs", &ctx.index_base).exists());
    let (_, definitions) = workspace_scope_indexes(&roots[1]);
    *ctx.def_index.as_ref().unwrap().write().unwrap() = definitions;
    assert!(periodic_autosave_with_scope(&ctx.index, &ctx.def_index, &ctx.index_base, Some(&current)));
    let content = crate::index::load_content_index(&roots[1], "rs", &ctx.index_base).unwrap();
    let definitions = crate::definitions::load_definition_index(&roots[1], "rs", &ctx.index_base).unwrap();
    assert!(content.index.contains_key("fresh_b"));
    assert!(definitions.name_index.contains_key("fresh_b"));
    assert!(content.files.iter().filter(|path| !path.is_empty()).all(|path| crate::is_path_within(path, &roots[1])));
    assert!(definitions.files.iter().filter(|path| !path.is_empty()).all(|path| crate::is_path_within(path, &roots[1])));
    // Same root is insufficient after A -> B -> A.
    let (content, definitions) = workspace_scope_indexes(&roots[0]);
    *ctx.index.write().unwrap() = content;
    *ctx.def_index.as_ref().unwrap().write().unwrap() = definitions;
    ctx.watcher_generation.store(2, Ordering::Release);
    assert!(!periodic_autosave_with_scope(&ctx.index, &ctx.def_index, &ctx.index_base, Some(&stale)));
    assert!(!crate::index::content_index_path_for(&roots[0], "rs", &ctx.index_base).exists());
    let mut unsaved = false;
    finish_worker_autosave_attempt(false, true, &ctx.autosave_dirty, &mut unsaved);
    assert!(unsaved && ctx.autosave_dirty.load(Ordering::Acquire));
}


fn make_test_index() -> ContentIndex {
    let mut idx = HashMap::new();
    idx.insert("httpclient".to_string(), vec![Posting {
        file_id: 0,
        lines: vec![5, 12],
    }]);
    idx.insert("ilogger".to_string(), vec![Posting {
        file_id: 0,
        lines: vec![3],
    }, Posting {
        file_id: 1,
        lines: vec![1],
    }]);

    ContentIndex {
        root: ".".to_string(),
        format_version: code_xray::CONTENT_INDEX_VERSION,
        files: vec!["file0.cs".to_string(), "file1.cs".to_string()],
        index: idx,
        total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50, 30],
        ..Default::default()
    }
}

#[test]
fn test_build_watch_index_has_path_to_id() {
    let index = make_test_index();
    let watch_index = build_watch_index_from(index);

    assert!(watch_index.path_to_id.is_some());
    assert!(watch_index.file_tokens_authoritative);
    assert!(watch_index.file_tokens.is_empty());
}

#[test]
fn test_build_watch_index_populates_path_to_id() {
    let index = make_test_index();
    let watch_index = build_watch_index_from(index);

    let path_to_id = watch_index.path_to_id.as_ref().unwrap();
    assert_eq!(path_to_id.get(&PathBuf::from("file0.cs")), Some(&0));
    assert_eq!(path_to_id.get(&PathBuf::from("file1.cs")), Some(&1));
}

#[cfg(windows)]
#[test]
fn test_build_watch_index_removes_case_duplicate_file_ids() {
    let mut index = make_test_index();
    index.files = vec![
        "C:/Root/File.cs".to_string(),
        "c:/root/file.cs".to_string(),
    ];
    index.file_token_counts = vec![1, 1];
    index.total_tokens = 2;
    index.index = HashMap::from([(
        "duplicate".to_string(),
        vec![
            Posting { file_id: 0, lines: vec![1] },
            Posting { file_id: 1, lines: vec![1] },
        ],
    )]);

    let index = build_watch_index_from(index);
    let path_to_id = index.path_to_id.as_ref().unwrap();

    assert_eq!(path_to_id.len(), 1);
    assert_eq!(path_to_id.get(&content_path_key(Path::new("C:/ROOT/FILE.CS"))), Some(&1));
    assert!(index.files[0].is_empty());
    assert_eq!(index.files[1], "c:/root/file.cs");
    assert_eq!(index.file_token_counts, vec![0, 1]);
    assert_eq!(index.total_tokens, 1);
    assert_eq!(index.index["duplicate"].len(), 1);
    assert_eq!(index.index["duplicate"][0].file_id, 1);
}


#[test]
fn test_schedule_rebuild_file_tokens_warms_reverse_map() {
    use std::sync::{Arc, RwLock};
    use std::time::{Duration, Instant};

    // Watch-mode index with empty `file_tokens` — same shape produced by
    // `build_watch_index_from` after a disk load.
    let watch_index = build_watch_index_from(make_test_index());
    assert!(watch_index.file_tokens_authoritative);
    assert!(watch_index.file_tokens.is_empty(), "precondition: reverse map starts empty");

    let arc = Arc::new(RwLock::new(watch_index));
    schedule_rebuild_file_tokens(Arc::clone(&arc));

    // Poll up to 2s for the background worker to populate `file_tokens`.
    // 2s is generous — a 2-file/2-token rebuild completes in microseconds;
    // CI machines under load may still need a small slack.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        {
            let idx = arc.read().unwrap();
            if !idx.file_tokens.is_empty() {
                // Verify the reverse map matches the forward index:
                // file 0 has both tokens, file 1 has only `ilogger`.
                assert_eq!(idx.file_tokens.len(), 2);
                assert_eq!(idx.file_tokens[0], vec!["httpclient".to_string(), "ilogger".to_string()]);
                assert_eq!(idx.file_tokens[1], vec!["ilogger".to_string()]);
                return;
            }
        }
        if Instant::now() >= deadline {
            panic!("background rebuild did not populate file_tokens within 2s");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn test_schedule_rebuild_file_tokens_skips_when_not_authoritative() {
    use std::sync::{Arc, RwLock};
    use std::time::{Duration, Instant};

    // Plain (non-watch) index: file_tokens stays empty by contract.
    let mut index = make_test_index();
    index.file_tokens_authoritative = false;
    index.file_tokens.clear();

    let arc = Arc::new(RwLock::new(index));
    schedule_rebuild_file_tokens(Arc::clone(&arc));

    // Wait long enough that an active worker would have completed the
    // 2-token rebuild many times over, then assert no work was done.
    std::thread::sleep(Duration::from_millis(100));
    let _wait_until = Instant::now();
    let idx = arc.read().unwrap();
    assert!(idx.file_tokens.is_empty(),
        "non-authoritative index must not be touched by background warmer");
}

#[test]
fn test_incremental_update_new_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    let new_file = dir.join("new_file.cs");
    std::fs::write(&new_file, "class NewClass { HttpClient client; }").unwrap();

    let mut index = make_test_index();
    index.path_to_id = Some(HashMap::new());
    // Populate path_to_id for existing files
    for (i, path) in index.files.iter().enumerate() {
        index.path_to_id.as_mut().unwrap().insert(PathBuf::from(path), i as u32);
    }

    let clean_path = PathBuf::from(crate::clean_path(&new_file.to_string_lossy()));
    update_file_in_index(&mut index, &clean_path);

    // New file should be added
    assert_eq!(index.files.len(), 3);
    assert!(index.index.contains_key("newclass"));
    assert!(index.index.contains_key("httpclient"));
}

#[test]
fn test_incremental_update_existing_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    let test_file = dir.join("test.cs");
    std::fs::write(&test_file, "class Original { OldToken stuff; }").unwrap();

    let clean = crate::clean_path(&test_file.to_string_lossy());
    let mut index = ContentIndex {
        root: ".".to_string(),
        files: vec![clean.clone()],
        index: {
            let mut m = HashMap::new();
            m.insert("original".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
            m.insert("oldtoken".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
            m
        },
        total_tokens: 10,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![5],
        path_to_id: Some({
            let mut m = HashMap::new();
            m.insert(crate::path_identity_key(std::path::Path::new(&clean)), 0u32);
            m
        }),
        ..Default::default()
    };

    // Now update the file content
    std::fs::write(&test_file, "class Updated { NewToken stuff; }").unwrap();
    update_file_in_index(&mut index, &PathBuf::from(&clean));

    // Old tokens should be gone, new tokens should be present
    assert!(!index.index.contains_key("original"), "old token 'original' should be removed");
    assert!(!index.index.contains_key("oldtoken"), "old token 'oldtoken' should be removed");
    assert!(index.index.contains_key("updated"), "new token 'updated' should be present");
    assert!(index.index.contains_key("newtoken"), "new token 'newtoken' should be present");
}

#[test]
fn test_remove_file() {
    let mut index = make_test_index();
    // Build path_to_id (no forward index needed)
    index = build_watch_index_from(index);

    // Remove file0.cs
    remove_file_from_index(&mut index, &PathBuf::from("file0.cs"));

    // httpclient was only in file0 — should be gone from index
    assert!(!index.index.contains_key("httpclient"), "httpclient should be removed with file0");

    // ilogger was in both files — should still exist for file1
    let ilogger = index.index.get("ilogger").unwrap();
    assert_eq!(ilogger.len(), 1);
    assert_eq!(ilogger[0].file_id, 1);

    // path_to_id should not contain file0 anymore
    let path_to_id = index.path_to_id.as_ref().unwrap();
    assert!(!path_to_id.contains_key(&PathBuf::from("file0.cs")));
    // files vec still has file0 for ID stability
    assert_eq!(index.files.len(), 2);
}

#[test]
fn test_matches_extensions() {
    let exts = vec!["cs".to_string(), "rs".to_string()];
    assert!(matches_extensions(Path::new("foo.cs"), &exts));
    assert!(matches_extensions(Path::new("bar.RS"), &exts));
    assert!(!matches_extensions(Path::new("baz.txt"), &exts));
    assert!(!matches_extensions(Path::new("no_ext"), &exts));
}

#[test]
fn test_is_inside_git_dir() {
    // Should detect .git directory in various positions
    assert!(is_inside_git_dir(Path::new(".git/config")));
    assert!(is_inside_git_dir(Path::new(".git/HEAD")));
    assert!(is_inside_git_dir(Path::new("repo/.git/config")));
    assert!(is_inside_git_dir(Path::new("repo/.git/modules/sub/config")));
    assert!(is_inside_git_dir(Path::new("C:/Projects/repo/.git/objects/pack/pack-abc.idx")));

    // Should NOT flag normal files
    assert!(!is_inside_git_dir(Path::new("src/main.rs")));
    assert!(!is_inside_git_dir(Path::new("my-git-tool/config.xml")));
    assert!(!is_inside_git_dir(Path::new(".gitignore")));
    assert!(!is_inside_git_dir(Path::new(".github/workflows/ci.yml")));
    assert!(!is_inside_git_dir(Path::new("docs/git-workflow.md")));
}

#[test]
fn test_purge_file_from_inverted_index_removes_single_file() {
    let mut inverted = HashMap::new();
    inverted.insert("token_a".to_string(), vec![
        Posting { file_id: 0, lines: vec![1, 5] },
        Posting { file_id: 1, lines: vec![3] },
    ]);
    inverted.insert("token_b".to_string(), vec![
        Posting { file_id: 0, lines: vec![2] },
    ]);
    inverted.insert("token_c".to_string(), vec![
        Posting { file_id: 1, lines: vec![10] },
    ]);

    purge_file_from_inverted_index(&mut inverted, 0);

    // token_a should still exist but only for file_id 1
    let token_a = inverted.get("token_a").unwrap();
    assert_eq!(token_a.len(), 1);
    assert_eq!(token_a[0].file_id, 1);

    // token_b was only in file_id 0 → should be removed entirely
    assert!(!inverted.contains_key("token_b"), "token_b should be removed when its only file is purged");

    // token_c should be untouched
    assert!(inverted.contains_key("token_c"));
    assert_eq!(inverted["token_c"][0].file_id, 1);
}

#[test]
fn test_purge_file_from_inverted_index_nonexistent_file() {
    let mut inverted = HashMap::new();
    inverted.insert("token".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
    ]);

    // Purging a file_id that doesn't exist should be a no-op
    purge_file_from_inverted_index(&mut inverted, 99);

    assert_eq!(inverted.len(), 1);
    assert_eq!(inverted["token"][0].file_id, 0);
}

#[test]
fn test_purge_file_from_inverted_index_empty_index() {
    let mut inverted: HashMap<String, Vec<Posting>> = HashMap::new();
    purge_file_from_inverted_index(&mut inverted, 0);
    assert!(inverted.is_empty());
}

#[test]
fn test_remove_file_without_forward_index() {
    // Verify that remove works via brute-force scan of inverted index
    let mut index = make_test_index();
    index.path_to_id = Some({
        let mut m = HashMap::new();
        m.insert(PathBuf::from("file0.cs"), 0u32);
        m.insert(PathBuf::from("file1.cs"), 1u32);
        m
    });

    remove_file_from_index(&mut index, &PathBuf::from("file0.cs"));

    // httpclient was only in file0 — should be gone
    assert!(!index.index.contains_key("httpclient"));
    // ilogger was in both files — should still exist for file1
    let ilogger = index.index.get("ilogger").unwrap();
    assert_eq!(ilogger.len(), 1);
    assert_eq!(ilogger[0].file_id, 1);
}

#[test]
fn test_update_existing_file_without_forward_index() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    let test_file = dir.join("test.cs");
    std::fs::write(&test_file, "class Original { OldToken stuff; }").unwrap();

    let clean = crate::clean_path(&test_file.to_string_lossy());
    let mut index = ContentIndex {
        root: ".".to_string(),
        files: vec![clean.clone()],
        index: {
            let mut m = HashMap::new();
            m.insert("original".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
            m.insert("oldtoken".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
            m
        },
        total_tokens: 10,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![5],
        path_to_id: Some({
            let mut m = HashMap::new();
            m.insert(crate::path_identity_key(std::path::Path::new(&clean)), 0u32);
            m
        }),
        ..Default::default()
    };

    // Update file content
    std::fs::write(&test_file, "class Updated { NewToken stuff; }").unwrap();
    update_file_in_index(&mut index, &PathBuf::from(&clean));

    // Old tokens removed via brute-force scan, new tokens added
    assert!(!index.index.contains_key("original"), "old token should be removed");
    assert!(!index.index.contains_key("oldtoken"), "old token should be removed");
    assert!(index.index.contains_key("updated"), "new token should be present");
    assert!(index.index.contains_key("newtoken"), "new token should be present");
}

#[test]
fn test_batch_purge_files_removes_multiple_files() {
    let mut inverted = HashMap::new();
    inverted.insert("token_a".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![2] },
        Posting { file_id: 2, lines: vec![3] },
    ]);
    inverted.insert("token_b".to_string(), vec![
        Posting { file_id: 0, lines: vec![5] },
        Posting { file_id: 2, lines: vec![6] },
    ]);
    inverted.insert("token_c".to_string(), vec![
        Posting { file_id: 1, lines: vec![10] },
    ]);

    let mut ids = HashSet::new();
    ids.insert(0);
    ids.insert(2);
    let mut file_tokens = vec![
        vec!["token_a".to_string(), "token_b".to_string()],
        vec!["token_a".to_string(), "token_c".to_string()],
        vec!["token_a".to_string(), "token_b".to_string()],
    ];
    let file_token_counts = vec![1, 1, 1];
    let touched_tokens = batch_purge_files(&mut inverted, &mut file_tokens, &file_token_counts, &ids);
    assert_eq!(touched_tokens, vec!["token_a".to_string(), "token_b".to_string()]);

    // token_a should only have file_id 1
    let token_a = inverted.get("token_a").unwrap();
    assert_eq!(token_a.len(), 1);
    assert_eq!(token_a[0].file_id, 1);

    // token_b was only in files 0 and 2 → should be removed entirely
    assert!(!inverted.contains_key("token_b"), "token_b should be removed");

    // token_c was only in file 1 → should be untouched
    assert!(inverted.contains_key("token_c"));
    assert_eq!(inverted["token_c"][0].file_id, 1);
}

#[test]
fn test_batch_purge_files_empty_set() {
    let mut inverted = HashMap::new();
    inverted.insert("token".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
    ]);

    let mut file_tokens = vec![vec!["token".to_string()]];
    let file_token_counts = vec![1];
    let touched_tokens = batch_purge_files(&mut inverted, &mut file_tokens, &file_token_counts, &HashSet::new());
    assert!(touched_tokens.is_empty());

    // Should be a no-op
    assert_eq!(inverted.len(), 1);
    assert_eq!(inverted["token"][0].file_id, 0);
}

#[test]
fn test_batch_purge_files_single_file_equivalent_to_purge_single() {
    // Verify that batch_purge with 1 file_id gives same result as purge_file_from_inverted_index
    let mut inverted1 = HashMap::new();
    inverted1.insert("token_a".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![2] },
    ]);
    inverted1.insert("token_b".to_string(), vec![
        Posting { file_id: 0, lines: vec![5] },
    ]);

    let mut inverted2 = inverted1.clone();

    // Single purge
    purge_file_from_inverted_index(&mut inverted1, 0);

    // Batch purge with 1 element
    let mut ids = HashSet::new();
    ids.insert(0);
    let mut file_tokens = vec![
        vec!["token_a".to_string(), "token_b".to_string()],
        vec!["token_a".to_string()],
    ];
    let file_token_counts = vec![1, 1];
    let touched_tokens = batch_purge_files(&mut inverted2, &mut file_tokens, &file_token_counts, &ids);
    assert_eq!(touched_tokens, vec!["token_a".to_string(), "token_b".to_string()]);

    // Results should be identical
    assert_eq!(inverted1.len(), inverted2.len());
    for (key, val1) in &inverted1 {
        let val2 = inverted2.get(key).unwrap();
        assert_eq!(val1.len(), val2.len());
        for (p1, p2) in val1.iter().zip(val2.iter()) {
            assert_eq!(p1.file_id, p2.file_id);
            assert_eq!(p1.lines, p2.lines);
        }
    }
}

fn make_purge_test_index() -> ContentIndex {
    let mut inverted = HashMap::new();
    inverted.insert("shared".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![2] },
        Posting { file_id: 2, lines: vec![3] },
    ]);
    inverted.insert("exclusive_a".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
    inverted.insert("exclusive_b".to_string(), vec![Posting { file_id: 1, lines: vec![1] }]);
    inverted.insert("exclusive_c".to_string(), vec![Posting { file_id: 2, lines: vec![1] }]);

    let mut index = ContentIndex {
        root: "test".to_string(),
        files: vec!["a.cs".to_string(), "b.cs".to_string(), "c.cs".to_string()],
        index: inverted,
        total_tokens: 9,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![3, 3, 3],
        ..Default::default()
    };
    index.rebuild_file_tokens();
    index
}

fn assert_inverted_eq(
    left: &HashMap<String, Vec<Posting>>,
    right: &HashMap<String, Vec<Posting>>,
) {
    assert_eq!(left.len(), right.len());
    for (token, left_postings) in left {
        let right_postings = right.get(token).unwrap_or_else(|| panic!("missing token {token}"));
        assert_eq!(left_postings.len(), right_postings.len(), "postings len for {token}");
        for (left_posting, right_posting) in left_postings.iter().zip(right_postings.iter()) {
            assert_eq!(left_posting.file_id, right_posting.file_id, "file_id for {token}");
            assert_eq!(left_posting.lines, right_posting.lines, "lines for {token}");
        }
    }
}

#[test]
fn test_targeted_purge_matches_full_scan() {
    let mut targeted = make_purge_test_index();
    let mut full_scan = targeted.clone();
    full_scan.file_tokens.clear();

    let ids = HashSet::from([0u32, 2u32]);
    let targeted_counts = targeted.file_token_counts.clone();
    let full_scan_counts = full_scan.file_token_counts.clone();
    let touched_tokens = batch_purge_files(
        &mut targeted.index,
        &mut targeted.file_tokens,
        &targeted_counts,
        &ids,
    );
    let scanned = batch_purge_files(&mut full_scan.index, &mut full_scan.file_tokens, &full_scan_counts, &ids);
    assert_eq!(scanned, touched_tokens);

    assert_eq!(touched_tokens, vec![
        "exclusive_a".to_string(),
        "exclusive_c".to_string(),
        "shared".to_string(),
    ]);
    assert_inverted_eq(&targeted.index, &full_scan.index);
    assert!(targeted.file_tokens[0].is_empty());
    assert!(targeted.file_tokens[2].is_empty());
}

#[test]
fn test_rebuild_file_tokens_roundtrip() {
    let mut index = make_purge_test_index();
    let expected = index.file_tokens.clone();

    index.file_tokens.clear();
    index.rebuild_file_tokens();

    assert_eq!(index.file_tokens, expected);
}

#[test]
fn test_file_tokens_cleared_after_purge() {
    let mut index = make_purge_test_index();
    let ids = HashSet::from([1u32]);

    let file_token_counts = index.file_token_counts.clone();
    batch_purge_files(&mut index.index, &mut index.file_tokens, &file_token_counts, &ids);

    assert!(index.file_tokens[1].is_empty());
    assert!(!index.index.contains_key("exclusive_b"));
    assert!(index.index["shared"].iter().all(|posting| posting.file_id != 1));
}

#[test]
fn test_fallback_when_file_tokens_empty() {
    let mut index = make_purge_test_index();
    index.file_tokens.clear();
    let ids = HashSet::from([1u32]);

    let file_token_counts = index.file_token_counts.clone();
    let touched_tokens = batch_purge_files(&mut index.index, &mut index.file_tokens, &file_token_counts, &ids);

    // Scanning without a reverse map must not snapshot unrelated vocabulary.
    assert_eq!(touched_tokens, ["exclusive_b", "shared"]);
    assert!(!index.index.contains_key("exclusive_b"));
    assert!(index.index["shared"].iter().all(|posting| posting.file_id != 1));
}

#[test]
#[should_panic(expected = "file_tokens missing entry for file_id 1")]
fn test_partial_file_tokens_is_bug_not_fallback() {
    let mut index = make_purge_test_index();
    index.file_tokens.truncate(1);
    let ids = HashSet::from([1u32]);

    let file_token_counts = index.file_token_counts.clone();
    batch_purge_files(&mut index.index, &mut index.file_tokens, &file_token_counts, &ids);
}

#[test]
#[should_panic(expected = "file_tokens empty for file_id 1")]
fn test_empty_file_tokens_slot_with_count_is_bug_not_noop() {
    // Regression for the dangerous partial-map shape where the vector length is
    // correct but one live slot is empty. Targeted purge would otherwise skip
    // that file silently and leave stale postings searchable.
    let mut index = make_purge_test_index();
    index.file_tokens[1].clear();
    let ids = HashSet::from([1u32]);

    let file_token_counts = index.file_token_counts.clone();
    batch_purge_files(&mut index.index, &mut index.file_tokens, &file_token_counts, &ids);
}

#[test]
fn test_file_tokens_maintained_after_insert() {
    let mut tokens = HashMap::new();
    tokens.insert("beta".to_string(), vec![1, 2]);
    tokens.insert("alpha".to_string(), vec![1]);
    let result = TokenizedFileResult {
        path: PathBuf::from("new.cs"),
        tokens,
        total_tokens: 3,
    };
    let mut index = ContentIndex {
        root: "test".to_string(),
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    };

    let touched_tokens = apply_tokenized_file(&mut index, result, true);

    assert_eq!(touched_tokens, vec!["alpha".to_string(), "beta".to_string()]);
    assert_eq!(index.file_tokens[0], touched_tokens);
}

#[test]
fn test_watch_update_lazily_rebuilds_file_tokens() {
    let (_tmp, dir, index) = make_batch_test_setup();
    {
        let mut idx = index.write().unwrap();
        idx.file_tokens_authoritative = true;
        idx.file_tokens.clear();
    }

    let file_a = dir.join("a.cs");
    std::fs::write(&file_a, "class Delta { string changed; }\n").unwrap();

    let result = update_content_index(&index, &[], std::slice::from_ref(&file_a));

    assert!(result.ok);
    let idx = index.read().unwrap();
    let file_id = idx.path_to_id.as_ref().unwrap()
        .get(&crate::path_identity_key(&file_a)).copied().unwrap();
    assert!(idx.file_tokens_authoritative);
    assert!(!idx.file_tokens.is_empty());
    assert!(idx.file_tokens[file_id as usize].contains(&"delta".to_string()));
    assert!(idx.index.get("alpha")
        .map(|postings| postings.iter().all(|posting| posting.file_id != file_id))
        .unwrap_or(true));
}


#[test]
fn test_content_index_clone_skips_file_tokens() {
    let index = make_purge_test_index();

    let cloned = index.clone();

    assert!(cloned.file_tokens.is_empty());
    assert_inverted_eq(&cloned.index, &index.index);
}


#[test]
fn test_total_tokens_decremented_on_update() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    let test_file = dir.join("test.cs");
    std::fs::write(&test_file, "class Original { OldToken stuff; }").unwrap();

    let clean = crate::clean_path(&test_file.to_string_lossy());
    let mut index = ContentIndex {
        root: ".".to_string(),
        files: vec![clean.clone()],
        index: {
            let mut m = HashMap::new();
            m.insert("original".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
            m.insert("oldtoken".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
            m.insert("stuff".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
            m.insert("class".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
            m
        },
        total_tokens: 4,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![4],
        path_to_id: Some({
            let mut m = HashMap::new();
            m.insert(crate::path_identity_key(std::path::Path::new(&clean)), 0u32);
            m
        }),
        ..Default::default()
    };

    // Update file with different content
    std::fs::write(&test_file, "class Updated { NewToken stuff; }").unwrap();
    update_file_in_index(&mut index, &PathBuf::from(&clean));

    // total_tokens should equal sum of file_token_counts
    let sum: u64 = index.file_token_counts.iter().map(|&c| c as u64).sum();
    assert_eq!(index.total_tokens, sum,
        "total_tokens ({}) should equal sum of file_token_counts ({})",
        index.total_tokens, sum);
}

#[test]
fn test_total_tokens_decremented_on_remove() {
    let mut index = make_test_index();
    index = build_watch_index_from(index);

    let initial_total = index.total_tokens;
    let file0_tokens = index.file_token_counts[0] as u64;

    remove_file_from_index(&mut index, &PathBuf::from("file0.cs"));

    assert_eq!(index.total_tokens, initial_total - file0_tokens,
        "total_tokens should decrease by file0's token count");
}

#[test]
fn test_total_tokens_consistency_after_multiple_ops() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    let file1 = dir.join("a.cs");
    let file2 = dir.join("b.cs");
    std::fs::write(&file1, "class Alpha { }").unwrap();
    std::fs::write(&file2, "class Beta { }").unwrap();

    let mut index = ContentIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    };

    // Add file1
    let clean1 = PathBuf::from(crate::clean_path(&file1.to_string_lossy()));
    update_file_in_index(&mut index, &clean1);

    // Add file2
    let clean2 = PathBuf::from(crate::clean_path(&file2.to_string_lossy()));
    update_file_in_index(&mut index, &clean2);

    // Update file1 with new content
    std::fs::write(&file1, "class AlphaUpdated { NewMethod(); }").unwrap();
    update_file_in_index(&mut index, &clean1);

    // Remove file2
    remove_file_from_index(&mut index, &clean2);

    // Verify consistency: total_tokens == sum(file_token_counts) for non-removed files
    let sum: u64 = index.file_token_counts.iter().map(|&c| c as u64).sum();
    assert_eq!(index.total_tokens, sum,
        "total_tokens ({}) should equal sum of file_token_counts ({}) after multiple operations",
        index.total_tokens, sum);
}

#[cfg(windows)]
#[test]
fn test_loaded_legacy_path_map_reindexes_without_duplicate_postings() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let file = root.join("LegacyCase.cs");
    std::fs::write(&file, "LegacyOldUnique\n").unwrap();
    let clean_file = crate::clean_path(&file.to_string_lossy());
    let legacy_key = PathBuf::from(clean_file.to_ascii_uppercase());
    let legacy_index = ContentIndex {
        root: crate::clean_path(&root.to_string_lossy()),
        format_version: code_xray::CONTENT_INDEX_VERSION,
        files: vec![clean_file],
        index: HashMap::from([(
            "legacyoldunique".to_string(),
            vec![Posting { file_id: 0, lines: vec![1] }],
        )]),
        total_tokens: 1,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![1],
        path_to_id: Some(HashMap::from([(legacy_key, 0)])),
        ..Default::default()
    };
    crate::save_content_index(&legacy_index, tmp.path()).unwrap();
    let loaded = crate::load_content_index(&legacy_index.root, "cs", tmp.path()).unwrap();
    assert_eq!(
        loaded.path_to_id.as_ref().unwrap().get(&crate::path_identity_key(&file)),
        Some(&0),
    );

    std::fs::write(&file, "LegacyNewUnique\n").unwrap();
    let index = Arc::new(RwLock::new(loaded));
    assert!(update_content_index(&index, &[], std::slice::from_ref(&file)).ok);

    let index = index.read().unwrap();
    assert_eq!(index.files.len(), 1);
    assert_eq!(index.path_to_id.as_ref().unwrap().len(), 1);
    assert!(!index.index.contains_key("legacyoldunique"));
    assert_eq!(index.index["legacynewunique"].len(), 1);
    assert_eq!(
        index.total_tokens,
        index.file_token_counts.iter().map(|&count| count as u64).sum::<u64>(),
    );
}

#[cfg(windows)]
#[test]
fn test_loaded_colliding_legacy_path_map_rebuilds_one_live_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let file = root.join("LegacyCollision.cs");
    std::fs::write(&file, "LegacyCollisionOld\n").unwrap();
    let clean_file = crate::clean_path(&file.to_string_lossy());
    let upper_file = clean_file.to_ascii_uppercase();
    let legacy_index = ContentIndex {
        root: crate::clean_path(&root.to_string_lossy()),
        format_version: code_xray::CONTENT_INDEX_VERSION,
        files: vec![upper_file.clone(), clean_file.clone()],
        index: HashMap::from([(
            "legacycollisionold".to_string(),
            vec![
                Posting { file_id: 0, lines: vec![1] },
                Posting { file_id: 1, lines: vec![1] },
            ],
        )]),
        total_tokens: 2,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![1, 1],
        path_to_id: Some(HashMap::from([
            (PathBuf::from(upper_file), 0),
            (PathBuf::from(clean_file), 1),
        ])),
        ..Default::default()
    };
    crate::save_content_index(&legacy_index, tmp.path()).unwrap();
    let loaded = crate::load_content_index(&legacy_index.root, "cs", tmp.path()).unwrap();
    assert!(loaded.path_to_id.is_none(), "colliding legacy keys must defer to rebuild");

    std::fs::write(&file, "LegacyCollisionNew\n").unwrap();
    let index = Arc::new(RwLock::new(loaded));
    assert!(update_content_index(&index, &[], std::slice::from_ref(&file)).ok);

    let index = index.read().unwrap();
    assert_eq!(index.path_to_id.as_ref().unwrap().len(), 1);
    assert!(index.files[0].is_empty());
    assert!(!index.index.contains_key("legacycollisionold"));
    assert_eq!(index.index["legacycollisionnew"].len(), 1);
    assert_eq!(
        index.total_tokens,
        index.file_token_counts.iter().map(|&count| count as u64).sum::<u64>(),
    );
}

#[test]
fn test_watch_index_survives_save_load_roundtrip() {
    // Verify that a ContentIndex with path_to_id (watch-mode field)
    // can be saved to disk and loaded back with all data intact.
    // This is critical for save-on-shutdown: if path_to_id doesn't serialize
    // properly, the loaded index would lose incremental updates.
    let tmp = tempfile::tempdir().unwrap();

    // Build a watch-mode index with path_to_id populated
    let index = make_test_index();
    let watch_index = build_watch_index_from(index);

    // Verify watch fields before save
    assert!(watch_index.path_to_id.is_some(), "path_to_id should be populated");
    let orig_files = watch_index.files.len();
    let orig_tokens = watch_index.index.len();
    let orig_path_to_id_len = watch_index.path_to_id.as_ref().unwrap().len();

    // Save to disk
    crate::save_content_index(&watch_index, tmp.path()).expect("save should succeed");

    // Load from disk
    let exts_str = watch_index.extensions.join(",");
    let loaded = crate::load_content_index(&watch_index.root, &exts_str, tmp.path())
        .expect("load should return Ok with the saved index");

    // Verify all core fields survived
    assert_eq!(loaded.files.len(), orig_files, "files count mismatch");
    assert_eq!(loaded.index.len(), orig_tokens, "token count mismatch");
    assert_eq!(loaded.total_tokens, watch_index.total_tokens, "total_tokens mismatch");

    // path_to_id should survive serialization
    assert!(loaded.path_to_id.is_some(), "path_to_id should survive roundtrip");
    assert_eq!(loaded.path_to_id.as_ref().unwrap().len(), orig_path_to_id_len,
        "path_to_id entry count mismatch after roundtrip");
}

// ─── process_batch tests ───────────────────────────────────────────

/// Helper: create a ContentIndex backed by real files in a temp dir,
/// wrapped in `Arc<RwLock>` for `process_batch`.
///
/// Returns the `TempDir` guard, the **canonical** root `PathBuf`
/// (with `\\?\` stripped + forward slashes), and the index. Tests that
/// compare paths against walker / reconcile output must use the returned
/// `root` (not `tmp.path()`) — on Windows CI runners `%TEMP%` is the 8.3
/// short form (`RUNNER~1`) but the indexer canonicalises to the long form
/// (`runneradmin`).
fn test_trigram_build_gate() -> Arc<crate::mcp::handlers::utils::TrigramRebuildGate> {
    Arc::new(crate::mcp::handlers::utils::TrigramRebuildGate::new())
}

#[test]
fn trigram_debounce_observes_saves_between_forced_batches() {
    let gate = test_trigram_build_gate();
    let first = Instant::now();
    let extensions = ["cs".to_string()];
    let save = Event::new(EventKind::Modify(notify::event::ModifyKind::Any))
        .add_path("file.cs".into());
    let mut last_batch = first;
    for tick in 1..=60 {
        let event_at = first + Duration::from_millis(tick * 500);
        if tick % 6 == 0 { last_batch = event_at; }
        observe_trigram_event(&gate, &save, &extensions, event_at);
        let deadline = gate.trigram_deadline(first, last_batch);
        if tick < 60 {
            assert!(deadline > event_at, "early attempt at tick {tick}");
        } else {
            assert_eq!(deadline, event_at, "continuous writes must not starve maintenance");
        }
    }
}

#[test]
fn trigram_debounce_retry_after_save_waits_for_quiet() {
    let gate = test_trigram_build_gate();
    let first = Instant::now();
    let save = Event::new(EventKind::Create(notify::event::CreateKind::File))
        .add_path("file.cs".into());
    let at = first + Duration::from_millis(5800);
    observe_trigram_event(&gate, &save, &["cs".into()], at);
    assert_eq!(gate.trigram_deadline(first, first), at + Duration::from_secs(1));
}

#[test]
fn trigram_debounce_ignores_unrelated_activity() {
    let gate = test_trigram_build_gate();
    let first = Instant::now();
    for event in [
        Event::new(EventKind::Remove(notify::event::RemoveKind::File)).add_path("other.bin".into()),
        Event::new(EventKind::Modify(notify::event::ModifyKind::Any)).add_path(".git/file.cs".into()),
        Event::new(EventKind::Access(notify::event::AccessKind::Any)).add_path("file.cs".into()),
    ] {
        observe_trigram_event(&gate, &event, &["cs".into()], first + Duration::from_millis(900));
    }
    assert_eq!(gate.trigram_deadline(first, first), first + Duration::from_secs(1));
}


fn make_batch_test_setup()
    -> (tempfile::TempDir, std::path::PathBuf, Arc<RwLock<ContentIndex>>)
{
    let tmp = tempfile::tempdir().unwrap();
    let dir = crate::canonicalize_test_root(tmp.path());

    let file_a = dir.join("a.cs");
    let file_b = dir.join("b.cs");
    std::fs::write(&file_a, "class Alpha { HttpClient client; }").unwrap();
    std::fs::write(&file_b, "class Beta { ILogger logger; }").unwrap();

    let clean_a = crate::clean_path(&file_a.to_string_lossy());
    let clean_b = crate::clean_path(&file_b.to_string_lossy());


    let mut inverted = HashMap::new();
    inverted.insert("alpha".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
    inverted.insert("httpclient".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
    inverted.insert("client".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
    inverted.insert("beta".to_string(), vec![Posting { file_id: 1, lines: vec![1] }]);
    inverted.insert("ilogger".to_string(), vec![Posting { file_id: 1, lines: vec![1] }]);
    inverted.insert("logger".to_string(), vec![Posting { file_id: 1, lines: vec![1] }]);
    inverted.insert("class".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![1] },
    ]);

    let mut index = ContentIndex {
        root: dir.to_string_lossy().to_string(),
        // The sharded persistence path enforces format-version match on load
        // (`load_content_index_at_path` rejects `version=0`). Test fixtures
        // that round-trip through save/load MUST stamp the live constant the
        // same way production builders do.
        format_version: code_xray::CONTENT_INDEX_VERSION,
        files: vec![clean_a.clone(), clean_b.clone()],
        index: inverted,
        total_tokens: 20,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![10, 10],
        path_to_id: Some({
            let mut m = HashMap::new();
            m.insert(crate::path_identity_key(&file_a), 0u32);
            m.insert(crate::path_identity_key(&file_b), 1u32);
            m
        }),
        ..Default::default()
    };
    index.rebuild_file_tokens();
    let index = build_watch_index_from(index);

    (tmp, dir, Arc::new(RwLock::new(index)))
}

#[test]
fn watcher_trigram_delta_matches_full_index_and_checkpoint() {
    let (_tmp, root, index) = make_batch_test_setup();
    let cache = tempfile::tempdir().unwrap();
    let gate = test_trigram_build_gate();
    let a = root.join("a.cs");
    let b = root.join("b.cs");
    {
        let mut idx = index.write().unwrap();
        idx.trigram = crate::index::build_trigram_index(&idx.index);
    }
    let original = index.read().unwrap().trigram.tokens.clone();
    for (step, (left, right)) in [
        ("Alpha HttpClient client", "class Beta ILogger logger"),
        ("HttpClient client", "class Alpha Beta ILogger logger"),
        ("HttpClient client", "class Aaaaa Beta ILogger logger"),
        ("HttpClient client Zzzzz", "class Aaaaa Beta ILogger logger"),
        ("HttpClient client", "class Beta ILogger logger"),
        ("Alpha HttpClient client", "class Beta ILogger logger"),
    ].into_iter().enumerate() {
        std::fs::write(&a, left).unwrap();
        std::fs::write(&b, right).unwrap();
        let mut dirty = HashSet::from([a.clone(), b.clone()]);
        process_batch(&index, &None, &mut dirty, &mut HashSet::new(), &gate);
        let idx = index.read().unwrap();
        assert!(!idx.trigram_dirty);
        assert_eq!(idx.trigram.tokens, original);
        let full = crate::index::build_trigram_index(&idx.index);
        if step < 2 { assert_eq!(full.tokens, original); }
        if step == 2 { assert_eq!(full.tokens.len(), original.len()); assert_ne!(full.tokens, original); }
        for term in ["a", "aaa", "lph", "client", "zzz"] {
            let expected: Vec<_> = full.tokens.iter().map(String::as_str).filter(|t| t.contains(term)).collect();
            assert_eq!(idx.trigram.matching_tokens(term, 0..original.len() as u32), expected);
        }
        crate::save_content_index(&idx, cache.path()).unwrap();
        let saved = crate::load_content_index(&idx.root, "cs", cache.path()).unwrap();
        assert!(!saved.trigram_dirty);
        assert_eq!(saved.trigram.tokens, full.tokens);
        assert_eq!(saved.trigram.trigram_map, full.trigram_map);
        if step == 2 {
            let mut reloaded = build_watch_index_from(saved);
            reloaded.index.remove("aaaaa");
            update_trigram_membership(&mut reloaded, full.tokens.len(), &["aaaaa".into()]);
            assert!(!reloaded.trigram_dirty);
            assert_eq!(reloaded.build_head().trigram.tokens,
                crate::index::build_trigram_index(&reloaded.index).tokens);
        }
    }
    assert_eq!(gate.attempts.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn trigram_delta_byte_bound_and_dirty_generation() {
    let mut idx = ContentIndex::default();
    let long = "a".repeat(64 * 1024);
    idx.index.insert(long.clone(), vec![Posting { file_id: 0, lines: vec![1] }]);
    update_trigram_membership(&mut idx, 0, &[long]);
    assert!(!idx.trigram_dirty);
    idx.index.insert("more".into(), vec![Posting { file_id: 0, lines: vec![1] }]);
    update_trigram_membership(&mut idx, 1, &["more".into()]);
    assert!(idx.trigram_dirty);
    let snapshot = idx.trigram_generation;
    idx.index.remove("more");
    update_trigram_membership(&mut idx, 2, &["more".into()]);
    assert!(idx.trigram_dirty);
    assert_ne!(idx.trigram_generation, snapshot);
}

fn watcher_token_regex_projection(output: &Value) -> Value {
    let files = output.get("files").and_then(Value::as_array).map(|files| {
        files.iter().map(|file| {
            let mut file = file.clone();
            if let Some(terms_matched) = file.get("termsMatched").and_then(Value::as_str) {
                let numerator = terms_matched.split_once('/').unwrap().0;
                file["termsMatched"] = json!(numerator);
            }
            file
        }).collect::<Vec<_>>()
    });
    json!({
        "files": files,
        "resultStatus": output.get("resultStatus"),
        "totalFiles": output["summary"].get("totalFiles"),
        "totalOccurrences": output["summary"].get("totalOccurrences"),
    })
}

fn run_watcher_token_regex(
    index: &Arc<RwLock<ContentIndex>>,
    file: &str,
    strategy: &str,
) -> Value {
    let mut ctx = crate::mcp::handlers::HandlerContext::default();
    ctx.index = Arc::clone(index);
    ctx.server_ext = "cs".to_string();
    ctx.index_base = std::path::Path::new(&index.read().unwrap().root).join(".index");
    let result = crate::mcp::handlers::dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [".*"],
        "regex": true,
        "substring": false,
        "file": [file],
        "__testTokenRegexStrategy": strategy,
    }));
    assert!(!result.is_error, "{strategy} grep failed: {}", result.content[0].text);
    serde_json::from_str(&result.content[0].text).unwrap()
}

fn assert_watcher_token_regex_equivalent(
    index: &Arc<RwLock<ContentIndex>>,
    file: &str,
) {
    crate::mcp::handlers::token_regex::verify_file_tokens_bidirectional(
        &index.read().unwrap(),
    ).expect("watch mutation must preserve the complete reverse map");
    let global = run_watcher_token_regex(index, file, "global");
    let scoped = run_watcher_token_regex(index, file, "scoped");
    assert_eq!(
        watcher_token_regex_projection(&scoped),
        watcher_token_regex_projection(&global),
        "global/scoped mismatch after watch mutation for {file}",
    );
}

#[test]
fn test_token_regex_scoped_equivalence_across_watch_mutations() {
    let (_tmp, root, index) = make_batch_test_setup();
    {
        let mut current = index.write().unwrap();
        current.rebuild_file_tokens();
    }
    assert_watcher_token_regex_equivalent(&index, "a.cs");

    let file_c = root.join("c.cs");
    std::fs::write(&file_c, "class Gamma { Alpha shared; UniqueToken gamma; }").unwrap();
    let mut dirty = HashSet::from([file_c.clone()]);
    let mut removed = HashSet::new();
    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());
    assert_watcher_token_regex_equivalent(&index, "c.cs");

    std::fs::write(&file_c, "class GammaUpdated { Beta shared; NewToken value; }").unwrap();
    for _ in 0..2 {
        let mut dirty = HashSet::from([file_c.clone()]);
        process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());
        assert_watcher_token_regex_equivalent(&index, "c.cs");
    }

    let renamed = root.join("renamed.cs");
    std::fs::rename(&file_c, &renamed).unwrap();
    let mut dirty = HashSet::from([renamed.clone()]);
    let mut removed = HashSet::from([file_c]);
    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());
    assert_watcher_token_regex_equivalent(&index, "renamed.cs");

    std::fs::remove_file(&renamed).unwrap();
    let mut dirty = HashSet::new();
    let mut removed = HashSet::from([renamed]);
    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());
    assert_watcher_token_regex_equivalent(&index, "b.cs");

    let file_a = root.join("a.cs");
    let file_b = root.join("b.cs");
    std::fs::remove_file(&file_a).unwrap();
    std::fs::write(&file_b, "class BetaBatch { BatchToken value; }").unwrap();
    let mut dirty = HashSet::from([file_b]);
    let mut removed = HashSet::from([file_a]);
    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());
    assert_watcher_token_regex_equivalent(&index, "b.cs");
}

#[test]
fn test_process_watcher_batch_preserves_index_scope() {
    let (_tmp, root, index) = make_batch_test_setup();
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::write(root.join(".gitignore"), "ignored/\n").unwrap();
    std::fs::create_dir(root.join("ignored")).unwrap();
    std::fs::create_dir(root.join(".generated")).unwrap();
    let ignored = root.join("ignored/ignored.cs");
    let hidden = root.join(".generated/hidden.cs");
    std::fs::write(&ignored, "class WatcherIgnored {}\n").unwrap();
    std::fs::write(&hidden, "class WatcherHidden {}\n").unwrap();

    let def_index = Arc::new(RwLock::new(crate::definitions::DefinitionIndex::default()));
    def_index.write().unwrap().root = crate::clean_path(&root.to_string_lossy());
    let mut dirty = HashSet::from([ignored, hidden]);
    let mut removed = HashSet::new();
    let extensions = vec!["cs".to_string()];

    assert!(process_watcher_batch(
        &index,
        &Some(Arc::clone(&def_index)),
        &mut dirty,
        &mut removed,
        &root.to_string_lossy(),
        &extensions,
        &extensions,
        false,
        &test_trigram_build_gate(),
    ).healthy);

    let content = index.read().unwrap();
    assert_eq!(content.live_file_count(), 2);
    assert!(!content.index.contains_key("watcherignored"));
    assert!(!content.index.contains_key("watcherhidden"));
    drop(content);

    let definitions = def_index.read().unwrap();
    assert_eq!(definitions.live_file_count(), 1);
    assert!(!definitions.name_index.contains_key("watcherignored"));
    assert!(definitions.name_index.contains_key("watcherhidden"));
}


#[test]
fn test_process_batch_empty() {
    let (_tmp, _root, index) = make_batch_test_setup();
    let mut dirty = HashSet::new();
    let mut removed = HashSet::new();

    let tokens_before = index.read().unwrap().total_tokens;
    let files_before = index.read().unwrap().files.len();
    let trigram_build_gate = test_trigram_build_gate();

    process_batch(
        &index,
        &None,
        &mut dirty,
        &mut removed,
        &trigram_build_gate,
    );

    let idx = index.read().unwrap();
    assert_eq!(idx.total_tokens, tokens_before, "empty batch should not change total_tokens");
    assert_eq!(idx.files.len(), files_before, "empty batch should not change files");
    drop(idx);

    let trigram = trigram_build_gate.snapshot(&index);
    assert_eq!(
        trigram.last_dirty_trigger,
        crate::mcp::handlers::utils::TrigramDirtyTrigger::Unknown,
    );
}

#[test]
fn test_process_batch_dirty_file() {
    let (_tmp, root, index) = make_batch_test_setup();

    // Modify file a.cs with new content (use canonical root so paths line up
    // with path_to_id keys on Windows CI — see make_batch_test_setup docs).
    let file_a = root.join("a.cs");
    std::fs::write(&file_a, "class AlphaUpdated { NewService service; }").unwrap();

    let mut dirty = HashSet::new();
    dirty.insert(file_a);
    let mut removed = HashSet::new();
    let trigram_build_gate = test_trigram_build_gate();

    process_batch(
        &index,
        &None,
        &mut dirty,
        &mut removed,
        &trigram_build_gate,
    );

    let idx = index.read().unwrap();
    // Old token "httpclient" should be gone
    assert!(!idx.index.contains_key("httpclient"),
        "old token 'httpclient' should be removed after update");
    // New token "alphaupdated" should be present
    assert!(idx.index.contains_key("alphaupdated"),
        "new token 'alphaupdated' should be present after update");
    // File b should be untouched
    assert!(idx.index.contains_key("beta"),
        "token 'beta' from untouched file should remain");
    // dirty set should be drained
    assert!(dirty.is_empty(), "dirty set should be drained after process_batch");
    // trigram should be marked dirty
    assert!(idx.trigram_dirty, "trigram should be marked dirty after update");
    assert_eq!(idx.created_at, 0, "a targeted batch must preserve the full-scan watermark");
    drop(idx);

    let trigram = trigram_build_gate.snapshot(&index);
    assert_eq!(
        trigram.last_dirty_trigger,
        crate::mcp::handlers::utils::TrigramDirtyTrigger::Watcher,
    );
}

#[test]
fn test_process_watcher_batch_ignores_filtered_path_for_index_epoch() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let filtered = root.join("notes.json");
    std::fs::write(&filtered, "{}\n").unwrap();
    let index = Arc::new(RwLock::new(ContentIndex::default()));
    let mut dirty = HashSet::from([filtered]);
    let mut removed = HashSet::new();
    let extensions = vec!["cs".to_string()];

    let outcome = process_watcher_batch(
        &index,
        &None,
        &mut dirty,
        &mut removed,
        &root.to_string_lossy(),
        &extensions,
        &extensions,
        false,
        &test_trigram_build_gate(),
    );

    assert!(outcome.healthy);
    assert!(!outcome.index_changed);
}

#[cfg(windows)]
#[test]
fn test_process_batch_case_variant_reuses_existing_file_id() {
    let (_tmp, root, index) = make_batch_test_setup();
    let initial_files = index.read().unwrap().files.len();
    let case_variant = PathBuf::from(
        root.join("a.cs").to_string_lossy().to_ascii_uppercase()
    );
    std::fs::write(&case_variant, "class AlphaUpdated { NewService service; }").unwrap();

    let mut dirty = HashSet::from([case_variant]);
    let mut removed = HashSet::new();
    assert!(process_batch(
        &index,
        &None,
        &mut dirty,
        &mut removed,
        &test_trigram_build_gate(),
    ));

    let index = index.read().unwrap();
    assert_eq!(index.files.len(), initial_files);
    assert_eq!(index.path_to_id.as_ref().unwrap().len(), initial_files);
    assert!(!index.index.contains_key("httpclient"));
    assert!(index.index.contains_key("alphaupdated"));
}

#[test]
fn test_process_batch_removed_file() {
    let (_tmp, root, index) = make_batch_test_setup();

    let file_a = root.join("a.cs");

    let mut dirty = HashSet::new();
    let mut removed = HashSet::new();
    removed.insert(file_a);

    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());

    let idx = index.read().unwrap();
    // Tokens exclusive to file a should be gone
    assert!(!idx.index.contains_key("httpclient"),
        "token 'httpclient' from removed file should be gone");
    assert!(!idx.index.contains_key("alpha"),
        "token 'alpha' from removed file should be gone");
    // Tokens from file b should remain
    assert!(idx.index.contains_key("beta"),
        "token 'beta' from untouched file should remain");
    // path_to_id should not contain the removed file
    let path_key = crate::path_identity_key(&root.join("a.cs"));
    assert!(!idx.path_to_id.as_ref().unwrap().contains_key(&path_key),
        "removed file should not be in path_to_id");
    // removed set should be drained
    assert!(removed.is_empty(), "removed set should be drained after process_batch");
}

#[test]
fn test_process_batch_mixed_dirty_and_removed() {
    let (_tmp, root, index) = make_batch_test_setup();

    // Remove file a, modify file b (canonical root — see make_batch_test_setup docs).
    let file_a = root.join("a.cs");
    let file_b = root.join("b.cs");
    std::fs::write(&file_b, "class BetaModified { NewToken value; }").unwrap();

    let mut dirty = HashSet::new();
    dirty.insert(file_b);
    let mut removed = HashSet::new();
    removed.insert(file_a);

    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());

    let idx = index.read().unwrap();
    // File a tokens gone
    assert!(!idx.index.contains_key("httpclient"),
        "removed file's token should be gone");
    assert!(!idx.index.contains_key("alpha"),
        "removed file's token should be gone");
    // File b old tokens gone, new tokens present
    assert!(!idx.index.contains_key("ilogger"),
        "old token from modified file should be gone");
    assert!(idx.index.contains_key("betamodified"),
        "new token from modified file should be present");
    assert!(idx.index.contains_key("newtoken"),
        "new token from modified file should be present");
    // Both sets should be drained
    assert!(dirty.is_empty(), "dirty should be drained");
    assert!(removed.is_empty(), "removed should be drained");
}

#[test]
fn test_process_batch_new_file_in_dirty() {
    let (_tmp, root, index) = make_batch_test_setup();

    // Create a brand new file
    let file_c = root.join("c.cs");
    std::fs::write(&file_c, "class Gamma { UniqueToken gamma; }").unwrap();

    let mut dirty = HashSet::new();
    dirty.insert(file_c);
    let mut removed = HashSet::new();

    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());

    let idx = index.read().unwrap();
    // New tokens should be present
    assert!(idx.index.contains_key("gamma"),
        "new file token 'gamma' should be present");
    assert!(idx.index.contains_key("uniquetoken"),
        "new file token 'uniquetoken' should be present");
    // Old files untouched
    assert!(idx.index.contains_key("alpha"),
        "old token 'alpha' should remain");
    assert!(idx.index.contains_key("beta"),
        "old token 'beta' should remain");
    // New file should be in path_to_id
    let path_key = crate::path_identity_key(&root.join("c.cs"));
    assert!(idx.path_to_id.as_ref().unwrap().contains_key(&path_key),
        "new file should be in path_to_id");
    assert_eq!(idx.files.len(), 3, "should have 3 files after adding new one");
}

#[test]
fn test_process_batch_total_tokens_consistent() {
    let (tmp, _root, index) = make_batch_test_setup();

    // Modify file a
    let file_a = tmp.path().join("a.cs");
    std::fs::write(&file_a, "class X { }").unwrap();

    let mut dirty = HashSet::new();
    dirty.insert(file_a);
    let mut removed = HashSet::new();

    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());

    let idx = index.read().unwrap();
    // Verify total_tokens == sum of file_token_counts
    let sum: u64 = idx.file_token_counts.iter().map(|&c| c as u64).sum();
    assert_eq!(idx.total_tokens, sum,
        "total_tokens ({}) should equal sum of file_token_counts ({})", idx.total_tokens, sum);
}

// ─── shrink_if_oversized tests ──────────────────────────────────────

#[test]
fn test_shrink_if_oversized_no_shrink_needed() {
    // When capacity is close to len, no shrink should occur
    let mut index = make_test_index();
    index.path_to_id = Some(HashMap::new());
    // The index has small data — capacity should be close to len
    let cap_before: usize = index.index.values().map(|v| v.capacity()).sum();
    shrink_if_oversized(&mut index);
    let cap_after: usize = index.index.values().map(|v| v.capacity()).sum();
    // Capacity should not have changed (already tight)
    assert_eq!(cap_before, cap_after, "No shrink needed when capacity ≈ len");
}

#[test]
fn test_shrink_if_oversized_shrinks_posting_vecs() {
    let mut index = ContentIndex {
        root: ".".to_string(),
        files: vec!["f.cs".to_string()],
        index: HashMap::new(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };

    // Create a vec with large excess capacity
    let mut postings = Vec::with_capacity(100);
    postings.push(Posting { file_id: 0, lines: vec![1] });
    // capacity = 100, len = 1 → capacity > 2 * len → should shrink
    assert!(postings.capacity() > postings.len() * 2);
    index.index.insert("token".to_string(), postings);

    shrink_if_oversized(&mut index);

    let postings = index.index.get("token").unwrap();
    // After shrink_to_fit, capacity may still be > len but should be much less than 100
    assert!(postings.capacity() <= postings.len() * 2 || postings.capacity() < 100,
        "Posting vec should have been shrunk, capacity={}, len={}", postings.capacity(), postings.len());
}

#[test]
fn test_shrink_if_oversized_shrinks_main_index() {
    let mut index = ContentIndex {
        root: ".".to_string(),
        files: vec![],
        index: HashMap::with_capacity(1000),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    // Only 1 entry but capacity = 1000
    index.index.insert("token".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
    assert!(index.index.capacity() > index.index.len() * 2);

    shrink_if_oversized(&mut index);

    // After shrink, capacity should be much closer to len
    assert!(index.index.capacity() < 1000,
        "Main index HashMap should have been shrunk, capacity={}", index.index.capacity());
}

#[test]
fn test_shrink_if_oversized_shrinks_path_to_id() {
    let mut index = ContentIndex {
        root: ".".to_string(),
        files: vec![],
        index: HashMap::new(),
        extensions: vec!["cs".to_string()],
        path_to_id: Some(HashMap::with_capacity(500)),
        ..Default::default()
    };
    index.path_to_id.as_mut().unwrap().insert(PathBuf::from("f.cs"), 0);
    let p2id = index.path_to_id.as_ref().unwrap();
    assert!(p2id.capacity() > p2id.len() * 2);

    shrink_if_oversized(&mut index);

    let p2id = index.path_to_id.as_ref().unwrap();
    assert!(p2id.capacity() < 500,
        "path_to_id should have been shrunk, capacity={}", p2id.capacity());
}

#[test]
fn test_shrink_if_oversized_skips_when_no_path_to_id() {
    let mut index = ContentIndex {
        root: ".".to_string(),
        files: vec![],
        index: HashMap::new(),
        extensions: vec!["cs".to_string()],
        path_to_id: None,
        ..Default::default()
    };
    // Should not panic
    shrink_if_oversized(&mut index);
    assert!(index.path_to_id.is_none());
}


#[test]
fn test_process_batch_returns_false_on_poisoned_content_lock() {
    // Poison the RwLock by panicking inside a write guard
    let index = Arc::new(RwLock::new(ContentIndex {
        root: ".".to_string(),
        files: vec![],
        index: HashMap::new(),
        extensions: vec!["cs".to_string()],
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    }));

    // Poison the lock
    let index_clone = index.clone();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = index_clone.write().unwrap();
        panic!("intentional panic to poison RwLock");
    }));

    // Verify the lock is actually poisoned
    assert!(index.write().is_err(), "Lock should be poisoned");

    let mut dirty = HashSet::new();
    dirty.insert(PathBuf::from("test.cs"));
    let mut removed = HashSet::new();

    // process_batch should return false on poisoned lock
    let result = process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());
    assert!(!result, "process_batch should return false when content lock is poisoned");
}

#[test]
fn test_process_batch_returns_false_on_poisoned_def_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let test_file = tmp.path().join("test.cs");
    std::fs::write(&test_file, "class Test {}").unwrap();

    let index = Arc::new(RwLock::new(ContentIndex {
        root: tmp.path().to_string_lossy().to_string(),
        files: vec![],
        index: HashMap::new(),
        extensions: vec!["cs".to_string()],
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    }));

    let def_index = Arc::new(RwLock::new(crate::definitions::DefinitionIndex::default()));

    // Poison the def lock
    let def_clone = def_index.clone();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = def_clone.write().unwrap();
        panic!("intentional panic to poison def RwLock");
    }));

    assert!(def_index.write().is_err(), "Def lock should be poisoned");

    let mut dirty = HashSet::new();
    dirty.insert(test_file);
    let mut removed = HashSet::new();

    let result = process_batch(&index, &Some(def_index), &mut dirty, &mut removed, &test_trigram_build_gate());
    assert!(!result, "process_batch should return false when def lock is poisoned");
}

#[test]
fn test_process_batch_returns_true_on_healthy_locks() {
    let (tmp, _root, index) = make_batch_test_setup();
    let test_file = tmp.path().join("new_healthy.cs");
    std::fs::write(&test_file, "class Healthy { }").unwrap();

    let mut dirty = HashSet::new();
    dirty.insert(test_file);
    let mut removed = HashSet::new();

    let result = process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());
    assert!(result, "process_batch should return true when locks are healthy");
}


// ─── periodic_autosave tests ────────────────────────────────────────

#[test]
fn test_periodic_autosave_saves_both_indexes() {
    let tmp = tempfile::tempdir().unwrap();
    let index_base = tmp.path();

    // Create a content index with real data
    let content_index = Arc::new(RwLock::new(ContentIndex {
        root: tmp.path().to_string_lossy().to_string(),
        files: vec!["file.cs".to_string()],
        index: {
            let mut m = HashMap::new();
            m.insert("token".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
            m
        },
        total_tokens: 1,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![1],
        ..Default::default()
    }));

    // Create a definition index
    let def_index = Arc::new(RwLock::new(crate::definitions::DefinitionIndex {
        root: tmp.path().to_string_lossy().to_string(),
        extensions: vec!["cs".to_string()],
        files: vec!["file.cs".to_string()],
        definitions: vec![crate::definitions::DefinitionEntry {
            file_id: 0,
            name: "TestClass".to_string(),
            kind: crate::definitions::DefinitionKind::Class,
            line_start: 1,
            line_end: 10,
            parent: None,
            signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        }],
        path_to_id: {
            let mut m = HashMap::new();
            m.insert(PathBuf::from("file.cs"), 0u32);
            m
        },
        ..Default::default()
    }));

    // Call periodic_autosave
    periodic_autosave(&content_index, &Some(def_index), index_base);

    // Verify content index was saved to disk
    let content_path = crate::index::content_index_path_for(
        &tmp.path().to_string_lossy(), "cs", index_base
    );
    assert!(content_path.exists(), "Content index should be saved to disk: {:?}", content_path);

    // Verify definition index was saved to disk
    let def_path = crate::definitions::definition_index_path_for(
        &tmp.path().to_string_lossy(), "cs", index_base
    );
    assert!(def_path.exists(), "Definition index should be saved to disk: {:?}", def_path);
}

// ─── should_invalidate_file_index tests (P0-2 regression) ───────────────────

#[test]
fn test_should_invalidate_file_index_create() {
    use notify::EventKind;
    use notify::event::CreateKind;
    use crate::mcp::watcher::should_invalidate_file_index;
    assert!(should_invalidate_file_index(&EventKind::Create(CreateKind::Any)));
    assert!(should_invalidate_file_index(&EventKind::Create(CreateKind::File)));
}

#[test]
fn test_should_invalidate_file_index_remove() {
    use notify::EventKind;
    use notify::event::RemoveKind;
    use crate::mcp::watcher::should_invalidate_file_index;
    assert!(should_invalidate_file_index(&EventKind::Remove(RemoveKind::Any)));
    assert!(should_invalidate_file_index(&EventKind::Remove(RemoveKind::File)));
}

#[test]
fn test_classify_event_paths_preserves_rename_roles() {
    use notify::EventKind;
    use notify::event::{ModifyKind, RenameMode};

    let old_path = std::path::PathBuf::from("old.cs");
    let new_path = std::path::PathBuf::from("new.cs");
    let mut dirty = HashSet::new();
    let mut removed = HashSet::new();

    assert!(classify_event_paths(
        &EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
        &[old_path.clone(), new_path.clone()],
        |_| true,
        &mut dirty,
        &mut removed,
    ));
    assert_eq!(dirty, HashSet::from([new_path.clone()]));
    assert_eq!(removed, HashSet::from([old_path.clone()]));

    dirty.clear();
    removed.clear();
    assert!(classify_event_paths(
        &EventKind::Modify(ModifyKind::Name(RenameMode::From)),
        std::slice::from_ref(&old_path),
        |_| true,
        &mut dirty,
        &mut removed,
    ));
    assert!(dirty.is_empty());
    assert_eq!(removed, HashSet::from([old_path.clone()]));

    dirty.clear();
    removed.clear();
    assert!(classify_event_paths(
        &EventKind::Modify(ModifyKind::Name(RenameMode::To)),
        std::slice::from_ref(&new_path),
        |_| true,
        &mut dirty,
        &mut removed,
    ));
    assert_eq!(dirty, HashSet::from([new_path]));
    assert!(removed.is_empty());
}

#[test]
fn test_classify_event_paths_rename_any_uses_disk_state() {
    use notify::EventKind;
    use notify::event::{ModifyKind, RenameMode};

    let temp = tempfile::tempdir().unwrap();
    let existing = temp.path().join("existing.cs");
    let missing = temp.path().join("missing.cs");
    std::fs::write(&existing, "class Existing {}\n").unwrap();
    let mut dirty = HashSet::new();
    let mut removed = HashSet::new();

    assert!(classify_event_paths(
        &EventKind::Modify(ModifyKind::Name(RenameMode::Any)),
        &[missing.clone(), existing.clone()],
        |_| true,
        &mut dirty,
        &mut removed,
    ));
    assert_eq!(dirty, HashSet::from([existing]));
    assert_eq!(removed, HashSet::from([missing]));
}

#[test]
fn test_classify_event_paths_preserves_roles_across_extension_filter() {
    use notify::EventKind;
    use notify::event::{ModifyKind, RenameMode};

    let old_text = std::path::PathBuf::from("old.txt");
    let new_code = std::path::PathBuf::from("new.cs");
    let mut dirty = HashSet::new();
    let mut removed = HashSet::new();
    let cs_only = |path: &std::path::Path| matches_extensions(path, &["cs".to_string()]);

    assert!(classify_event_paths(
        &EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
        &[old_text, new_code.clone()],
        cs_only,
        &mut dirty,
        &mut removed,
    ));
    assert_eq!(dirty, HashSet::from([new_code]));
    assert!(removed.is_empty());

    let old_code = std::path::PathBuf::from("old.cs");
    let new_text = std::path::PathBuf::from("new.txt");
    dirty.clear();
    assert!(classify_event_paths(
        &EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
        &[old_code.clone(), new_text],
        cs_only,
        &mut dirty,
        &mut removed,
    ));
    assert!(dirty.is_empty());
    assert_eq!(removed, HashSet::from([old_code]));
}

#[test]
fn test_classify_event_paths_last_event_wins() {
    use notify::EventKind;
    use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};

    let old_path = std::path::PathBuf::from("old.cs");
    let new_path = std::path::PathBuf::from("new.cs");
    let mut dirty = HashSet::from([old_path.clone()]);
    let mut removed = HashSet::from([new_path.clone()]);

    assert!(classify_event_paths(
        &EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
        &[old_path.clone(), new_path.clone()],
        |_| true,
        &mut dirty,
        &mut removed,
    ));
    assert_eq!(dirty, HashSet::from([new_path.clone()]));
    assert_eq!(removed, HashSet::from([old_path.clone()]));

    assert!(classify_event_paths(
        &EventKind::Create(CreateKind::File),
        std::slice::from_ref(&old_path),
        |_| true,
        &mut dirty,
        &mut removed,
    ));
    assert!(dirty.contains(&old_path));
    assert!(!removed.contains(&old_path));

    assert!(classify_event_paths(
        &EventKind::Remove(RemoveKind::File),
        std::slice::from_ref(&new_path),
        |_| true,
        &mut dirty,
        &mut removed,
    ));
    assert!(!dirty.contains(&new_path));
    assert!(removed.contains(&new_path));
}

#[test]
fn test_classify_event_paths_rename_delete_removes_both_paths() {
    use notify::EventKind;
    use notify::event::{ModifyKind, RemoveKind, RenameMode};

    let old_path = std::path::PathBuf::from("old.cs");
    let new_path = std::path::PathBuf::from("new.cs");
    let mut dirty = HashSet::new();
    let mut removed = HashSet::new();

    assert!(classify_event_paths(
        &EventKind::Modify(ModifyKind::Any),
        std::slice::from_ref(&old_path),
        |_| true,
        &mut dirty,
        &mut removed,
    ));
    assert!(classify_event_paths(
        &EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
        &[old_path.clone(), new_path.clone()],
        |_| true,
        &mut dirty,
        &mut removed,
    ));
    assert_eq!(dirty, HashSet::from([new_path.clone()]));
    assert_eq!(removed, HashSet::from([old_path.clone()]));

    assert!(classify_event_paths(
        &EventKind::Remove(RemoveKind::File),
        std::slice::from_ref(&new_path),
        |_| true,
        &mut dirty,
        &mut removed,
    ));
    assert!(dirty.is_empty());
    assert_eq!(removed, HashSet::from([old_path, new_path]));
}

#[test]
fn test_same_directory_rename_reconciles_content_definitions_and_calls() {
    use notify::EventKind;
    use notify::event::{ModifyKind, RenameMode};

    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let old_path = root.join("RenameSource.cs");
    let new_path = root.join("RenameTarget.cs");
    std::fs::write(
        &old_path,
        r#"public sealed class RenameLifecycleMarker {
    public void Execute() { }
}
public sealed class RenameLifecycleCaller {
    public void Call() => new RenameLifecycleMarker().Execute();
}
"#,
    )
    .unwrap();

    let content = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "cs".to_string(),
        threads: 1,
        ..Default::default()
    })
    .unwrap();
    let content = Arc::new(RwLock::new(build_watch_index_from(content)));

    let mut definitions = crate::definitions::DefinitionIndex {
        root: root.to_string_lossy().to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    crate::definitions::update_file_definitions(&mut definitions, &old_path);
    let old_definition_id = *definitions
        .path_to_id
        .get(&crate::path_identity_key(&old_path))
        .expect("old definition path must be indexed");
    let definitions = Arc::new(RwLock::new(definitions));

    std::fs::rename(&old_path, &new_path).unwrap();
    let mut dirty = HashSet::new();
    let mut removed = HashSet::new();
    assert!(classify_event_paths(
        &EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
        &[old_path.clone(), new_path.clone()],
        |_| true,
        &mut dirty,
        &mut removed,
    ));

    let extensions = vec!["cs".to_string()];
    assert!(process_watcher_batch(
        &content,
        &Some(Arc::clone(&definitions)),
        &mut dirty,
        &mut removed,
        &root.to_string_lossy(),
        &extensions,
        &extensions,
        false,
        &test_trigram_build_gate(),
    ).healthy);
    assert!(dirty.is_empty());
    assert!(removed.is_empty());

    let old_key = crate::path_identity_key(&old_path);
    let new_key = crate::path_identity_key(&new_path);
    let content = content.read().unwrap();
    let paths = content.path_to_id.as_ref().unwrap();
    assert!(!paths.contains_key(&old_key));
    let new_content_id = *paths.get(&new_key).expect("new content path must be indexed");
    assert_eq!(
        crate::path_identity_key(std::path::Path::new(&content.files[new_content_id as usize])),
        new_key
    );
    let marker_postings = content.index.get("renamelifecyclemarker").unwrap();
    assert!(marker_postings.iter().all(|posting| posting.file_id == new_content_id));
    drop(content);

    let definitions = definitions.read().unwrap();
    assert!(!definitions.path_to_id.contains_key(&old_key));
    let new_definition_id = *definitions
        .path_to_id
        .get(&new_key)
        .expect("new definition path must be indexed");
    assert!(definitions.files[old_definition_id as usize].is_empty());
    assert_eq!(
        crate::path_identity_key(std::path::Path::new(
            &definitions.files[new_definition_id as usize]
        )),
        new_key
    );
    let active = definitions.file_index.get(&new_definition_id).unwrap();
    let active_names: HashSet<&str> = active
        .iter()
        .map(|index| definitions.definitions[*index as usize].name.as_str())
        .collect();
    assert!(active_names.contains("RenameLifecycleMarker"));
    assert!(active_names.contains("RenameLifecycleCaller"));
    assert!(active_names.contains("Call"));
    assert!(active_names.contains("Execute"));

    let call_index = *active
        .iter()
        .find(|index| definitions.definitions[**index as usize].name == "Call")
        .expect("Call method must be indexed");
    assert!(definitions.method_calls[&call_index]
        .iter()
        .any(|call| call.method_name == "Execute"));
}


#[cfg(windows)]
#[test]
fn test_case_only_rename_keeps_one_content_and_definition_identity() {
    use notify::EventKind;
    use notify::event::{ModifyKind, RenameMode};

    let (_temp, root, content) = make_batch_test_setup();
    let old_path = root.join("a.cs");
    let new_path = root.join("A.CS");
    let identity = crate::path_identity_key(&old_path);

    let mut definitions = crate::definitions::DefinitionIndex {
        root: root.to_string_lossy().to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    crate::definitions::update_file_definitions(&mut definitions, &old_path);
    let old_definition_id = definitions.path_to_id[&identity];
    let definitions = Arc::new(RwLock::new(definitions));

    std::fs::rename(&old_path, &new_path).unwrap();
    let mut dirty = HashSet::new();
    let mut removed = HashSet::new();
    assert!(classify_event_paths(
        &EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
        &[old_path, new_path],
        |_| true,
        &mut dirty,
        &mut removed,
    ));

    let extensions = vec!["cs".to_string()];
    assert!(process_watcher_batch(
        &content,
        &Some(Arc::clone(&definitions)),
        &mut dirty,
        &mut removed,
        &root.to_string_lossy(),
        &extensions,
        &extensions,
        false,
        &test_trigram_build_gate(),
    ).healthy);

    let content = content.read().unwrap();
    assert_eq!(content.live_file_count(), 2);
    assert_eq!(content.path_to_id.as_ref().unwrap().len(), 2);
    assert!(content.path_to_id.as_ref().unwrap().contains_key(&identity));
    assert_eq!(content.index["alpha"].len(), 1);
    drop(content);

    let definitions = definitions.read().unwrap();
    assert_eq!(definitions.live_file_count(), 1);
    assert_eq!(definitions.path_to_id.len(), 1);
    let new_definition_id = definitions.path_to_id[&identity];
    assert_ne!(new_definition_id, old_definition_id);
    assert!(definitions.files[old_definition_id as usize].is_empty());
    assert!(definitions.name_index.contains_key("alpha"));
}

#[test]
fn test_definition_parse_failure_tombstones_path_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let path = root.join("Disappeared.cs");
    let stable_path = root.join("Stable.cs");
    std::fs::write(&path, "public sealed class DisappearedMarker {}\n").unwrap();
    std::fs::write(&stable_path, "public sealed class StableMarker {}\n").unwrap();

    let mut index = crate::definitions::DefinitionIndex {
        root: root.to_string_lossy().to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    crate::definitions::update_file_definitions(&mut index, &path);
    crate::definitions::update_file_definitions(&mut index, &stable_path);
    let path_key = crate::path_identity_key(&path);
    let file_id = *index.path_to_id.get(&path_key).unwrap();
    let index = Some(Arc::new(RwLock::new(index)));

    std::fs::remove_file(&path).unwrap();
    let result = update_definition_index(&index, &[], std::slice::from_ref(&path));
    assert!(result.ok);
    assert_eq!(result.applied_dirty, 0);

    let index = index.as_ref().unwrap().read().unwrap();
    assert!(!index.path_to_id.contains_key(&path_key));
    assert!(index.files[file_id as usize].is_empty());
    assert!(!index.name_index.contains_key("disappearedmarker"));
    assert!(index.name_index.contains_key("stablemarker"));
    assert!(!index.file_index.contains_key(&file_id));
    let active_definitions = index.file_index.values().map(Vec::len).sum::<usize>();
    assert_eq!(active_definitions, 1);
    assert_eq!(index.definitions.len(), active_definitions);
}

#[cfg(feature = "lang-typescript")]
#[test]
fn transient_definition_read_race_preserves_graph_and_requeues_dirty_path() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let path = root.join("component.ts");
    std::fs::write(
        &path,
        "@Component({ selector: 'app-child' }) export class Component {}",
    )
    .unwrap();
    let definition_index = Arc::new(RwLock::new(
        crate::definitions::build_definition_index(
            &crate::definitions::DefIndexArgs {
                dir: root.to_string_lossy().to_string(),
                ext: "ts".to_string(),
                threads: 1,
                respect_git_exclude: false,
            },
        ),
    ));
    let generation = definition_index.read().unwrap().definition_generation;
    crate::definitions::install_definition_source_read_error(
        &path,
        std::io::ErrorKind::WouldBlock,
    );

    let result = update_definition_index(
        &Some(Arc::clone(&definition_index)),
        &[],
        std::slice::from_ref(&path),
    );
    crate::definitions::remove_definition_source_read_error(&path);

    assert!(result.ok);
    assert_eq!(result.applied_dirty, 0);
    assert_eq!(result.retry_dirty_paths, vec![path.clone()]);
    assert!(result.retry_removed_paths.is_empty());
    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.definition_generation, generation);
    assert!(definition_index
        .path_to_id
        .contains_key(&crate::path_identity_key(&path)));
    assert!(definition_index.selector_index.contains_key("app-child"));
}

#[cfg(feature = "lang-typescript")]
#[test]
fn transient_definition_input_does_not_starve_stable_batch_peer() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let busy_path = root.join("busy.ts");
    let stable_path = root.join("stable.ts");
    std::fs::write(
        &busy_path,
        "@Component({ selector: 'app-busy-old' }) export class Busy {}",
    )
    .unwrap();
    std::fs::write(
        &stable_path,
        "@Component({ selector: 'app-stable-old' }) export class Stable {}",
    )
    .unwrap();
    let definition_index = Arc::new(RwLock::new(
        crate::definitions::build_definition_index(
            &crate::definitions::DefIndexArgs {
                dir: root.to_string_lossy().to_string(),
                ext: "ts".to_string(),
                threads: 1,
                respect_git_exclude: false,
            },
        ),
    ));
    let generation = definition_index.read().unwrap().definition_generation;
    std::fs::write(
        &busy_path,
        "@Component({ selector: 'app-busy-new' }) export class Busy {}",
    )
    .unwrap();
    std::fs::write(
        &stable_path,
        "@Component({ selector: 'app-stable-new' }) export class Stable {}",
    )
    .unwrap();
    crate::definitions::install_definition_source_read_error(
        &busy_path,
        std::io::ErrorKind::WouldBlock,
    );

    let result = update_definition_index(
        &Some(Arc::clone(&definition_index)),
        &[],
        &[busy_path.clone(), stable_path],
    );
    crate::definitions::remove_definition_source_read_error(&busy_path);

    assert!(result.ok);
    assert!(result.applied_changes);
    assert_eq!(result.applied_dirty, 1);
    assert_eq!(result.retry_dirty_paths, vec![busy_path]);
    assert!(result.retry_removed_paths.is_empty());
    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.definition_generation, generation + 1);
    assert!(definition_index.selector_index.contains_key("app-busy-old"));
    assert!(!definition_index.selector_index.contains_key("app-busy-new"));
    assert!(!definition_index.selector_index.contains_key("app-stable-old"));
    assert!(definition_index.selector_index.contains_key("app-stable-new"));
}

#[cfg(feature = "lang-typescript")]
#[test]
fn definition_reactivation_escalates_to_write_lock_only_for_exhausted_input() {
    let path = std::path::PathBuf::from("q:/repo/component.ts");
    let definition_index = Some(Arc::new(RwLock::new(
        crate::definitions::DefinitionIndex::default(),
    )));
    let (_, has_exhausted_dirty) = super::inspect_definition_batch(
        &definition_index,
        &[],
        std::slice::from_ref(&path),
    );
    assert!(!has_exhausted_dirty);

    let read_guard = definition_index.as_ref().unwrap().read().unwrap();
    let worker_index = definition_index.clone();
    let worker_path = path.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = super::reactivate_exhausted_definition_inputs(
            &worker_index,
            std::slice::from_ref(&worker_path),
            false,
            None,
        );
        sender.send(result).unwrap();
    });
    let result = receiver.recv_timeout(std::time::Duration::from_secs(1));
    drop(read_guard);
    worker.join().unwrap();
    assert!(result.unwrap(), "common path must not request a write lock");

    definition_index
        .as_ref()
        .unwrap()
        .write()
        .unwrap()
        .pending_definition_inputs
        .insert(
            crate::path_identity_key(&path),
            crate::definitions::PendingDefinitionInput {
                attempts: crate::definitions::MAX_TRANSIENT_DEFINITION_ATTEMPTS,
                observed_revision: None,
            },
        );
    let (_, has_exhausted_dirty) = super::inspect_definition_batch(
        &definition_index,
        &[],
        std::slice::from_ref(&path),
    );
    assert!(has_exhausted_dirty);
    assert!(super::reactivate_exhausted_definition_inputs(
        &definition_index,
        std::slice::from_ref(&path),
        has_exhausted_dirty,
        None,
    ));
    assert!(definition_index
        .as_ref()
        .unwrap()
        .read()
        .unwrap()
        .pending_definition_inputs
        .is_empty());
}

#[cfg(feature = "lang-typescript")]
#[test]
fn persistent_permission_denied_converges_after_bounded_definition_retries() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let path = root.join("component.ts");
    std::fs::write(
        &path,
        "@Component({ selector: 'app-child' }) export class Component {}",
    )
    .unwrap();
    let definition_index = Arc::new(RwLock::new(
        crate::definitions::build_definition_index(
            &crate::definitions::DefIndexArgs {
                dir: root.to_string_lossy().to_string(),
                ext: "ts".to_string(),
                threads: 1,
                respect_git_exclude: false,
            },
        ),
    ));
    let generation = definition_index.read().unwrap().definition_generation;
    crate::definitions::install_definition_source_read_error(
        &path,
        std::io::ErrorKind::PermissionDenied,
    );

    for attempt in 1..=crate::definitions::MAX_TRANSIENT_DEFINITION_ATTEMPTS {
        let result = update_definition_index(
            &Some(Arc::clone(&definition_index)),
            &[],
            std::slice::from_ref(&path),
        );
        assert!(result.ok);
        if attempt < crate::definitions::MAX_TRANSIENT_DEFINITION_ATTEMPTS {
            assert!(!result.applied_changes);
            assert_eq!(result.retry_dirty_paths, vec![path.clone()]);
        } else {
            assert!(result.applied_changes);
            assert_eq!(result.applied_paths, vec![path.clone()]);
            assert!(result.retry_dirty_paths.is_empty());
        }
    }
    crate::definitions::remove_definition_source_read_error(&path);

    {
        let definition_index = definition_index.read().unwrap();
        assert_eq!(definition_index.definition_generation, generation + 1);
        assert_eq!(
            definition_index
                .pending_definition_inputs
                .get(&crate::path_identity_key(&path))
                .map(|pending| pending.attempts),
            Some(crate::definitions::MAX_TRANSIENT_DEFINITION_ATTEMPTS)
        );
        assert!(!definition_index
            .path_to_id
            .contains_key(&crate::path_identity_key(&path)));
        assert!(!definition_index.selector_index.contains_key("app-child"));
        assert_eq!(definition_index.freshness_reason(), Some("definition_input_unavailable"));
    }

    std::fs::write(
        &path,
        "@Component({ selector: 'app-recovered' }) export class Component {}",
    )
    .unwrap();
    let result = update_definition_index(
        &Some(Arc::clone(&definition_index)),
        &[],
        std::slice::from_ref(&path),
    );
    assert!(result.applied_changes);
    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.definition_generation, generation + 2);
    assert!(definition_index.pending_definition_inputs.is_empty());
    assert!(definition_index.selector_index.contains_key("app-recovered"));
    assert_eq!(definition_index.freshness_reason(), None);
}

#[cfg(feature = "lang-typescript")]
#[test]
fn watcher_dirty_set_stops_requeueing_persistent_permission_denied() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let path = root.join("component.ts");
    std::fs::write(
        &path,
        "@Component({ selector: 'app-child' }) export class Component {}",
    )
    .unwrap();
    let definition_index = Some(Arc::new(RwLock::new(
        crate::definitions::build_definition_index(
            &crate::definitions::DefIndexArgs {
                dir: root.to_string_lossy().to_string(),
                ext: "ts".to_string(),
                threads: 1,
                respect_git_exclude: false,
            },
        ),
    )));
    let content_index = Arc::new(RwLock::new(ContentIndex::default()));
    crate::definitions::install_definition_source_read_error(
        &path,
        std::io::ErrorKind::PermissionDenied,
    );
    let mut dirty = HashSet::from([path.clone()]);
    let mut removed = HashSet::new();

    for attempt in 1..=crate::definitions::MAX_TRANSIENT_DEFINITION_ATTEMPTS {
        let outcome = super::process_watcher_batch(
            &content_index,
            &definition_index,
            &mut dirty,
            &mut removed,
            &root.to_string_lossy(),
            &["ts".to_string()],
            &["ts".to_string()],
            false,
            &test_trigram_build_gate(),
        );
        assert!(outcome.healthy);
        if attempt < crate::definitions::MAX_TRANSIENT_DEFINITION_ATTEMPTS {
            assert_eq!(dirty.len(), 1);
            assert_eq!(
                crate::path_identity_key(dirty.iter().next().unwrap()),
                crate::path_identity_key(&path)
            );
        } else {
            assert!(dirty.is_empty(), "bounded retry must converge");
            assert!(outcome.index_changed);
        }
    }
    crate::definitions::remove_definition_source_read_error(&path);

    let definition_index = definition_index.as_ref().unwrap().read().unwrap();
    assert_eq!(
        definition_index
            .pending_definition_inputs
            .get(&crate::path_identity_key(&path))
            .map(|pending| pending.attempts),
        Some(crate::definitions::MAX_TRANSIENT_DEFINITION_ATTEMPTS)
    );
    assert!(!definition_index.selector_index.contains_key("app-child"));
}


#[test]
fn test_should_invalidate_file_index_rename_triggers_rebuild() {
    use notify::EventKind;
    use notify::event::{ModifyKind, RenameMode};
    use crate::mcp::watcher::should_invalidate_file_index;
    // Regression test for P0-2: rename events must trigger file index rebuild
    assert!(should_invalidate_file_index(&EventKind::Modify(ModifyKind::Name(RenameMode::Any))));
    assert!(should_invalidate_file_index(&EventKind::Modify(ModifyKind::Name(RenameMode::From))));
    assert!(should_invalidate_file_index(&EventKind::Modify(ModifyKind::Name(RenameMode::To))));
}

#[test]
fn test_should_invalidate_file_index_modify_any() {
    use notify::EventKind;
    use notify::event::ModifyKind;
    use crate::mcp::watcher::should_invalidate_file_index;
    assert!(should_invalidate_file_index(&EventKind::Modify(ModifyKind::Any)));
}

#[test]
fn test_should_invalidate_file_index_data_change_invalidates() {
    use notify::EventKind;
    use notify::event::{ModifyKind, DataChange};
    use crate::mcp::watcher::should_invalidate_file_index;
    // MCP-WCH-001: data-only changes now also invalidate the file-list
    // index (safe over-approximation). Previously only Create/Remove/
    // Modify(Name)/Modify(Any) invalidated, which left newly-created
    // files invisible to xray_fast on Windows/macOS until the periodic
    // rescan ran (notify-rs delivers Modify(Other)/Modify(Metadata)
    // for new files in those backends).
    assert!(should_invalidate_file_index(&EventKind::Modify(ModifyKind::Data(DataChange::Content))));
}

#[test]
fn test_should_invalidate_file_index_modify_other_and_metadata_invalidate() {
    use notify::EventKind;
    use notify::event::{ModifyKind, MetadataKind};
    use crate::mcp::watcher::should_invalidate_file_index;
    // MCP-WCH-001 regression test: Windows/ReadDirectoryChangesW and
    // macOS/FSEvents-degraded routinely deliver Modify(Other) and
    // Modify(Metadata) for newly-created files. Both must invalidate
    // the file-list index or xray_fast will miss the new file.
    assert!(should_invalidate_file_index(&EventKind::Modify(ModifyKind::Other)));
    assert!(should_invalidate_file_index(&EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any))));
}

#[test]
fn test_should_invalidate_file_index_access_does_not_invalidate() {
    use notify::EventKind;
    use crate::mcp::watcher::should_invalidate_file_index;
    assert!(!should_invalidate_file_index(&EventKind::Access(notify::event::AccessKind::Any)));
}


#[test]
fn test_periodic_autosave_skips_empty_indexes() {
    let tmp = tempfile::tempdir().unwrap();
    let index_base = tmp.path();

    // Create empty indexes
    let content_index = Arc::new(RwLock::new(ContentIndex::default()));
    let def_index = Arc::new(RwLock::new(crate::definitions::DefinitionIndex::default()));

    // Call periodic_autosave — should not write anything
    periodic_autosave(&content_index, &Some(def_index), index_base);

    // Verify no files written
    let entries: Vec<_> = std::fs::read_dir(index_base)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.ends_with(".word-search") || name.ends_with(".code-structure")
        })
        .collect();
    assert!(entries.is_empty(), "Empty indexes should not be saved to disk");
}

// Regression: an index whose live_file_count() == 0 but whose allocator
// (`idx.files`) has grown is NOT pristine — it represents a "had files,
// all removed" state. The autosave gate must still checkpoint it so a
// forced kill doesn't resurrect the previous on-disk state next session.
// See user-stories/stale-content-index-files-counter.md (review finding).
#[test]
fn test_periodic_autosave_checkpoints_post_removal_empty_index() {
    let tmp = tempfile::tempdir().unwrap();
    let index_base = tmp.path();
    let root = tmp.path().to_string_lossy().to_string();

    // Content index: allocator grew to 1 slot, then file was removed
    // (slot tombstoned, path_to_id empty). live_file_count() == 0
    // but `files.len() == 1`.
    let content_index = Arc::new(RwLock::new(ContentIndex {
        root: root.clone(),
        files: vec![String::new()],
        index: HashMap::new(),
        total_tokens: 0,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![0],
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    }));
    let def_index = Arc::new(RwLock::new(crate::definitions::DefinitionIndex {
        root: root.clone(),
        files: vec![String::new()],
        path_to_id: HashMap::new(),
        ..Default::default()
    }));

    periodic_autosave(&content_index, &Some(def_index), index_base);

    let content_path = crate::index::content_index_path_for(&root, "cs", index_base);
    assert!(
        content_path.exists(),
        "Post-removal-empty content index MUST be checkpointed so it doesn't \
         resurrect on forced-kill restart"
    );
}

#[test]
fn test_periodic_autosave_no_def_index() {
    let tmp = tempfile::tempdir().unwrap();
    let index_base = tmp.path();

    let content_index = Arc::new(RwLock::new(ContentIndex {
        root: tmp.path().to_string_lossy().to_string(),
        files: vec!["file.cs".to_string()],
        index: {
            let mut m = HashMap::new();
            m.insert("token".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
            m
        },
        total_tokens: 1,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![1],
        ..Default::default()
    }));

    // No definition index
    periodic_autosave(&content_index, &None, index_base);

    // Content index should be saved
    let content_path = crate::index::content_index_path_for(
        &tmp.path().to_string_lossy(), "cs", index_base
    );
    assert!(content_path.exists(), "Content index should be saved even without def index");
}


// ─── Tests for non-blocking content index building blocks ───────────────

#[test]
fn test_tokenize_file_standalone_returns_tokens() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("test.cs");
    std::fs::write(&file, "class UserService { HttpClient client; }").unwrap();

    let result = tokenize_file_standalone(&file).unwrap();
    assert_eq!(result.path, file);
    assert!(result.total_tokens > 0, "should have tokens");
    assert!(result.tokens.contains_key("userservice"), "should contain 'userservice' token");
    assert!(result.tokens.contains_key("httpclient"), "should contain 'httpclient' token");
    assert!(result.tokens.contains_key("client"), "should contain 'client' token");
}

#[test]
fn test_tokenize_file_standalone_nonexistent_file_returns_none() {
    let result = tokenize_file_standalone(Path::new("/nonexistent/path/file.cs"));
    assert!(result.is_none(), "nonexistent file should return None");
}

#[test]
fn test_tokenize_file_standalone_line_numbers_correct() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("test.cs");
    std::fs::write(&file, "alpha\nbeta\nalpha").unwrap();

    let result = tokenize_file_standalone(&file).unwrap();
    let alpha_lines = result.tokens.get("alpha").unwrap();
    assert_eq!(alpha_lines, &vec![1u32, 3], "alpha should appear on lines 1 and 3");
    let beta_lines = result.tokens.get("beta").unwrap();
    assert_eq!(beta_lines, &vec![2u32], "beta should appear on line 2");
}

#[test]
fn test_apply_tokenized_file_new_file() {
    let mut index = ContentIndex {
        files: vec!["existing.cs".to_string()],
        index: HashMap::new(),
        total_tokens: 5,
        file_token_counts: vec![5],
        path_to_id: Some({
            let mut m = HashMap::new();
            m.insert(PathBuf::from("existing.cs"), 0u32);
            m
        }),
        ..Default::default()
    };

    let result = TokenizedFileResult {
        path: PathBuf::from("new_file.cs"),
        tokens: {
            let mut t = HashMap::new();
            t.insert("hello".to_string(), vec![1u32]);
            t.insert("world".to_string(), vec![1u32, 2]);
            t
        },
        total_tokens: 3,
    };

    apply_tokenized_file(&mut index, result, true);

    assert_eq!(index.files.len(), 2, "should have 2 files");
    assert_eq!(index.files[1], "new_file.cs");
    assert_eq!(index.total_tokens, 5 + 3, "total_tokens should be updated");
    assert_eq!(index.file_token_counts[1], 3);
    assert!(index.index.contains_key("hello"), "should have 'hello' in inverted index");
    assert!(index.index.contains_key("world"), "should have 'world' in inverted index");

    // Verify postings have correct file_id
    let hello_postings = &index.index["hello"];
    assert_eq!(hello_postings[0].file_id, 1);
}

#[test]
fn test_apply_tokenized_file_existing_file() {
    let mut index = ContentIndex {
        files: vec!["file.cs".to_string()],
        index: HashMap::new(),
        total_tokens: 0,
        file_token_counts: vec![0],
        path_to_id: Some({
            let mut m = HashMap::new();
            m.insert(PathBuf::from("file.cs"), 0u32);
            m
        }),
        ..Default::default()
    };

    let result = TokenizedFileResult {
        path: PathBuf::from("file.cs"),
        tokens: {
            let mut t = HashMap::new();
            t.insert("updated".to_string(), vec![1u32]);
            t
        },
        total_tokens: 1,
    };

    apply_tokenized_file(&mut index, result, true);

    assert_eq!(index.files.len(), 1, "should still have 1 file (existing)");
    assert_eq!(index.total_tokens, 1, "total_tokens should be updated");
    assert_eq!(index.file_token_counts[0], 1);
    let postings = &index.index["updated"];
    assert_eq!(postings[0].file_id, 0, "should use existing file_id");
}

#[test]
fn test_apply_tokenized_file_no_path_to_id() {
    let mut index = ContentIndex {
        path_to_id: None,
        ..Default::default()
    };

    let result = TokenizedFileResult {
        path: PathBuf::from("file.cs"),
        tokens: HashMap::new(),
        total_tokens: 0,
    };

    // Should not panic — just return early
    apply_tokenized_file(&mut index, result, true);
    assert_eq!(index.total_tokens, 0);
}

#[test]
fn test_nonblocking_update_content_index_tokens_consistent() {
    let (tmp, _root, index) = make_batch_test_setup();

    // Modify file a
    let file_a = tmp.path().join("a.cs");
    std::fs::write(&file_a, "class NewClass { int value; }").unwrap();

    let mut dirty = HashSet::new();
    dirty.insert(file_a);
    let mut removed = HashSet::new();

    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());

    let idx = index.read().unwrap();
    // Verify total_tokens == sum of file_token_counts (consistency invariant)
    let sum: u64 = idx.file_token_counts.iter().map(|&c| c as u64).sum();
    assert_eq!(idx.total_tokens, sum,
        "total_tokens ({}) should equal sum of file_token_counts ({}) after nonblocking update",
        idx.total_tokens, sum);
}

#[test]
fn test_nonblocking_update_content_index_dirty_tokenize_failure_preserves_old_postings() {
    // Simulate a dirty event for a file that becomes unreadable before the
    // watcher tokenizes it. The safe behavior is stale-but-consistent: keep the
    // old postings/counts, and let a later watcher/rescan event repair it.
    let (_tmp, root, index) = make_batch_test_setup();
    let file_a = root.join("a.cs");
    let clean_a = crate::clean_path(&file_a.to_string_lossy());
    std::fs::remove_file(&file_a).unwrap();

    let before = {
        let idx = index.read().unwrap();
        (idx.created_at, idx.trigram_dirty)
    };

    let mut dirty = HashSet::new();
    dirty.insert(PathBuf::from(&clean_a));
    let mut removed = HashSet::new();

    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());

    let idx = index.read().unwrap();
    assert!(idx.index.contains_key("alpha"), "failed dirty retokenize must leave old postings intact");
    assert!(idx.index["class"].iter().any(|posting| posting.file_id == 0));
    assert_eq!(idx.file_token_counts[0], 10);
    assert_eq!(idx.created_at, before.0, "failed retokenize must not advance retry watermark");
    assert_eq!(idx.trigram_dirty, before.1, "failed retokenize must not mark trigram dirty");
    let sum: u64 = idx.file_token_counts.iter().map(|&count| count as u64).sum();
    assert_eq!(idx.total_tokens, sum);
}

#[test]
fn test_reindex_paths_sync_dirty_tokenize_failure_reports_no_content_update() {
    let (_tmp, root, index) = make_batch_test_setup();
    let file_a = root.join("a.cs");
    let clean_a = crate::clean_path(&file_a.to_string_lossy());
    std::fs::remove_file(&file_a).unwrap();

    let stats = reindex_paths_sync(
        &index,
        &None,
        &[PathBuf::from(&clean_a)],
        &[],
        &["cs".to_string()],
    );

    assert_eq!(stats.content_updated, 0, "failed dirty tokenization is not an applied content update");
    assert!(!stats.content_lock_poisoned);
    let idx = index.read().unwrap();
    assert!(idx.index.contains_key("alpha"));
    assert_eq!(idx.file_token_counts[0], 10);
}

#[cfg(windows)]
#[derive(Clone, Copy)]
enum ContentReadFailureUpdate {
    Reconcile,
    Watcher,
    Sync,
}

#[cfg(windows)]
fn assert_content_read_failure_recovers(
    update: ContentReadFailureUpdate,
    mixed: bool,
    restart: bool,
) {
    use std::os::windows::fs::OpenOptionsExt;

    let (_tmp, root, mut index) = make_batch_test_setup();
    let file_a = root.join("a.cs");
    let file_b = root.join("b.cs");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let baseline = now - 60;
    let modified = UNIX_EPOCH + Duration::from_secs(now - 20);
    let set_modified = |path: &Path, time| {
        std::fs::OpenOptions::new().write(true).open(path).unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(time)).unwrap();
    };
    index.write().unwrap().created_at = baseline;
    std::fs::write(&file_a, "class AlphaRecovered {}").unwrap();
    set_modified(&file_a, modified);
    if mixed {
        std::fs::write(&file_b, "class BetaUpdated {}").unwrap();
        set_modified(&file_b, modified);
    } else {
        set_modified(&file_b, UNIX_EPOCH + Duration::from_secs(now - 120));
    }

    let lock = std::fs::OpenOptions::new()
        .read(true).share_mode(0).open(&file_a).unwrap();
    assert_eq!(
        std::fs::read(&file_a).unwrap_err().raw_os_error(),
        Some(32),
        "fixture must produce a real Windows sharing violation",
    );
    let mut dirty = HashSet::from([file_a.clone()]);
    if mixed {
        dirty.insert(file_b.clone());
    }
    match update {
        ContentReadFailureUpdate::Reconcile => {
            let counts = reconcile_content_index(
                &index, &root.to_string_lossy(), &["cs".to_string()], false,
            );
            assert_eq!(counts, (0, usize::from(mixed), 0));
        }
        ContentReadFailureUpdate::Watcher => {
            assert!(process_batch(
                &index, &None, &mut dirty, &mut HashSet::new(),
                &test_trigram_build_gate(),
            ));
            assert!(dirty.is_empty());
        }
        ContentReadFailureUpdate::Sync => {
            let stats = reindex_paths_sync(
                &index, &None, &dirty.into_iter().collect::<Vec<_>>(),
                &[], &["cs".to_string()],
            );
            assert_eq!(stats.content_updated, usize::from(mixed));
            assert!(!stats.content_lock_poisoned);
        }
    }
    {
        let idx = index.read().unwrap();
        assert!(idx.index.contains_key("alpha"), "read failure must preserve old postings");
        assert!(!idx.index.contains_key("alpharecovered"));
        assert_eq!(idx.file_token_counts[0], 10);
        assert_eq!(
            idx.total_tokens,
            idx.file_token_counts.iter().map(|&count| u64::from(count)).sum::<u64>(),
        );
        assert_eq!(idx.index.contains_key("betaupdated"), mixed);
        assert_eq!(idx.trigram_dirty, mixed);
    }

    // A later successful batch must not hide an earlier failed path either.
    if mixed {
        std::fs::write(&file_b, "class BetaFinal {}").unwrap();
        set_modified(&file_b, modified);
        assert!(process_batch(
            &index, &None, &mut HashSet::from([file_b.clone()]),
            &mut HashSet::new(), &test_trigram_build_gate(),
        ));
        assert!(index.read().unwrap().index.contains_key("betafinal"));
    }

    let cache = tempfile::tempdir().unwrap();
    if restart {
        crate::save_content_index(&index.read().unwrap(), cache.path()).unwrap();
        let loaded = crate::load_content_index(&root.to_string_lossy(), "cs", cache.path()).unwrap();
        index = Arc::new(RwLock::new(build_watch_index_from(loaded)));
        // Startup reconciliation must also preserve retry eligibility while locked.
        assert_eq!(
            reconcile_content_index(&index, &root.to_string_lossy(), &["cs".to_string()], false),
            (0, usize::from(mixed), 0),
        );
    }
    assert_eq!(index.read().unwrap().created_at, baseline);
    let mtime_before_unlock = std::fs::metadata(&file_a).unwrap().modified().unwrap();
    drop(lock);
    assert_eq!(std::fs::metadata(&file_a).unwrap().modified().unwrap(), mtime_before_unlock);

    let autosave_dirty = Arc::new(AtomicBool::new(false));
    let outcome = periodic_rescan_once(
        &index, &None, &Arc::new(RwLock::new(None)),
        &Arc::new(AtomicBool::new(false)), &root.to_string_lossy(),
        &["cs".to_string()], &["cs".to_string()],
        &Arc::new(WatcherStats::new()), false, &autosave_dirty,
        &test_trigram_build_gate(),
    );
    assert!(outcome.drift_detected, "unlock alone must leave the failed file retryable");
    assert!(outcome.index_changed);
    assert_eq!(outcome.content_modified, 1 + usize::from(mixed));
    assert!(autosave_dirty.load(Ordering::Relaxed));
    let idx = index.read().unwrap();
    assert!(idx.index.contains_key("alpharecovered"));
    assert!(!idx.index.contains_key("alpha"));
    assert!(idx.index.contains_key(if mixed { "betafinal" } else { "beta" }));
    assert!(idx.created_at >= now, "a fully successful scan can advance the watermark");
    assert_eq!(
        idx.total_tokens,
        idx.file_token_counts.iter().map(|&count| u64::from(count)).sum::<u64>(),
    );
    assert_eq!(std::fs::read_to_string(&file_a).unwrap(), "class AlphaRecovered {}");
    if restart {
        crate::save_content_index(&idx, cache.path()).unwrap();
        let loaded = crate::load_content_index(&root.to_string_lossy(), "cs", cache.path()).unwrap();
        assert_eq!(loaded.created_at, idx.created_at);
        assert!(loaded.index.contains_key("alpharecovered"));
        assert!(!loaded.index.contains_key("alpha"));
    }
}

#[cfg(windows)]
#[test]
fn content_read_failure_single_reconciliation_recovers_on_periodic_rescan() {
    assert_content_read_failure_recovers(ContentReadFailureUpdate::Reconcile, false, false);
}

#[cfg(windows)]
#[test]
fn content_read_failure_mixed_reconciliation_recovers_on_periodic_rescan() {
    assert_content_read_failure_recovers(ContentReadFailureUpdate::Reconcile, true, false);
}

#[cfg(windows)]
#[test]
fn content_read_failure_mixed_reconciliation_survives_restart() {
    assert_content_read_failure_recovers(ContentReadFailureUpdate::Reconcile, true, true);
}

#[cfg(windows)]
#[test]
fn content_read_failure_mixed_watcher_recovers_on_periodic_rescan() {
    assert_content_read_failure_recovers(ContentReadFailureUpdate::Watcher, true, false);
}

#[cfg(windows)]
#[test]
fn content_read_failure_mixed_watcher_survives_restart() {
    assert_content_read_failure_recovers(ContentReadFailureUpdate::Watcher, true, true);
}

#[cfg(windows)]
#[test]
fn content_read_failure_mixed_sync_survives_restart() {
    assert_content_read_failure_recovers(ContentReadFailureUpdate::Sync, true, true);
}

#[test]
fn content_read_failure_with_successful_removal_survives_restart() {
    let (_tmp, root, index) = make_batch_test_setup();
    let file_a = root.join("a.cs");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let baseline = now - 60;
    let modified = UNIX_EPOCH + Duration::from_secs(now - 20);
    index.write().unwrap().created_at = baseline;
    let oversized = std::fs::OpenOptions::new().write(true).open(&file_a).unwrap();
    oversized.set_len(crate::MAX_INDEX_FILE_BYTES + 1).unwrap();
    oversized.set_times(std::fs::FileTimes::new().set_modified(modified)).unwrap();
    drop(oversized);
    std::fs::remove_file(root.join("b.cs")).unwrap();

    assert_eq!(
        reconcile_content_index(&index, &root.to_string_lossy(), &["cs".to_string()], false),
        (0, 0, 1),
    );
    let cache = tempfile::tempdir().unwrap();
    crate::save_content_index(&index.read().unwrap(), cache.path()).unwrap();
    let loaded = crate::load_content_index(&root.to_string_lossy(), "cs", cache.path()).unwrap();
    assert_eq!(loaded.created_at, baseline, "removal must not hide the failed modification");
    assert!(loaded.index.contains_key("alpha"));
    assert!(!loaded.index.contains_key("beta"));
    assert_eq!(loaded.live_file_count(), 1);
    let index = Arc::new(RwLock::new(build_watch_index_from(loaded)));

    std::fs::write(&file_a, "class AlphaRecovered {}").unwrap();
    std::fs::OpenOptions::new().write(true).open(&file_a).unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(modified)).unwrap();
    let autosave_dirty = Arc::new(AtomicBool::new(false));
    let outcome = periodic_rescan_once(
        &index, &None, &Arc::new(RwLock::new(None)),
        &Arc::new(AtomicBool::new(false)), &root.to_string_lossy(),
        &["cs".to_string()], &["cs".to_string()],
        &Arc::new(WatcherStats::new()), false, &autosave_dirty,
        &test_trigram_build_gate(),
    );
    assert!(outcome.drift_detected);
    assert!(outcome.index_changed);
    assert_eq!(outcome.content_modified, 1);
    assert!(autosave_dirty.load(Ordering::Relaxed));
    let idx = index.read().unwrap();
    assert!(idx.index.contains_key("alpharecovered"));
    assert!(!idx.index.contains_key("alpha"));
    assert!(idx.created_at >= now);
    assert_eq!(
        idx.total_tokens,
        idx.file_token_counts.iter().map(|&count| u64::from(count)).sum::<u64>(),
    );
}

#[test]
fn content_read_failure_unindexed_file_does_not_block_watermark() {
    for remove_existing in [false, true] {
        let (_tmp, root, mut index) = make_batch_test_setup();
        let file_a = root.join("a.cs");
        let file_b = root.join("b.cs");
        let skipped = root.join("skipped.cs");
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let baseline = now - 60;
        let old_mtime = UNIX_EPOCH + Duration::from_secs(now - 120);
        index.write().unwrap().created_at = baseline;
        std::fs::OpenOptions::new().write(true).open(&file_b).unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(old_mtime)).unwrap();
        let oversized = std::fs::OpenOptions::new()
            .write(true).create_new(true).open(&skipped).unwrap();
        oversized.set_len(crate::MAX_INDEX_FILE_BYTES + 1).unwrap();
        oversized.set_times(std::fs::FileTimes::new().set_modified(old_mtime)).unwrap();
        drop(oversized);
        if remove_existing {
            std::fs::remove_file(&file_a).unwrap();
        } else {
            std::fs::write(&file_a, "class AlphaUpdated {}").unwrap();
            std::fs::OpenOptions::new().write(true).open(&file_a).unwrap()
                .set_times(std::fs::FileTimes::new()
                    .set_modified(UNIX_EPOCH + Duration::from_secs(now - 20))).unwrap();
        }

        let file_index = Arc::new(RwLock::new(None));
        let file_index_dirty = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(WatcherStats::new());
        let autosave_dirty = Arc::new(AtomicBool::new(false));
        let trigram_build_gate = test_trigram_build_gate();
        let rescan = |index: &Arc<RwLock<ContentIndex>>| periodic_rescan_once(
            index, &None, &file_index, &file_index_dirty, &root.to_string_lossy(),
            &["cs".to_string()], &["cs".to_string()], &stats, false,
            &autosave_dirty, &trigram_build_gate,
        );
        let outcome = rescan(&index);
        assert!(outcome.index_changed);
        assert_eq!(outcome.content_added, 1);
        assert_eq!(outcome.content_modified, usize::from(!remove_existing));
        assert_eq!(outcome.content_removed, usize::from(remove_existing));
        assert!(autosave_dirty.load(Ordering::Relaxed));
        let watermark = index.read().unwrap().created_at;
        assert!(watermark >= now, "an unindexed failure must not pin the watermark");

        let cache = tempfile::tempdir().unwrap();
        crate::save_content_index(&index.read().unwrap(), cache.path()).unwrap();
        let loaded = crate::load_content_index(&root.to_string_lossy(), "cs", cache.path()).unwrap();
        assert_eq!(loaded.created_at, watermark);
        index = Arc::new(RwLock::new(build_watch_index_from(loaded)));
        assert_eq!(
            reconcile_content_index(&index, &root.to_string_lossy(), &["cs".to_string()], false),
            (0, 0, 0),
        );
        for _ in 0..2 {
            autosave_dirty.store(false, Ordering::Relaxed);
            let outcome = rescan(&index);
            assert!(outcome.drift_detected, "unindexed failures must remain eligible");
            assert_eq!(outcome.content_added, 1);
            assert_eq!(outcome.content_modified, 0);
            assert_eq!(outcome.content_removed, 0);
            assert!(!outcome.index_changed, "successful changes must not be reapplied");
            assert!(!autosave_dirty.load(Ordering::Relaxed));
            assert_eq!(index.read().unwrap().created_at, watermark);
        }

        std::fs::write(&skipped, "class PreviouslySkipped {}").unwrap();
        std::fs::OpenOptions::new().write(true).open(&skipped).unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(old_mtime)).unwrap();
        let outcome = rescan(&index);
        assert_eq!(outcome.content_added, 1);
        assert_eq!(outcome.content_modified, 0);
        assert!(outcome.index_changed, "new files retry regardless of their mtime");
        assert!(autosave_dirty.load(Ordering::Relaxed));
        let idx = index.read().unwrap();
        assert!(idx.index.contains_key("previouslyskipped"));
        assert_eq!(idx.index.contains_key("alphaupdated"), !remove_existing);
        assert!(!idx.index.contains_key("alpha"));
        assert_eq!(
            idx.total_tokens,
            idx.file_token_counts.iter().map(|&count| u64::from(count)).sum::<u64>(),
        );
    }
}

#[test]
fn test_nonblocking_update_content_index_new_file_tokens_consistent() {
    let (tmp, _root, index) = make_batch_test_setup();

    // Add a new file
    let file_c = tmp.path().join("c.cs");
    std::fs::write(&file_c, "class Gamma { string name; }").unwrap();

    let mut dirty = HashSet::new();
    dirty.insert(file_c);
    let mut removed = HashSet::new();

    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());

    let idx = index.read().unwrap();
    let sum: u64 = idx.file_token_counts.iter().map(|&c| c as u64).sum();
    assert_eq!(idx.total_tokens, sum,
        "total_tokens ({}) should equal sum of file_token_counts ({}) after adding new file",
        idx.total_tokens, sum);
    assert_eq!(idx.files.len(), 3, "should have 3 files after adding new file");
}

#[test]
fn test_nonblocking_update_content_index_remove_tokens_consistent() {
    let (tmp, _root, index) = make_batch_test_setup();

    // Remove file a
    let file_a = tmp.path().join("a.cs");
    let clean_a = crate::clean_path(&file_a.to_string_lossy());

    let mut dirty = HashSet::new();
    let mut removed = HashSet::new();
    removed.insert(PathBuf::from(&clean_a));

    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());

    let idx = index.read().unwrap();
    let sum: u64 = idx.file_token_counts.iter().map(|&c| c as u64).sum();
    assert_eq!(idx.total_tokens, sum,
        "total_tokens ({}) should equal sum of file_token_counts ({}) after removal",
        idx.total_tokens, sum);
}

// ─────────────────────────────────────────────────────────────────────
// Tests for `reindex_paths_sync` — synchronous reindexing used by xray_edit
// to eliminate the 500ms watcher debounce race window.
// ─────────────────────────────────────────────────────────────────────

/// Helper: create a minimal ContentIndex with `path_to_id` populated for the
/// given files, so `update_content_index` can find purge targets.
fn make_indexed_content(files: &[(&Path, &str)], extensions: Vec<String>) -> ContentIndex {
    let mut path_to_id = HashMap::new();
    let mut file_strs = Vec::new();
    let mut file_token_counts = Vec::new();
    for (i, (path, _content)) in files.iter().enumerate() {
        let clean = crate::clean_path(&path.to_string_lossy());
        path_to_id.insert(crate::path_identity_key(path), i as u32);
        file_strs.push(clean);
        file_token_counts.push(0);
    }
    ContentIndex {
        root: ".".to_string(),
        files: file_strs,
        index: HashMap::new(),
        total_tokens: 0,
        extensions,
        file_token_counts,
        path_to_id: Some(path_to_id),
        ..Default::default()
    }
}

#[test]
fn test_sync_reindex_existing_file_updates_content() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("a.cs");
    std::fs::write(&file, "class OldThingX { OldFieldQ stuff; }").unwrap();

    let index = Arc::new(RwLock::new(make_indexed_content(
        &[(&file, "")],
        vec!["cs".to_string()],
    )));

    // Seed the inverted index with stale tokens (simulating a prior parse).
    {
        let mut idx = index.write().unwrap();
        idx.index.insert("oldthingx".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
        idx.index.insert("oldfieldq".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
        idx.file_token_counts[0] = 2;
        idx.total_tokens = 2;
    }

    // Modify the file on disk and call sync reindex.
    std::fs::write(&file, "class NewThingZ { NewFieldP stuff; }").unwrap();
    let stats = reindex_paths_sync(
        &index,
        &None,
        std::slice::from_ref(&file),
        &[],
        &["cs".to_string()],
    );

    assert_eq!(stats.content_updated, 1, "one file should be content-indexed");
    assert_eq!(stats.def_updated, 0, "no def index → def_updated=0");
    assert_eq!(stats.skipped_filtered, 0, "matching extension → not filtered");
    assert!(!stats.content_lock_poisoned, "lock should not be poisoned");

    let idx = index.read().unwrap();
    assert!(!idx.index.contains_key("oldthingx"), "stale token oldthingx should be purged");
    assert!(!idx.index.contains_key("oldfieldq"), "stale token oldfieldq should be purged");
    assert!(idx.index.contains_key("newthingz"), "new token newthingz should be present");
    assert!(idx.index.contains_key("newfieldp"), "new token newfieldp should be present");
}

#[test]
fn test_sync_reindex_initializes_path_lookup_for_plain_index() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("plain.rs");
    std::fs::write(&file, "fn old_plain_token() {}").unwrap();
    let clean = crate::clean_path(&file.to_string_lossy());

    let mut inverted = HashMap::new();
    inverted.insert("old_plain_token".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
    let index = Arc::new(RwLock::new(ContentIndex {
        root: crate::clean_path(&tmp.path().to_string_lossy()),
        files: vec![clean],
        index: inverted,
        total_tokens: 1,
        extensions: vec!["rs".to_string()],
        file_token_counts: vec![1],
        path_to_id: None,
        file_tokens: Vec::new(),
        ..Default::default()
    }));

    std::fs::write(&file, "fn new_plain_token() {}").unwrap();
    let stats = reindex_paths_sync(
        &index,
        &None,
        std::slice::from_ref(&file),
        &[],
        &["rs".to_string()],
    );

    assert_eq!(stats.content_updated, 1);
    let idx = index.read().unwrap();
    assert!(idx.path_to_id.is_some(), "sync reindex should initialize path lookup");
    assert!(!idx.file_tokens_authoritative, "plain sync reindex should not enable watch reverse-map mode");
    assert!(idx.file_tokens.is_empty(), "plain sync reindex should not build the reverse map");
    assert!(!idx.index.contains_key("old_plain_token"));
    assert!(idx.index.contains_key("new_plain_token"));
    assert_eq!(
        idx.total_tokens,
        idx.file_token_counts.iter().map(|&count| count as u64).sum::<u64>()
    );
    drop(idx);

    std::fs::write(&file, "fn newer_plain_token() {}").unwrap();
    let stats = reindex_paths_sync(
        &index,
        &None,
        std::slice::from_ref(&file),
        &[],
        &["rs".to_string()],
    );

    assert_eq!(stats.content_updated, 1);
    let idx = index.read().unwrap();
    assert!(!idx.file_tokens_authoritative, "repeated plain sync reindex should stay out of watch reverse-map mode");
    assert!(idx.file_tokens.is_empty(), "repeated plain sync reindex should keep using fallback purge");
    assert!(!idx.index.contains_key("new_plain_token"));
    assert!(idx.index.contains_key("newer_plain_token"));
    assert_eq!(
        idx.total_tokens,
        idx.file_token_counts.iter().map(|&count| count as u64).sum::<u64>()
    );
}

#[test]
fn test_sync_reindex_new_file_adds_to_content_index() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("brand_new.cs");
    std::fs::write(&file, "class FreshlyCreatedZ {}").unwrap();

    // Index starts empty (no path_to_id entry for this file).
    let index = Arc::new(RwLock::new(ContentIndex {
        root: ".".to_string(),
        files: Vec::new(),
        index: HashMap::new(),
        total_tokens: 0,
        extensions: vec!["cs".to_string()],
        file_token_counts: Vec::new(),
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    }));

    let stats = reindex_paths_sync(
        &index,
        &None,
        std::slice::from_ref(&file),
        &[],
        &["cs".to_string()],
    );

    assert_eq!(stats.content_updated, 1);
    assert_eq!(stats.skipped_filtered, 0);
    let idx = index.read().unwrap();
    assert!(idx.index.contains_key("freshlycreatedz"),
        "new file's tokens should be added to the index");
}

#[test]
fn test_sync_reindex_skips_outside_extensions() {
    let tmp = tempfile::tempdir().unwrap();
    let txt_file = tmp.path().join("notes.txt");
    std::fs::write(&txt_file, "irrelevant text").unwrap();

    let index = Arc::new(RwLock::new(ContentIndex {
        extensions: vec!["cs".to_string()],
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    }));

    let stats = reindex_paths_sync(
        &index,
        &None,
        &[txt_file],
        &[],
        &["cs".to_string()],
    );

    assert_eq!(stats.content_updated, 0, "wrong-ext file must NOT be content-indexed");
    assert_eq!(stats.skipped_filtered, 1, "txt file with cs-only filter → 1 skipped");
    let idx = index.read().unwrap();
    assert!(idx.index.is_empty(), "index must remain empty");
}

#[test]
fn test_sync_reindex_skips_git_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let git_dir = tmp.path().join(".git");
    std::fs::create_dir_all(&git_dir).unwrap();
    let inside_git = git_dir.join("config.cs"); // matching ext but inside .git
    std::fs::write(&inside_git, "class GitInternalX {}").unwrap();

    let index = Arc::new(RwLock::new(ContentIndex {
        extensions: vec!["cs".to_string()],
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    }));

    let stats = reindex_paths_sync(
        &index,
        &None,
        &[inside_git],
        &[],
        &["cs".to_string()],
    );

    assert_eq!(stats.content_updated, 0, ".git/* must NOT be content-indexed");
    assert_eq!(stats.skipped_filtered, 1, "file inside .git/ → 1 skipped");
}

#[test]
fn test_concurrent_new_file_updates_do_not_duplicate_postings() {
    let tmp = tempfile::tempdir().unwrap();
    let file = crate::canonicalize_test_root(tmp.path()).join("concurrent.cs");
    std::fs::write(&file, "ConcurrentMarkerUnique\n").unwrap();
    let index = Arc::new(RwLock::new(build_watch_index_from(ContentIndex {
        extensions: vec!["cs".to_string()],
        ..Default::default()
    })));
    let hook = Arc::new(ContentUpdateBeforeWriteHook::new(&file, 2));
    set_content_update_before_write_hook(Some(hook));

    let first_index = Arc::clone(&index);
    let first_file = file.clone();
    let first = std::thread::spawn(move || {
        update_content_index(&first_index, &[], std::slice::from_ref(&first_file))
    });
    let second_index = Arc::clone(&index);
    let second_file = file.clone();
    let second = std::thread::spawn(move || {
        update_content_index(&second_index, &[], std::slice::from_ref(&second_file))
    });

    assert!(first.join().unwrap().ok);
    assert!(second.join().unwrap().ok);
    set_content_update_before_write_hook(None);

    let idx = index.read().unwrap();
    let postings = idx.index.get("concurrentmarkerunique").unwrap();
    assert_eq!(postings.len(), 1, "concurrent new-file updates must leave one posting");
    let counted_tokens: u64 = idx.file_token_counts.iter().map(|&count| count as u64).sum();
    assert_eq!(idx.total_tokens, counted_tokens, "concurrent updates must preserve token counts");
}

#[test]
fn test_duplicate_dirty_paths_are_indexed_once() {
    let tmp = tempfile::tempdir().unwrap();
    let file = crate::canonicalize_test_root(tmp.path()).join("duplicate.cs");
    std::fs::write(&file, "DuplicateMarkerUnique\n").unwrap();
    let index = Arc::new(RwLock::new(ContentIndex {
        extensions: vec!["cs".to_string()],
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    }));

    let result = update_content_index(&index, &[], &[file.clone(), file]);

    assert!(result.ok);
    assert_eq!(result.applied_dirty, 1);
    let idx = index.read().unwrap();
    assert_eq!(idx.index.get("duplicatemarkerunique").unwrap().len(), 1);
    let counted_tokens: u64 = idx.file_token_counts.iter().map(|&count| count as u64).sum();
    assert_eq!(idx.total_tokens, counted_tokens);
}

#[test]
fn test_sync_reindex_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("idem.cs");
    std::fs::write(&file, "class IdemContentY {}").unwrap();

    let index = Arc::new(RwLock::new(ContentIndex {
        extensions: vec!["cs".to_string()],
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    }));

    // First call: populate.
    let stats1 = reindex_paths_sync(&index, &None, std::slice::from_ref(&file), &[], &["cs".to_string()]);
    assert_eq!(stats1.content_updated, 1);
    let (keys1, tokens1, counts1) = {
        let idx = index.read().unwrap();
        let mut keys: Vec<String> = idx.index.keys().cloned().collect();
        keys.sort();
        (keys, idx.total_tokens, idx.file_token_counts.clone())
    };

    // Second call: same file unchanged. Watcher race scenario — sync ran first,
    // then the FS watcher fires for the same change. Index state must be identical.
    let stats2 = reindex_paths_sync(&index, &None, std::slice::from_ref(&file), &[], &["cs".to_string()]);
    assert_eq!(stats2.content_updated, 1);
    let (keys2, tokens2, counts2) = {
        let idx = index.read().unwrap();
        let mut keys: Vec<String> = idx.index.keys().cloned().collect();
        keys.sort();
        (keys, idx.total_tokens, idx.file_token_counts.clone())
    };

    assert_eq!(keys1, keys2, "inverted-index keys must be identical after re-run");
    assert_eq!(tokens1, tokens2, "total_tokens must be identical");
    assert_eq!(counts1, counts2, "file_token_counts must be identical");
}

#[test]
fn test_sync_reindex_no_def_index_works() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("nodef.cs");
    std::fs::write(&file, "class NoDefIndexW {}").unwrap();

    let index = Arc::new(RwLock::new(ContentIndex {
        extensions: vec!["cs".to_string()],
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    }));

    // def_index = None — must NOT panic, def_updated must be 0.
    let stats = reindex_paths_sync(
        &index,
        &None,
        &[file],
        &[],
        &["cs".to_string()],
    );

    assert_eq!(stats.content_updated, 1);
    assert_eq!(stats.def_updated, 0, "no def_index → def_updated must be 0");
    assert!(!stats.def_lock_poisoned);
}

#[test]
fn test_sync_reindex_with_def_index_updates_both() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("dual.rs");
    std::fs::write(&file, "pub fn def_index_fn_q() {}").unwrap();

    let content = Arc::new(RwLock::new(ContentIndex {
        extensions: vec!["rs".to_string()],
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    }));
    let def = Some(Arc::new(RwLock::new(crate::definitions::DefinitionIndex::default())));

    let stats = reindex_paths_sync(
        &content,
        &def,
        &[file],
        &[],
        &["rs".to_string()],
    );

    assert_eq!(stats.content_updated, 1, "content index updated");
    assert_eq!(stats.def_updated, 1, "def index updated when present");
    assert!(!stats.content_lock_poisoned);
    assert!(!stats.def_lock_poisoned);
}

#[test]
fn test_sync_reindex_empty_input_is_noop() {
    let index = Arc::new(RwLock::new(ContentIndex {
        extensions: vec!["cs".to_string()],
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    }));
    let stats = reindex_paths_sync(&index, &None, &[], &[], &["cs".to_string()]);
    assert_eq!(stats.content_updated, 0);
    assert_eq!(stats.def_updated, 0);
    assert_eq!(stats.skipped_filtered, 0);
    assert!(!stats.content_lock_poisoned);
}

#[test]
fn test_sync_reindex_removed_file_purges_tokens() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("doomed.cs");
    std::fs::write(&file, "class DoomedClassP {}").unwrap();

    // Pre-populate index with this file.
    let index = Arc::new(RwLock::new(make_indexed_content(
        &[(&file, "")],
        vec!["cs".to_string()],
    )));
    {
        let mut idx = index.write().unwrap();
        idx.index.insert("doomedclassp".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
        idx.file_token_counts[0] = 1;
        idx.total_tokens = 1;
    }

    // Delete on disk and sync-reindex with the path in `removed`.
    std::fs::remove_file(&file).unwrap();
    let stats = reindex_paths_sync(
        &index,
        &None,
        &[],
        &[file],
        &["cs".to_string()],
    );

    assert_eq!(stats.content_updated, 0, "no dirty files");
    assert_eq!(stats.skipped_filtered, 0);

    let idx = index.read().unwrap();
    assert!(!idx.index.contains_key("doomedclassp"),
        "removed file's tokens must be purged from the inverted index");
}

#[test]
fn test_reindex_stats_subtimings_are_non_negative() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = crate::canonicalize_test_root(tmp.path());
    let file = dir.join("timing.cs");
    std::fs::write(&file, "class Timing { int x; }").unwrap();

    let index = Arc::new(RwLock::new(ContentIndex::default()));
    let stats = reindex_paths_sync(
        &index,
        &None,
        std::slice::from_ref(&file),
        &[],
        &["cs".to_string()],
    );

    assert_eq!(stats.content_updated, 1);
    assert!(stats.elapsed_ms >= 0.0, "elapsed_ms must be non-negative");
    assert!(stats.tokenize_ms >= 0.0, "tokenize_ms must be non-negative: {}", stats.tokenize_ms);
    assert!(stats.content_lock_wait_ms >= 0.0, "content_lock_wait_ms must be non-negative");
    assert!(stats.content_update_ms >= 0.0, "content_update_ms must be non-negative");
    assert!(stats.def_lock_wait_ms >= 0.0, "def_lock_wait_ms must be non-negative");
    assert!(stats.def_update_ms >= 0.0, "def_update_ms must be non-negative");
    // Sub-timings should roughly sum to elapsed (with rounding tolerance)
    let sum = stats.tokenize_ms + stats.content_lock_wait_ms + stats.content_update_ms
        + stats.def_lock_wait_ms + stats.def_update_ms;
    assert!(
        (sum - stats.elapsed_ms).abs() < 1.0,
        "sub-timing sum ({:.2}) should approximately equal elapsed_ms ({:.2})",
        sum, stats.elapsed_ms
    );
}

// ── Regression: initial build completion barrier ──────────────────────
//
// Tiny sub-millisecond poll / cap values so these tests run in well
// under 100 ms each. We verify the three branches of the wait-loop:
//   1. Fast path: both ready flags already true → Ready immediately.
//   2. Ready arrives asynchronously from a helper thread.
//   3. Generation change aborts the wait.
//   4. Warning intervals never admit reconciliation against pending builds.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn wait_for_ready_returns_immediately_when_both_flags_already_true() {
    let content_ready = AtomicBool::new(true);
    let def_ready = AtomicBool::new(true);
    let generation = AtomicU64::new(0);

    let t0 = Instant::now();
    let outcome = super::wait_for_initial_builds(
        &content_ready,
        &def_ready,
        [&AtomicBool::new(false), &AtomicBool::new(false)],
        &generation,
        0,
        Duration::from_millis(50),
        Duration::from_secs(1),
    );
    let elapsed = t0.elapsed();

    assert_eq!(outcome, super::WaitOutcome::Ready);
    assert!(
        elapsed < Duration::from_millis(20),
        "fast path should not sleep, got {:?}",
        elapsed
    );
}

#[test]
fn wait_for_ready_observes_async_flag_flip() {
    let content_ready = Arc::new(AtomicBool::new(false));
    let def_ready = Arc::new(AtomicBool::new(false));
    let generation = Arc::new(AtomicU64::new(0));

    // Flip both flags after a short delay — simulates a background index
    // builder finishing its final swap while the watcher polls.
    let cr = Arc::clone(&content_ready);
    let dr = Arc::clone(&def_ready);
    let flipper = thread::spawn(move || {
        thread::sleep(Duration::from_millis(30));
        cr.store(true, Ordering::Release);
        dr.store(true, Ordering::Release);
    });

    let outcome = super::wait_for_initial_builds(
        &content_ready,
        &def_ready,
        [&AtomicBool::new(false), &AtomicBool::new(false)],
        &generation,
        0,
        Duration::from_millis(5),
        Duration::from_secs(1),
    );

    flipper.join().unwrap();
    assert_eq!(outcome, super::WaitOutcome::Ready);
}

#[test]
fn wait_for_ready_aborts_on_generation_change() {
    let content_ready = Arc::new(AtomicBool::new(false));
    let def_ready = Arc::new(AtomicBool::new(false));
    let generation = Arc::new(AtomicU64::new(0));

    // Bump generation from another thread; the watcher must notice and
    // return GenerationChanged instead of timing out.
    let g = Arc::clone(&generation);
    let bumper = thread::spawn(move || {
        thread::sleep(Duration::from_millis(30));
        g.store(1, Ordering::Release);
    });

    let outcome = super::wait_for_initial_builds(
        &content_ready,
        &def_ready,
        [&AtomicBool::new(false), &AtomicBool::new(false)],
        &generation,
        0, // my_generation = 0, flipped to 1 by bumper
        Duration::from_millis(5),
        Duration::from_secs(1),
    );

    bumper.join().unwrap();
    assert_eq!(outcome, super::WaitOutcome::GenerationChanged);
}

#[test]
fn initial_build_wait_prioritizes_generation_change_over_completion() {
    let outcome = super::wait_for_initial_builds(
        &AtomicBool::new(true),
        &AtomicBool::new(true),
        [&AtomicBool::new(false), &AtomicBool::new(false)],
        &AtomicU64::new(1),
        0,
        Duration::from_millis(5),
        Duration::from_millis(40),
    );
    assert_eq!(outcome, super::WaitOutcome::GenerationChanged);
}

#[test]
fn initial_build_wait_does_not_admit_reconciliation_after_warning_interval() {
    let content_terminal = Arc::new(AtomicBool::new(false));
    let def_terminal = Arc::new(AtomicBool::new(true));
    let generation = Arc::new(AtomicU64::new(0));
    let (tx, rx) = std::sync::mpsc::channel();
    let content_for_wait = Arc::clone(&content_terminal);
    let def_for_wait = Arc::clone(&def_terminal);
    let generation_for_wait = Arc::clone(&generation);
    let worker = std::thread::spawn(move || {
        let outcome = super::wait_for_initial_builds(
            &content_for_wait,
            &def_for_wait,
            [&AtomicBool::new(false), &AtomicBool::new(false)],
            &generation_for_wait,
            0,
            Duration::from_millis(5),
            Duration::from_millis(20),
        );
        tx.send(outcome).unwrap();
    });

    let premature = rx.recv_timeout(Duration::from_millis(100));
    content_terminal.store(true, Ordering::Release);
    worker.join().unwrap();
    assert!(
        matches!(premature, Err(std::sync::mpsc::RecvTimeoutError::Timeout)),
        "a slow initial build must not admit reconciliation: {premature:?}",
    );
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(1)).unwrap(),
        super::WaitOutcome::Ready,
    );
}

#[test]
fn initial_build_wait_blocks_companion_builds_after_startup() {
    for pending in 0..2 {
        let building = [
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        ];
        building[pending].store(true, Ordering::Release);
        let worker_building = building.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let outcome = super::wait_for_initial_builds(
                &AtomicBool::new(true),
                &AtomicBool::new(true),
                [worker_building[0].as_ref(), worker_building[1].as_ref()],
                &AtomicU64::new(0),
                0,
                Duration::from_millis(5),
                Duration::from_millis(20),
            );
            tx.send(outcome).unwrap();
        });
        let premature = rx.recv_timeout(Duration::from_millis(100));
        building[pending].store(false, Ordering::Release);
        worker.join().unwrap();
        assert!(
            matches!(premature, Err(std::sync::mpsc::RecvTimeoutError::Timeout)),
            "companion build {pending} must block reconciliation: {premature:?}",
        );
        assert_eq!(rx.recv().unwrap(), super::WaitOutcome::Ready);
    }
}

#[test]
fn initial_build_wait_completes_after_failed_build() {
    let ctx = crate::mcp::handlers::HandlerContext {
        content_ready: Arc::new(AtomicBool::new(false)),
        def_ready: Arc::new(AtomicBool::new(false)),
        ..Default::default()
    };
    assert_eq!(
        super::wait_for_initial_builds(
            &ctx.content_build_terminal,
            &ctx.def_build_terminal,
            [ctx.content_building.as_ref(), ctx.def_building.as_ref()],
            &ctx.watcher_generation,
            0,
            Duration::from_millis(5),
            Duration::from_secs(1),
        ),
        super::WaitOutcome::Ready,
    );
    assert!(!ctx.content_ready.load(Ordering::Acquire));
    assert!(!ctx.def_ready.load(Ordering::Acquire));
}

#[test]
fn initial_build_watcher_buffers_changes_until_completion() {
    let (_tmp, root, index) = make_batch_test_setup();
    let generation = Arc::new(AtomicU64::new(0));
    let content_terminal = Arc::new(AtomicBool::new(false));
    let original_files = index.read().unwrap().live_file_count();
    let index_base = tempfile::tempdir().unwrap();
    let gate = test_trigram_build_gate();
    super::start_watcher(
        Arc::clone(&index),
        None,
        root.clone(),
        vec!["cs".to_string()],
        vec![],
        20,
        index_base.path().to_path_buf(),
        Arc::clone(&content_terminal),
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(false)),
        Arc::clone(&generation),
        0,
        Arc::new(AtomicU64::new(1)),
        Arc::new(super::WatcherStats::new()),
        false,
        Arc::new(AtomicBool::new(false)),
        Arc::clone(&gate),
        [Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false))],
    ).unwrap();
    let new_file = root.join("buffered.cs");
    std::fs::write(&new_file, "class BufferedDuringBuild {}").unwrap();
    // The consumer cannot drain the queue until content_terminal is set.
    let deadline = Instant::now() + Duration::from_secs(5);
    while gate.last_content_event.lock().unwrap().is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let observed = gate.last_content_event.lock().unwrap().is_some();
    // Preserve the negative check across several 20 ms consumer debounce intervals.
    thread::sleep(Duration::from_millis(100));
    let pending_files = index.read().unwrap().live_file_count();
    content_terminal.store(true, Ordering::Release);

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut found = false;
    while Instant::now() < deadline {
        found = index.read().unwrap().files.iter().any(|path| {
            crate::path_eq(path, &new_file.to_string_lossy())
        });
        if found { break; }
        thread::sleep(Duration::from_millis(20));
    }
    generation.fetch_add(1, Ordering::Release);
    gate.stop_worker(true);
    assert!(observed, "notify must postpone trigram work even while the consumer is blocked");
    assert_eq!(pending_files, original_files, "pending build must not be mutated");
    assert!(found, "files changed during the initial build must be reconciled");
}

struct InitialBuildQaWorkers {
    generation: Arc<AtomicU64>,
    replay_probe: Option<PathBuf>,
    stopped: bool,
}

impl InitialBuildQaWorkers {
    fn new() -> Self {
        Self {
            generation: Arc::new(AtomicU64::new(0)),
            replay_probe: None,
            stopped: false,
        }
    }

    fn stop(&mut self) {
        if self.stopped { return; }
        self.generation.fetch_add(1, Ordering::AcqRel);
        // Production launchers return no JoinHandle. Their last generation
        // reference disappearing proves both closures (and their scopes) exited.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Arc::strong_count(&self.generation) > 1 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        self.stopped = Arc::strong_count(&self.generation) == 1;
        if let Some(path) = self.replay_probe.take() {
            remove_definition_update_before_write_hook(&path);
        }
        if !thread::panicking() {
            assert!(self.stopped, "QA workers did not release their generation references");
        }
    }
}

impl Drop for InitialBuildQaWorkers {
    fn drop(&mut self) {
        self.stop();
    }
}

fn initial_build_qa_fixture() -> (tempfile::TempDir, PathBuf, Arc<RwLock<ContentIndex>>) {
    let fixture = tempfile::Builder::new()
        .prefix("initial-build-qa-").tempdir_in("target").unwrap();
    let workspace = fixture.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let root = crate::canonicalize_test_root(&workspace);
    for (name, source) in [
        ("untouched.cs", "class UntouchedBaseline {}"),
        ("buffered.cs", "class BeforeBufferedEdit {}"),
        ("removed.cs", "class RemovedDuringBuild {}"),
    ] {
        let path = root.join(name);
        std::fs::write(&path, source).unwrap();
        let old_mtime = SystemTime::now() - Duration::from_secs(30);
        std::fs::File::options().write(true).open(path).unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(old_mtime)).unwrap();
    }
    let content = crate::index::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "cs".into(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    (fixture, root, Arc::new(RwLock::new(build_watch_index_from(content))))
}

#[test]
#[ignore = "real 305-second production startup barrier; run explicitly"]
fn initial_build_production_workers_hold_past_300_seconds() {
    let (fixture, root, index) = initial_build_qa_fixture();
    let mut workers = InitialBuildQaWorkers::new();
    let stats = Arc::new(WatcherStats::new());
    let epoch = Arc::new(AtomicU64::new(0));
    let file_dirty = Arc::new(AtomicBool::new(false));
    let content_terminal = Arc::new(AtomicBool::new(false));
    let def_terminal = Arc::new(AtomicBool::new(false));
    let building = [Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(true))];
    let unexpected_replays = Arc::new(AtomicU64::new(0));
    let replay_count = Arc::clone(&unexpected_replays);
    let untouched = root.join("untouched.cs");
    install_definition_update_before_write_hook(Arc::new(
        DefinitionUpdateBeforeWriteHook::with_action(
            &untouched, vec![1], Arc::new(move |_| {
                replay_count.fetch_add(1, Ordering::Relaxed);
            }),
        ),
    ));
    workers.replay_probe = Some(untouched.clone());
    let untouched_id = index.read().unwrap().path_to_id.as_ref().unwrap()
        [&crate::path_identity_key(&untouched)];
    let gate = test_trigram_build_gate();
    super::start_watcher(
        Arc::clone(&index), None, root.clone(), vec!["cs".into()], vec![], 20,
        fixture.path().join("cache"), Arc::clone(&content_terminal),
        Arc::clone(&def_terminal), Arc::clone(&file_dirty),
        Arc::clone(&workers.generation), 0, Arc::clone(&epoch), Arc::clone(&stats),
        false, Arc::new(AtomicBool::new(false)), Arc::clone(&gate), building.clone(),
    ).unwrap();
    super::start_periodic_rescan(
        Arc::clone(&index), None, Arc::new(RwLock::new(None)),
        Arc::clone(&file_dirty), root.clone(), vec!["cs".into()], vec![], 300,
        Arc::clone(&workers.generation), 0, Arc::clone(&epoch), Arc::clone(&stats),
        false, Arc::new(AtomicBool::new(false)), gate,
        Arc::clone(&content_terminal), Arc::clone(&def_terminal), building.clone(),
    );
    let started = Instant::now();
    let edited = root.join("buffered.cs");
    let old_mtime = std::fs::metadata(&edited).unwrap().modified().unwrap();
    std::fs::write(&edited, "class BufferedAfterLongBuild {}").unwrap();
    // Reconciliation skips this preserved-mtime edit. Only the buffered native
    // notification can replace its stale postings after the barrier opens.
    std::fs::File::options().write(true).open(&edited).unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(old_mtime)).unwrap();
    std::fs::write(root.join("created.cs"), "class CreatedDuringLongBuild {}").unwrap();
    std::fs::remove_file(root.join("removed.cs")).unwrap();

    let assert_blocked = || {
        assert_eq!(stats.events_total.load(Ordering::Relaxed), 0, "notify queue drained early");
        assert_eq!(stats.periodic_rescan_total.load(Ordering::Relaxed), 0, "periodic scan ran early");
        assert_eq!(epoch.load(Ordering::Acquire), 0, "startup reconciliation ran early");
        assert!(!file_dirty.load(Ordering::Relaxed));
        let current = index.read().unwrap();
        assert!(!current.index.contains_key("bufferedafterlongbuild"));
        assert!(!current.index.contains_key("createdduringlongbuild"));
        assert!(current.index.contains_key("removedduringbuild"));
    };
    while started.elapsed() < Duration::from_secs(305) {
        assert_blocked();
        thread::sleep(Duration::from_millis(100));
    }
    assert_blocked();
    let held = started.elapsed();
    content_terminal.store(true, Ordering::Release);
    def_terminal.store(true, Ordering::Release);
    thread::sleep(Duration::from_secs(1));
    assert_blocked();
    building[0].store(false, Ordering::Release);
    thread::sleep(Duration::from_millis(200));
    assert_blocked();
    let released = Instant::now();
    building[1].store(false, Ordering::Release);
    let deadline = released + Duration::from_secs(5);
    loop {
        let found = {
            let current = index.read().unwrap();
            current.index.contains_key("bufferedafterlongbuild")
                && current.index.contains_key("createdduringlongbuild")
                && !current.index.contains_key("beforebufferededit")
                && !current.index.contains_key("removedduringbuild")
        };
        if found && stats.events_total.load(Ordering::Relaxed) > 0 { break; }
        assert!(Instant::now() < deadline, "buffered edits did not become searchable");
        thread::sleep(Duration::from_millis(20));
    }
    let resumed = released.elapsed();
    workers.stop();
    assert_eq!(stats.periodic_rescan_total.load(Ordering::Relaxed), 0,
        "production periodic interval must restart at completion, not fire immediately");
    assert!(file_dirty.load(Ordering::Relaxed));
    assert_eq!(unexpected_replays.load(Ordering::Relaxed), 0, "untouched file was replayed");
    let current = index.read().unwrap();
    assert_eq!(current.live_file_count(), 3);
    assert_eq!(current.path_to_id.as_ref().unwrap()[&crate::path_identity_key(&untouched)], untouched_id);
    assert!(epoch.load(Ordering::Acquire) <= 3, "unexpected repeated reconciliation");
    eprintln!(
        "QA production barrier: held={held:?}, resume={resumed:?}, notify_events={}, scans={}, epochs={}, untouched_replays=0, workers_exited=true",
        stats.events_total.load(Ordering::Relaxed),
        stats.periodic_rescan_total.load(Ordering::Relaxed),
        epoch.load(Ordering::Acquire),
    );
}

#[test]
fn initial_build_production_workers_cancel_while_flags_pending() {
    let (fixture, root, index) = initial_build_qa_fixture();
    let mut workers = InitialBuildQaWorkers::new();
    let stats = Arc::new(WatcherStats::new());
    let epoch = Arc::new(AtomicU64::new(0));
    let terminal = Arc::new(AtomicBool::new(false));
    let building = [Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(true))];
    super::start_watcher(
        Arc::clone(&index), None, root.clone(), vec!["cs".into()], vec![], 20,
        fixture.path().join("cache"), Arc::clone(&terminal), Arc::clone(&terminal),
        Arc::new(AtomicBool::new(false)), Arc::clone(&workers.generation), 0,
        Arc::clone(&epoch), Arc::clone(&stats), false, Arc::new(AtomicBool::new(false)),
        test_trigram_build_gate(), building.clone(),
    ).unwrap();
    super::start_periodic_rescan(
        Arc::clone(&index), None, Arc::new(RwLock::new(None)),
        Arc::new(AtomicBool::new(false)), root.clone(), vec!["cs".into()], vec![],
        super::MIN_RESCAN_INTERVAL_SEC, Arc::clone(&workers.generation), 0,
        Arc::clone(&epoch), Arc::clone(&stats), false, Arc::new(AtomicBool::new(false)),
        test_trigram_build_gate(), Arc::clone(&terminal), Arc::clone(&terminal), building.clone(),
    );
    std::fs::write(root.join("cancelled.cs"), "class CancelledBuildEvent {}").unwrap();
    thread::sleep(Duration::from_millis(100));
    workers.stop();
    terminal.store(true, Ordering::Release);
    for flag in building { flag.store(false, Ordering::Release); }
    assert_eq!(stats.events_total.load(Ordering::Relaxed), 0);
    assert_eq!(stats.periodic_rescan_total.load(Ordering::Relaxed), 0);
    assert_eq!(epoch.load(Ordering::Acquire), 0);
    assert!(!index.read().unwrap().index.contains_key("cancelledbuildevent"));
}

#[test]
fn initial_build_watcher_resumes_failed_or_disabled_initial_states() {
    for failed_content in [true, false] {
        let (fixture, root, index) = initial_build_qa_fixture();
        if failed_content {
            *index.write().unwrap() = build_watch_index_from(ContentIndex {
                root: root.to_string_lossy().to_string(),
                extensions: vec!["cs".into()],
                ..Default::default()
            });
        }
        let mut workers = InitialBuildQaWorkers::new();
        let stats = Arc::new(WatcherStats::new());
        // Terminal does not mean ready: model a failed content build and a
        // disabled definitions build without manufacturing successful readiness.
        super::start_watcher(
            Arc::clone(&index), None, root.clone(), vec!["cs".into()], vec![], 20,
            fixture.path().join("cache"), Arc::new(AtomicBool::new(true)),
            Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)),
            Arc::clone(&workers.generation), 0, Arc::new(AtomicU64::new(0)),
            Arc::clone(&stats), false, Arc::new(AtomicBool::new(false)),
            test_trigram_build_gate(),
            [Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false))],
        ).unwrap();
        std::fs::write(root.join("recovery.cs"), "class RecoveredAfterTerminal {}").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if index.read().unwrap().index.contains_key("recoveredafterterminal")
                && stats.events_total.load(Ordering::Relaxed) > 0
            { break; }
            assert!(Instant::now() < deadline, "terminal state stuck: failed_content={failed_content}");
            thread::sleep(Duration::from_millis(20));
        }
        workers.stop();
    }
}

// ─── scan_dir_state ─────────────────────────────────────────────────
//
// Phase 1 of the periodic-rescan rollout: a single shared filesystem
// walk that classifies every regular file into the two views consumed
// by reconciliation (`ext_matched`) and FileIndex (`all_files`).

#[test]
fn scan_dir_state_classifies_ext_matched_subset_of_all_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("a.cs"), "class A {}").unwrap();
    std::fs::write(dir.join("b.cs"), "class B {}").unwrap();
    std::fs::write(dir.join("readme.md"), "# readme").unwrap();
    std::fs::write(dir.join("data.json"), "{}").unwrap();

    let state = super::scan_dir_state(
        &dir.to_string_lossy(),
        &["cs".to_string()],
        false,
    );

    assert_eq!(state.all_files.len(), 4, "all four regular files must appear in all_files");
    assert_eq!(state.ext_matched.len(), 2, "only .cs files must appear in ext_matched");
    for path in state.ext_matched.keys() {
        assert!(state.all_files.contains_key(path),
            "ext_matched must be a strict subset of all_files (missing: {:?})", path);
    }
}

#[test]
fn scan_dir_state_excludes_hidden_paths_like_content_build() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join(".hidden_dir")).unwrap();
    std::fs::write(dir.join("visible.cs"), "class Visible {}").unwrap();
    std::fs::write(dir.join(".hidden.cs"), "class Hidden {}").unwrap();
    std::fs::write(dir.join(".hidden_dir").join("nested.cs"), "class Nested {}").unwrap();

    let state = super::scan_dir_state(
        &dir.to_string_lossy(),
        &["cs".to_string()],
        false,
    );

    assert_eq!(
        state.ext_matched.len(),
        1,
        "scan_dir_state must match content build hidden-file policy (got {:?})",
        state.ext_matched.keys().collect::<Vec<_>>()
    );
    assert!(state
        .ext_matched
        .keys()
        .all(|p| p.to_string_lossy().ends_with("visible.cs")));
    assert!(
        state.all_files.keys().all(|p| !p.to_string_lossy().contains(".hidden")),
        "hidden files must not appear in all_files either"
    );
}


#[test]
fn scan_dir_state_extension_match_is_case_insensitive() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("upper.CS"), "class U {}").unwrap();
    std::fs::write(dir.join("lower.cs"), "class L {}").unwrap();

    let state = super::scan_dir_state(
        &dir.to_string_lossy(),
        &["cs".to_string()],
        false,
    );

    assert_eq!(state.ext_matched.len(), 2,
        "extension comparison must be case-insensitive (got {:?})",
        state.ext_matched.keys().collect::<Vec<_>>());
}

#[test]
fn scan_dir_state_excludes_dot_git_directory() {
    // The watcher event loop already skips `.git/` (massive event floods on
    // git operations). The shared walker must do the same so reconciliation
    // and the upcoming periodic rescan see the same view as the live event
    // stream — otherwise rescan would re-add `.git/*` files that the watcher
    // never reported as created.
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join(".git").join("objects")).unwrap();
    std::fs::write(dir.join(".git").join("config"), "[core]").unwrap();
    std::fs::write(dir.join(".git").join("objects").join("blob"), "x").unwrap();
    std::fs::write(dir.join("real.cs"), "class R {}").unwrap();

    let state = super::scan_dir_state(
        &dir.to_string_lossy(),
        &["cs".to_string(), "config".to_string()],
        false,
    );

    assert!(state.all_files.iter().all(|(p, _)| !p.to_string_lossy().contains("/.git/")),
        ".git/* must NOT appear in all_files (got {:?})",
        state.all_files.keys().collect::<Vec<_>>());
    assert!(state.ext_matched.iter().all(|(p, _)| !p.to_string_lossy().contains("/.git/")),
        ".git/* must NOT appear in ext_matched even when extension matches");
    assert_eq!(state.ext_matched.len(), 1, "only real.cs survives");
}

#[test]
fn scan_dir_state_recurses_into_subdirectories() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("nested").join("deep")).unwrap();
    std::fs::write(dir.join("top.cs"), "class T {}").unwrap();
    std::fs::write(dir.join("nested").join("mid.cs"), "class M {}").unwrap();
    std::fs::write(dir.join("nested").join("deep").join("low.cs"), "class L {}").unwrap();

    let state = super::scan_dir_state(
        &dir.to_string_lossy(),
        &["cs".to_string()],
        false,
    );

    assert_eq!(state.ext_matched.len(), 3,
        "walker must recurse (got {:?})",
        state.ext_matched.keys().collect::<Vec<_>>());
}

#[test]
fn scan_dir_state_path_keys_are_clean_path_normalised() {
    // path_to_id is keyed on `clean_path`-normalised PathBufs, so DirState
    // must use the same normalisation or set-difference comparisons in
    // `reconcile_content_index` / `periodic_rescan_once` will spuriously
    // report drift for paths that differ only in separator style.
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("file.cs"), "class F {}").unwrap();

    let state = super::scan_dir_state(
        &dir.to_string_lossy(),
        &["cs".to_string()],
        false,
    );

    for path in state.all_files.keys() {
        let s = path.to_string_lossy();
        assert!(!s.contains('\\'),
            "scan_dir_state must return clean_path-normalised forward-slash paths, got {:?}", s);
    }
}

// ─── periodic_rescan_once ────────────────────────────────────────────
//
// Phase 2 of the periodic-rescan rollout: drive content + def + file
// reconciliation off a single shared filesystem snapshot. The four
// tests below cover the acceptance contract from
// `docs/todo_approved_2026-04-21_watcher-periodic-rescan.md`:
//   1. no-op (no drift, counter not bumped)
//   2. file added directly to disk → drift detected, counter bumped,
//      content index updated
//   3. file removed directly from disk → drift detected, counter bumped,
//      content index updated
//   4. file_index drift sets file_index_dirty regardless of content state

#[test]
fn periodic_rescan_no_drift_does_not_bump_counter() {
    let (_tmp, root, index) = make_batch_test_setup();
    // Mark index as fresh so the mtime threshold treats existing files
    // as up-to-date (compute_content_drift uses created_at-2s margin).
    {
        let mut idx = index.write().unwrap();
        idx.created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 5;
    }
    let stats = Arc::new(super::WatcherStats::new());
    let file_index_dirty = Arc::new(AtomicBool::new(false));
    // Pre-populate file_index with the two existing files so file-index
    // drift check is also clean.
    let file_index = Arc::new(RwLock::new(Some(crate::FileIndex {
        root: root.to_string_lossy().to_string(),
        format_version: crate::FILE_INDEX_VERSION,
        created_at: 0,
        max_age_secs: 86400,
        entries: vec![
            crate::FileEntry { path: "a.cs".to_string(), size: 0, modified: 0, is_dir: false },
            crate::FileEntry { path: "b.cs".to_string(), size: 0, modified: 0, is_dir: false },
        ],
        respect_git_exclude: false,
        hidden: false,
        no_ignore: false,
    })));

    let autosave_dirty = Arc::new(AtomicBool::new(false));
    let outcome = super::periodic_rescan_once(
        &index, &None, &file_index, &file_index_dirty,
        &root.to_string_lossy(),
        &["cs".to_string()],
        &["cs".to_string()],
        &stats,
        false,
        &autosave_dirty,
        &test_trigram_build_gate(),
    );

    assert!(!outcome.drift_detected, "no drift expected, got {:?}", outcome);
    assert_eq!(stats.periodic_rescan_total.load(Ordering::Relaxed), 1);
    assert_eq!(stats.periodic_rescan_drift_events.load(Ordering::Relaxed), 0,
        "drift counter must NOT bump when state is clean");
    assert!(!file_index_dirty.load(Ordering::Relaxed),
        "file_index_dirty must stay false on clean rescan");
    assert!(!autosave_dirty.load(Ordering::Relaxed),
        "autosave_dirty must stay false when no content drift detected");
}

#[test]
fn periodic_rescan_detects_added_file_and_reconciles_content() {
    let (_tmp, root, index) = make_batch_test_setup();
    let stats = Arc::new(super::WatcherStats::new());
    let file_index_dirty = Arc::new(AtomicBool::new(false));
    let file_index = Arc::new(RwLock::new(None)); // not built yet

    // Simulate the bug: write a file directly to disk, BYPASSING the
    // notify event stream entirely (no watcher running here).
    let new_file = root.join("c_added.cs");
    std::fs::write(&new_file, "class Gamma { Logger log; }").unwrap();

    let autosave_dirty = Arc::new(AtomicBool::new(false));
    let trigram_build_gate = test_trigram_build_gate();
    let outcome = super::periodic_rescan_once(
        &index, &None, &file_index, &file_index_dirty,
        &root.to_string_lossy(),
        &["cs".to_string()],
        &["cs".to_string()],
        &stats,
        false,
        &autosave_dirty,
        &trigram_build_gate,
    );

    assert!(outcome.drift_detected, "added file must trigger drift");
    assert_eq!(outcome.content_added, 1,
        "exactly one new file should be flagged, got outcome={:?}", outcome);
    assert_eq!(stats.periodic_rescan_drift_events.load(Ordering::Relaxed), 1,
        "drift counter must bump once for the recovered event");
    assert!(autosave_dirty.load(Ordering::Relaxed),
        "autosave_dirty must be set when content drift triggers reconcile");

    // Verify the reconciler actually inserted the file into path_to_id.
    let idx = index.read().unwrap();
    assert!(
        idx.path_to_id.as_ref().unwrap().contains_key(&crate::path_identity_key(&new_file)),
        "reconcile_content_index must have indexed the new file"
    );
    drop(idx);
    let trigram = trigram_build_gate.snapshot(&index);
    assert_eq!(
        trigram.last_dirty_trigger,
        crate::mcp::handlers::utils::TrigramDirtyTrigger::Watcher,
    );
}

#[test]
fn periodic_rescan_uses_definition_extensions_subset() {
    let (_tmp, root, index) = make_batch_test_setup();
    index.write().unwrap().extensions = vec!["cs".to_string(), "json".to_string()];
    std::fs::write(root.join("data.json"), "{\"name\":\"gamma\"}").unwrap();

    let mut def_index = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "cs".to_string(),
        threads: 0,
        respect_git_exclude: false,
    });
    let future_created_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    def_index.created_at = future_created_at;
    let def_index = Arc::new(RwLock::new(def_index));

    let stats = Arc::new(super::WatcherStats::new());
    let file_index_dirty = Arc::new(AtomicBool::new(false));
    let file_index = Arc::new(RwLock::new(None));
    let autosave_dirty = Arc::new(AtomicBool::new(false));

    let outcome = super::periodic_rescan_once(
        &index,
        &Some(Arc::clone(&def_index)),
        &file_index,
        &file_index_dirty,
        &root.to_string_lossy(),
        &["cs".to_string(), "json".to_string()],
        &["cs".to_string()],
        &stats,
        false,
        &autosave_dirty,
        &test_trigram_build_gate(),
    );

    assert_eq!(outcome.content_added, 1, "content reconcile should see data.json");
    assert!(outcome.index_changed);
    let def_guard = def_index.read().unwrap_or_else(|e| e.into_inner());
    assert_eq!(
        def_guard.created_at,
        future_created_at,
        "definition reconcile must not treat content-only extensions as definition changes"
    );
    assert!(
        def_guard
            .path_to_id
            .keys()
            .all(|p| p.extension().and_then(|e| e.to_str()) == Some("cs")),
        "definition index must only track .cs files, got {:?}",
        def_guard.path_to_id.keys().collect::<Vec<_>>()
    );
}


#[cfg(feature = "lang-typescript")]
#[test]
fn sync_definition_reindex_retries_one_overlapping_baseline() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let path = root.join("component.ts");
    std::fs::write(
        &path,
        "@Component({ selector: 'app-old' }) export class Component {}",
    )
    .unwrap();
    let definition_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    let generation = definition_index.definition_generation;
    let definition_index = Arc::new(RwLock::new(definition_index));
    let content_index = Arc::new(RwLock::new(ContentIndex::default()));
    std::fs::write(
        &path,
        "@Component({ selector: 'app-new' }) export class Component {}",
    )
    .unwrap();

    let hook = Arc::new(super::DefinitionUpdateBeforeWriteHook::new(&path, vec![2]));
    super::install_definition_update_before_write_hook(hook);
    let results = std::thread::scope(|scope| {
        let first = {
            let content_index = Arc::clone(&content_index);
            let definition_index = Arc::clone(&definition_index);
            let path = path.clone();
            scope.spawn(move || {
                super::reindex_paths_sync_scoped(
                    &content_index,
                    &Some(definition_index),
                    &[],
                    std::slice::from_ref(&path),
                    &[],
                    &["ts".to_string()],
                )
            })
        };
        let second = {
            let content_index = Arc::clone(&content_index);
            let definition_index = Arc::clone(&definition_index);
            let path = path.clone();
            scope.spawn(move || {
                super::reindex_paths_sync_scoped(
                    &content_index,
                    &Some(definition_index),
                    &[],
                    std::slice::from_ref(&path),
                    &[],
                    &["ts".to_string()],
                )
            })
        };
        [first.join().unwrap(), second.join().unwrap()]
    });
    super::remove_definition_update_before_write_hook(&path);

    assert!(results.iter().all(|stats| !stats.def_update_pending));
    assert!(results.iter().all(|stats| stats.def_updated == 1));
    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.definition_generation, generation + 2);
    assert!(!definition_index.selector_index.contains_key("app-old"));
    assert!(definition_index.selector_index.contains_key("app-new"));
}

#[cfg(feature = "lang-typescript")]
#[test]
fn sync_definition_reindex_reports_pending_after_second_overlap() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let path = root.join("component.ts");
    std::fs::write(
        &path,
        "@Component({ selector: 'app-old' }) export class Component {}",
    )
    .unwrap();
    let definition_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    let generation = definition_index.definition_generation;
    let definition_index = Arc::new(RwLock::new(definition_index));
    let content_index = Arc::new(RwLock::new(ContentIndex::default()));
    std::fs::write(
        &path,
        "@Component({ selector: 'app-new' }) export class Component {}",
    )
    .unwrap();

    let input_key = crate::definitions::definition_input_key(&path);
    let hook_index = Arc::clone(&definition_index);
    let on_release: Arc<dyn Fn(usize) + Send + Sync> = Arc::new(move |round| {
        let mut index = hook_index.write().unwrap();
        let fingerprint = index.input_fingerprints.get_mut(&input_key).unwrap();
        fingerprint.modified_nanos = fingerprint
            .modified_nanos
            .saturating_add(round as u128 + 1);
    });
    let hook = Arc::new(super::DefinitionUpdateBeforeWriteHook::with_action(
        &path,
        vec![1, 1],
        on_release,
    ));
    super::install_definition_update_before_write_hook(hook);
    let stats = super::reindex_paths_sync_scoped(
        &content_index,
        &Some(Arc::clone(&definition_index)),
        &[],
        std::slice::from_ref(&path),
        &[],
        &["ts".to_string()],
    );
    super::remove_definition_update_before_write_hook(&path);

    assert!(stats.def_update_pending);
    assert_eq!(stats.def_updated, 0);
    assert_eq!(stats.definition_generation, Some(generation));
    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.definition_generation, generation);
    assert!(definition_index.selector_index.contains_key("app-old"));
    assert!(!definition_index.selector_index.contains_key("app-new"));
}


#[cfg(feature = "lang-typescript")]
#[test]
fn watcher_cas_retry_preserves_removed_path_role() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let path = root.join("component.ts");
    std::fs::write(
        &path,
        "@Component({ selector: 'app-child' }) export class Component {}",
    )
    .unwrap();
    let definition_index = Arc::new(RwLock::new(
        crate::definitions::build_definition_index(
            &crate::definitions::DefIndexArgs {
                dir: root.to_string_lossy().to_string(),
                ext: "ts".to_string(),
                threads: 1,
                respect_git_exclude: false,
            },
        ),
    ));
    let content_index = Arc::new(RwLock::new(ContentIndex::default()));
    std::fs::remove_file(&path).unwrap();

    let hook = Arc::new(super::DefinitionUpdateBeforeWriteHook::new(&path, vec![2]));
    super::install_definition_update_before_write_hook(hook);
    let results = std::thread::scope(|scope| {
        let first = {
            let content_index = Arc::clone(&content_index);
            let definition_index = Arc::clone(&definition_index);
            let root = root.clone();
            let path = path.clone();
            scope.spawn(move || {
                let mut dirty = HashSet::new();
                let mut removed = HashSet::from([path]);
                let outcome = super::process_watcher_batch(
                    &content_index,
                    &Some(definition_index),
                    &mut dirty,
                    &mut removed,
                    &root.to_string_lossy(),
                    &["ts".to_string()],
                    &["ts".to_string()],
                    false,
                    &test_trigram_build_gate(),
                );
                (outcome, dirty, removed)
            })
        };
        let second = {
            let content_index = Arc::clone(&content_index);
            let definition_index = Arc::clone(&definition_index);
            let root = root.clone();
            let path = path.clone();
            scope.spawn(move || {
                let mut dirty = HashSet::new();
                let mut removed = HashSet::from([path]);
                let outcome = super::process_watcher_batch(
                    &content_index,
                    &Some(definition_index),
                    &mut dirty,
                    &mut removed,
                    &root.to_string_lossy(),
                    &["ts".to_string()],
                    &["ts".to_string()],
                    false,
                    &test_trigram_build_gate(),
                );
                (outcome, dirty, removed)
            })
        };
        [first.join().unwrap(), second.join().unwrap()]
    });
    super::remove_definition_update_before_write_hook(&path);

    let retried = results
        .iter()
        .find(|(_, _, removed)| !removed.is_empty())
        .expect("one raced removal must be requeued");
    assert!(retried.0.healthy);
    assert!(retried.1.is_empty(), "removal must not be requeued as dirty");
    assert_eq!(retried.2, HashSet::from([path.clone()]));
    let definition_index = definition_index.read().unwrap();
    assert!(!definition_index.path_to_id.contains_key(&crate::path_identity_key(&path)));
    assert!(!definition_index.selector_index.contains_key("app-child"));
}


#[cfg(feature = "lang-typescript")]
#[test]
fn unowned_html_watcher_event_skips_definition_write_phase() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let path = root.join("unowned.html");
    std::fs::write(&path, "<app-child></app-child>").unwrap();
    let definition_index = Some(Arc::new(RwLock::new(
        crate::definitions::DefinitionIndex::default(),
    )));
    let content_index = Arc::new(RwLock::new(ContentIndex::default()));
    let write_phase_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let action_count = Arc::clone(&write_phase_count);
    let on_release: Arc<dyn Fn(usize) + Send + Sync> = Arc::new(move |_| {
        action_count.fetch_add(1, Ordering::Relaxed);
    });
    let hook = Arc::new(super::DefinitionUpdateBeforeWriteHook::with_action(
        &path,
        vec![1],
        on_release,
    ));
    super::install_definition_update_before_write_hook(hook);
    let mut dirty = HashSet::from([path.clone()]);
    let mut removed = HashSet::new();

    let outcome = super::process_watcher_batch(
        &content_index,
        &definition_index,
        &mut dirty,
        &mut removed,
        &root.to_string_lossy(),
        &["ts".to_string()],
        &["ts".to_string()],
        false,
        &test_trigram_build_gate(),
    );
    super::remove_definition_update_before_write_hook(&path);

    assert!(outcome.healthy);
    assert!(!outcome.index_changed);
    assert_eq!(write_phase_count.load(Ordering::Relaxed), 0);

    std::fs::remove_file(&path).unwrap();
    let action_count = Arc::clone(&write_phase_count);
    let on_release: Arc<dyn Fn(usize) + Send + Sync> = Arc::new(move |_| {
        action_count.fetch_add(1, Ordering::Relaxed);
    });
    let hook = Arc::new(super::DefinitionUpdateBeforeWriteHook::with_action(
        &path,
        vec![1],
        on_release,
    ));
    super::install_definition_update_before_write_hook(hook);
    let mut dirty = HashSet::new();
    let mut removed = HashSet::from([path.clone()]);
    let outcome = super::process_watcher_batch(
        &content_index,
        &definition_index,
        &mut dirty,
        &mut removed,
        &root.to_string_lossy(),
        &["ts".to_string()],
        &["ts".to_string()],
        false,
        &test_trigram_build_gate(),
    );
    super::remove_definition_update_before_write_hook(&path);

    assert!(outcome.healthy);
    assert!(!outcome.index_changed);
    assert_eq!(write_phase_count.load(Ordering::Relaxed), 0);
}


#[cfg(feature = "lang-typescript")]
#[test]
fn sync_reindex_refreshes_owned_external_angular_template() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let component_path = root.join("components.ts");
    let template_path = root.join("external.html");
    std::fs::write(
        &component_path,
        r#"@Component({ selector: 'app-old' })
export class OldComponent {}
@Component({ selector: 'app-new' })
export class NewComponent {}
@Component({ selector: 'app-parent', templateUrl: './external.html' })
export class ParentComponent {}"#,
    )
    .unwrap();
    std::fs::write(&template_path, "<app-old></app-old>").unwrap();

    let definition_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    let parent = definition_index
        .definitions
        .iter()
        .position(|definition| definition.name == "ParentComponent")
        .unwrap() as u32;
    assert_eq!(definition_index.template_children[&parent], vec!["app-old"]);

    let definition_index = Arc::new(RwLock::new(definition_index));
    let content_index = Arc::new(RwLock::new(ContentIndex::default()));
    std::fs::write(&template_path, "<app-new></app-new>").unwrap();

    let stats = super::reindex_paths_sync_scoped(
        &content_index,
        &Some(Arc::clone(&definition_index)),
        &[],
        std::slice::from_ref(&template_path),
        &[],
        &["ts".to_string()],
    );

    assert_eq!(stats.def_updated, 1);
    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.template_children[&parent], vec!["app-new"]);
    assert!(!definition_index.template_parents.contains_key("app-old"));
    assert_eq!(definition_index.template_parents["app-new"], vec![parent]);
}

#[cfg(feature = "lang-typescript")]
#[test]
fn sync_reindex_keeps_angular_owner_across_template_delete_and_recreate() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let component_path = root.join("components.ts");
    let template_path = root.join("external.html");
    std::fs::write(
        &component_path,
        r#"@Component({ selector: 'app-parent', templateUrl: './external.html' })
export class ParentComponent {}"#,
    )
    .unwrap();
    std::fs::write(&template_path, "<app-old></app-old>").unwrap();

    let definition_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    let parent = definition_index
        .definitions
        .iter()
        .position(|definition| definition.name == "ParentComponent")
        .unwrap() as u32;
    let generation = definition_index.definition_generation;
    let owner_key = crate::definitions::definition_input_key(&template_path);
    let definition_index = Arc::new(RwLock::new(definition_index));
    let content_index = Arc::new(RwLock::new(ContentIndex::default()));

    std::fs::remove_file(&template_path).unwrap();
    let removed = super::reindex_paths_sync_scoped(
        &content_index,
        &Some(Arc::clone(&definition_index)),
        &[],
        &[],
        std::slice::from_ref(&template_path),
        &["ts".to_string()],
    );
    assert_eq!(removed.def_updated, 1);
    {
        let definition_index = definition_index.read().unwrap();
        assert_eq!(definition_index.definition_generation, generation + 1);
        assert_eq!(definition_index.template_owners[&owner_key], vec![parent]);
        assert!(!definition_index.template_children.contains_key(&parent));
        assert!(!definition_index.template_parents.contains_key("app-old"));
        assert!(!definition_index.input_fingerprints.contains_key(&owner_key));
        assert!(matches!(
            definition_index.angular_components[&parent].template,
            crate::definitions::AngularTemplateSource::UnavailableExternal { .. }
        ));
    }

    std::fs::write(&template_path, "<app-new></app-new>").unwrap();
    let recreated = super::reindex_paths_sync_scoped(
        &content_index,
        &Some(Arc::clone(&definition_index)),
        &[],
        std::slice::from_ref(&template_path),
        &[],
        &["ts".to_string()],
    );
    assert_eq!(recreated.def_updated, 1);
    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.definition_generation, generation + 2);
    assert_eq!(definition_index.template_owners[&owner_key], vec![parent]);
    assert_eq!(definition_index.template_children[&parent], vec!["app-new"]);
    assert_eq!(definition_index.template_parents["app-new"], vec![parent]);
    assert!(definition_index.input_fingerprints.contains_key(&owner_key));
    assert!(matches!(
        definition_index.angular_components[&parent].template,
        crate::definitions::AngularTemplateSource::External { .. }
    ));
}

#[cfg(feature = "lang-typescript")]
#[test]
fn sync_reindex_html_rename_waits_for_ts_metadata_before_rebinding() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let component_path = root.join("component-a.ts");
    let old_template_path = root.join("template-a.html");
    let new_template_path = root.join("template-b.html");
    std::fs::write(
        &component_path,
        r#"@Component({ selector: 'app-a', templateUrl: './template-a.html' })
export class ComponentA {}"#,
    )
    .unwrap();
    std::fs::write(&old_template_path, "<app-child-a></app-child-a>").unwrap();

    let definition_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    let component = definition_index
        .definitions
        .iter()
        .position(|definition| definition.name == "ComponentA")
        .unwrap() as u32;
    let generation = definition_index.definition_generation;
    let old_owner_key = crate::definitions::definition_input_key(&old_template_path);
    let new_owner_key = crate::definitions::definition_input_key(&new_template_path);
    let definition_index = Arc::new(RwLock::new(definition_index));
    let content_index = Arc::new(RwLock::new(ContentIndex::default()));

    std::fs::rename(&old_template_path, &new_template_path).unwrap();
    let updated = super::reindex_paths_sync_scoped(
        &content_index,
        &Some(Arc::clone(&definition_index)),
        &[],
        std::slice::from_ref(&new_template_path),
        std::slice::from_ref(&old_template_path),
        &["ts".to_string()],
    );
    assert_eq!(updated.def_updated, 1);

    {
        let definition_index = definition_index.read().unwrap();
        assert_eq!(definition_index.definition_generation, generation + 1);
        assert_eq!(definition_index.definitions[component as usize].name, "ComponentA");
        assert_eq!(definition_index.template_owners[&old_owner_key], vec![component]);
        assert!(!definition_index.template_owners.contains_key(&new_owner_key));
        assert!(!definition_index.template_children.contains_key(&component));
        assert!(!definition_index.template_parents.contains_key("app-child-a"));
        assert!(!definition_index.input_fingerprints.contains_key(&old_owner_key));
        assert!(!definition_index.input_fingerprints.contains_key(&new_owner_key));
        assert!(matches!(
            definition_index.angular_components[&component].template,
            crate::definitions::AngularTemplateSource::UnavailableExternal { .. }
        ));
    }

    std::fs::write(
        &component_path,
        r#"@Component({ selector: 'app-a', templateUrl: './template-b.html' })
export class ComponentA {}"#,
    )
    .unwrap();
    let rebound = super::reindex_paths_sync_scoped(
        &content_index,
        &Some(Arc::clone(&definition_index)),
        &[],
        std::slice::from_ref(&component_path),
        &[],
        &["ts".to_string()],
    );
    assert_eq!(rebound.def_updated, 1);

    let definition_index = definition_index.read().unwrap();
    let rebound_component = definition_index
        .definitions
        .iter()
        .enumerate()
        .find(|(index, definition)| {
            definition.name == "ComponentA"
                && definition_index
                    .file_index
                    .get(&definition.file_id)
                    .is_some_and(|definitions| definitions.contains(&(*index as u32)))
        })
        .map(|(index, _)| index as u32)
        .unwrap();
    assert_eq!(definition_index.definition_generation, generation + 2);
    assert!(!definition_index.template_owners.contains_key(&old_owner_key));
    assert_eq!(
        definition_index.template_owners[&new_owner_key],
        vec![rebound_component]
    );
    assert_eq!(
        definition_index.template_children[&rebound_component],
        vec!["app-child-a"]
    );
    assert_eq!(
        definition_index.template_parents["app-child-a"],
        vec![rebound_component]
    );
    assert!(!definition_index.input_fingerprints.contains_key(&old_owner_key));
    assert!(definition_index.input_fingerprints.contains_key(&new_owner_key));
    assert!(matches!(
        definition_index.angular_components[&rebound_component].template,
        crate::definitions::AngularTemplateSource::External { .. }
    ));
}

#[cfg(feature = "lang-typescript")]
#[test]
fn sync_reindex_applies_template_and_metadata_rename_in_one_generation() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let component_path = root.join("components.ts");
    let old_template_path = root.join("old.html");
    let new_template_path = root.join("new.html");
    std::fs::write(
        &component_path,
        r#"@Component({ selector: 'app-parent', templateUrl: './old.html' })
export class ParentComponent {}"#,
    )
    .unwrap();
    std::fs::write(&old_template_path, "<app-old></app-old>").unwrap();

    let definition_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    let generation = definition_index.definition_generation;
    let definition_index = Arc::new(RwLock::new(definition_index));
    let content_index = Arc::new(RwLock::new(ContentIndex::default()));

    std::fs::rename(&old_template_path, &new_template_path).unwrap();
    std::fs::write(&new_template_path, "<app-new></app-new>").unwrap();
    std::fs::write(
        &component_path,
        r#"@Component({ selector: 'app-parent', templateUrl: './new.html' })
export class ParentComponent {}"#,
    )
    .unwrap();
    let updated = super::reindex_paths_sync_scoped(
        &content_index,
        &Some(Arc::clone(&definition_index)),
        &[],
        &[component_path.clone(), new_template_path.clone()],
        std::slice::from_ref(&old_template_path),
        &["ts".to_string()],
    );
    assert!(updated.def_updated > 0);

    let definition_index = definition_index.read().unwrap();
    let parent = definition_index
        .definitions
        .iter()
        .enumerate()
        .find(|(index, definition)| {
            definition.name == "ParentComponent"
                && definition_index
                    .file_index
                    .get(&definition.file_id)
                    .is_some_and(|definitions| definitions.contains(&(*index as u32)))
        })
        .map(|(index, _)| index as u32)
        .unwrap();
    let old_owner_key = crate::definitions::definition_input_key(&old_template_path);
    let new_owner_key = crate::definitions::definition_input_key(&new_template_path);
    assert_eq!(definition_index.definition_generation, generation + 1);
    assert!(!definition_index.template_owners.contains_key(&old_owner_key));
    assert_eq!(definition_index.template_owners[&new_owner_key], vec![parent]);
    assert_eq!(definition_index.template_children[&parent], vec!["app-new"]);
    assert_eq!(definition_index.template_parents["app-new"], vec![parent]);
    assert!(!definition_index.input_fingerprints.contains_key(&old_owner_key));
    assert!(definition_index.input_fingerprints.contains_key(&new_owner_key));
}
#[cfg(feature = "lang-typescript")]
#[test]
fn sync_reindex_selector_rename_and_delete_preserve_unresolved_parent_tag() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let child_path = root.join("child.ts");
    std::fs::write(
        &child_path,
        "@Component({ selector: 'app-child' }) export class ChildComponent {}",
    )
    .unwrap();
    std::fs::write(
        root.join("parent.ts"),
        "@Component({ selector: 'app-parent', template: '<app-child></app-child>' }) export class ParentComponent {}",
    )
    .unwrap();

    let definition_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    let generation = definition_index.definition_generation;
    let definition_index = Arc::new(RwLock::new(definition_index));
    let content_index = Arc::new(RwLock::new(ContentIndex::default()));

    std::fs::write(
        &child_path,
        "@Component({ selector: 'app-renamed' }) export class ChildComponent {}",
    )
    .unwrap();
    let renamed = super::reindex_paths_sync_scoped(
        &content_index,
        &Some(Arc::clone(&definition_index)),
        &[],
        std::slice::from_ref(&child_path),
        &[],
        &["ts".to_string()],
    );
    assert_eq!(renamed.def_updated, 1);
    {
        let definition_index = definition_index.read().unwrap();
        let parent = definition_index
            .definitions
            .iter()
            .enumerate()
            .find(|(index, definition)| {
                definition.name == "ParentComponent"
                    && definition_index
                        .file_index
                        .get(&definition.file_id)
                        .is_some_and(|definitions| definitions.contains(&(*index as u32)))
            })
            .map(|(index, _)| index as u32)
            .unwrap();
        assert_eq!(definition_index.definition_generation, generation + 1);
        assert!(!definition_index.selector_index.contains_key("app-child"));
        assert!(definition_index.selector_index.contains_key("app-renamed"));
        assert_eq!(definition_index.template_children[&parent], vec!["app-child"]);
        assert_eq!(definition_index.template_parents["app-child"], vec![parent]);
    }

    std::fs::remove_file(&child_path).unwrap();
    let removed = super::reindex_paths_sync_scoped(
        &content_index,
        &Some(Arc::clone(&definition_index)),
        &[],
        &[],
        std::slice::from_ref(&child_path),
        &["ts".to_string()],
    );
    assert_eq!(removed.def_updated, 1);
    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.definition_generation, generation + 2);
    assert!(!definition_index.selector_index.contains_key("app-renamed"));
    assert!(definition_index.template_parents.contains_key("app-child"));
}
#[cfg(feature = "lang-typescript")]
#[test]
fn periodic_rescan_recovers_missed_angular_template_event_atomically() {
    let (_temp, root, content_index) = make_batch_test_setup();
    content_index.write().unwrap().created_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 5;
    let component_path = root.join("components.ts");
    let template_path = root.join("external.html");
    std::fs::write(
        &component_path,
        r#"@Component({ selector: 'app-old' })
export class OldComponent {}
@Component({ selector: 'app-new' })
export class NewComponent {}
@Component({ selector: 'app-parent', templateUrl: './external.html' })
export class ParentComponent {}"#,
    )
    .unwrap();
    std::fs::write(&template_path, "<app-old></app-old>").unwrap();

    let definition_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    let parent = definition_index
        .definitions
        .iter()
        .position(|definition| definition.name == "ParentComponent")
        .unwrap() as u32;
    let generation = definition_index.definition_generation;
    let definition_index = Arc::new(RwLock::new(definition_index));

    std::fs::write(&template_path, "<app-new></app-new>").unwrap();
    let owner_key = crate::definitions::definition_input_key(&template_path);
    let revision = crate::definitions::definition_input_revision(&template_path).unwrap();
    {
        let mut index = definition_index.write().unwrap();
        let fingerprint = index.input_fingerprints.get_mut(&owner_key).unwrap();
        fingerprint.size = revision.size;
        fingerprint.modified_nanos = revision.modified_nanos;
        crate::definitions::mark_pending_definition_conflicts(
            &mut index,
            &std::collections::HashSet::from([template_path.clone()]),
        );
    }
    let stats = Arc::new(super::WatcherStats::new());
    let file_index_dirty = Arc::new(AtomicBool::new(false));
    let file_index = Arc::new(RwLock::new(None));
    let autosave_dirty = Arc::new(AtomicBool::new(false));
    let outcome = super::periodic_rescan_once(
        &content_index,
        &Some(Arc::clone(&definition_index)),
        &file_index,
        &file_index_dirty,
        &root.to_string_lossy(),
        &["cs".to_string()],
        &["ts".to_string()],
        &stats,
        false,
        &autosave_dirty,
        &test_trigram_build_gate(),
    );

    assert_eq!(outcome.content_added, 0);
    assert_eq!(outcome.content_modified, 0);
    assert_eq!(outcome.content_removed, 0);
    assert!(outcome.drift_detected);
    assert!(outcome.index_changed);
    assert!(autosave_dirty.load(Ordering::Relaxed));
    assert!(!file_index_dirty.load(Ordering::Relaxed));

    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.definition_generation, generation + 1);
    assert_eq!(definition_index.template_children[&parent], vec!["app-new"]);
    assert!(!definition_index.template_parents.contains_key("app-old"));
    assert_eq!(definition_index.template_parents["app-new"], vec![parent]);
    assert!(!definition_index
        .pending_definition_inputs
        .contains_key(&crate::path_identity_key(&template_path)));
}

#[cfg(feature = "lang-rust")]
#[test]
fn rebuild_freshness_reconciles_edits_after_full_build_reads() {
    use serde_json::json;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let root = crate::clean_path(&source.canonicalize().unwrap().to_string_lossy());
    let path = source.join("fixture.rs");
    let base = tmp.path().join("indexes");
    let exts = ["rs".to_string()];
    let probe = crate::index::build_counts::Probe::new(&root);
    let scan_start = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() - 120;
    let write = |name, timestamp| {
        std::fs::write(&path, format!("pub fn anchor() {{}}\npub fn {name}() {{ anchor(); }}\n")).unwrap();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(timestamp)).unwrap();
    };
    let after_read = |definition, build: &(dyn Fn() + Sync)| {
        write("oldcaller", scan_start - 10);
        probe.set_clock(scan_start);
        let (entered, resume) = probe.pause_after_read(definition);
        std::thread::scope(|scope| {
            let builder = scope.spawn(build);
            entered.recv_timeout(Duration::from_secs(10)).unwrap();
            write("newcaller", scan_start + 5);
            probe.set_clock(scan_start + 10);
            resume.send(()).unwrap();
            builder.join().unwrap();
        });
    };
    after_read(false, &|| {
        let index = crate::build_content_index(&crate::ContentIndexArgs {
            dir: root.clone(), ext: "rs".into(), threads: 1, ..Default::default()
        }).unwrap();
        assert!(index.index.contains_key("oldcaller"));
        crate::save_content_index(&index, &base).unwrap();
    });
    after_read(true, &|| {
        let index = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
            dir: root.clone(), ext: "rs".into(), threads: 1, respect_git_exclude: false,
        });
        assert!(index.name_index.contains_key("oldcaller"));
        crate::definitions::save_definition_index(&index, &base).unwrap();
    });

    let load = || {
        let index = crate::load_content_index(&root, "rs", &base).unwrap();
        let definitions = crate::definitions::load_definition_index(&root, "rs", &base).unwrap();
        crate::mcp::handlers::HandlerContext {
            index: Arc::new(RwLock::new(super::build_watch_index_from(index))),
            def_index: Some(Arc::new(RwLock::new(definitions))),
            workspace: Arc::new(RwLock::new(crate::mcp::handlers::WorkspaceBinding::pinned(root.clone()))),
            server_ext: "rs".into(),
            ..Default::default()
        }
    };
    let ctx = load();
    let reconcile = |ctx: &crate::mcp::handlers::HandlerContext| super::periodic_rescan_once(
        &ctx.index, &ctx.def_index, &ctx.file_index, &ctx.file_index_dirty,
        &root, &exts, &exts, &ctx.watcher_stats, false, &ctx.autosave_dirty, &ctx.trigram_build_gate,
    );
    let assert_public = |ctx, name, absent| {
        let call = |tool, args| {
            let result = crate::mcp::handlers::dispatch_tool(ctx, tool, &args);
            assert!(!result.is_error, "{result:?}");
            serde_json::from_str::<serde_json::Value>(&result.content[0].text).unwrap()
        };
        let grep = |term| call("xray_grep", json!({
            "terms": [term], "substring": false, "countOnly": true,
        }))["summary"]["totalOccurrences"].as_u64().unwrap();
        let definitions = |name| call("xray_definitions", json!({
            "name": [name], "exactNameOnly": true,
        }))["definitions"].as_array().unwrap().len();
        let callers = call("xray_callers", json!({"method": ["anchor"], "depth": 1}));
        assert_eq!((grep(name), grep(absent), definitions(name), definitions(absent)),
            (1, 0, 1, 0), "{callers}");
        let tree = callers["callTree"].as_array().unwrap();
        assert_eq!(tree.len(), 1, "{callers}");
        assert_eq!(tree[0]["method"], name, "{callers}");
    };
    assert!(reconcile(&ctx).index_changed, "post-read edit must be eligible for reconciliation");
    assert_public(&ctx, "newcaller", "oldcaller");
    assert!(super::periodic_autosave_with_scope(&ctx.index, &ctx.def_index, &base, None));
    let restarted = load();
    assert!(!reconcile(&restarted).index_changed, "unchanged restart must not update the index");
    assert_public(&restarted, "newcaller", "oldcaller");
}

#[test]
fn periodic_rescan_detected_dirty_tokenize_failure_does_not_set_autosave_dirty() {
    let (_tmp, root, index) = make_batch_test_setup();
    let file_a = root.join("a.cs");
    let file_b = root.join("b.cs");

    // Reduce the fixture to a single indexed file so the rescan has exactly one
    // content drift: a modified a.cs. That keeps the assertion sharp; no added
    // or removed file should be able to set autosave_dirty on its own.
    std::fs::remove_file(&file_b).unwrap();
    {
        let mut idx = index.write().unwrap();
        idx.files.truncate(1);
        idx.file_token_counts.truncate(1);
        idx.total_tokens = idx.file_token_counts.iter().map(|&count| count as u64).sum();
        if let Some(ref mut p2id) = idx.path_to_id {
            p2id.remove(&crate::path_identity_key(&file_b));
        }
        for postings in idx.index.values_mut() {
            postings.retain(|posting| posting.file_id == 0);
        }
        idx.index.retain(|_, postings| !postings.is_empty());
        idx.rebuild_file_tokens();
        idx.created_at = 0;
        idx.trigram_dirty = false;
    }

    // Make a.cs too large to index. scan_dir_state still sees a real modified
    // .cs file, but tokenize_file_standalone returns None via read_file_lossy's
    // MAX_INDEX_FILE_BYTES guard. This models the reviewer-found path where
    // drift is detected but reconcile applies zero content changes.
    let oversized = std::fs::OpenOptions::new().write(true).open(&file_a).unwrap();
    oversized.set_len(crate::MAX_INDEX_FILE_BYTES + 1).unwrap();
    drop(oversized);

    let stats = Arc::new(super::WatcherStats::new());
    let file_index_dirty = Arc::new(AtomicBool::new(false));
    let file_index = Arc::new(RwLock::new(None));
    let autosave_dirty = Arc::new(AtomicBool::new(false));
    let trigram_build_gate = test_trigram_build_gate();
    let outcome = super::periodic_rescan_once(
        &index, &None, &file_index, &file_index_dirty,
        &root.to_string_lossy(),
        &["cs".to_string()],
        &["cs".to_string()],
        &stats,
        false,
        &autosave_dirty,
        &trigram_build_gate,
    );

    assert!(outcome.drift_detected, "oversized dirty file must still be detected as drift");
    assert_eq!(outcome.content_added, 0);
    assert_eq!(outcome.content_removed, 0);
    assert_eq!(outcome.content_modified, 1);
    assert_eq!(stats.periodic_rescan_drift_events.load(Ordering::Relaxed), 1);
    assert!(file_index_dirty.load(Ordering::Relaxed),
        "file-list invalidation is still detection-based so xray_fast can rebuild");
    assert!(!autosave_dirty.load(Ordering::Relaxed),
        "failed content apply must not checkpoint the stale content snapshot");

    let idx = index.read().unwrap();
    assert!(idx.path_to_id.as_ref().unwrap().contains_key(&crate::path_identity_key(&file_a)));
    assert!(idx.index.contains_key("alpha"), "old postings stay searchable until a later successful retry");
    assert_eq!(idx.file_token_counts[0], 10);
    assert_eq!(idx.created_at, 0, "failed apply must leave the retry watermark untouched");
    assert!(!idx.trigram_dirty, "failed apply must not mark derived trigram state dirty");
    drop(idx);
    let trigram = trigram_build_gate.snapshot(&index);
    assert_eq!(
        trigram.last_dirty_trigger,
        crate::mcp::handlers::utils::TrigramDirtyTrigger::Unknown,
    );
}

#[test]
fn periodic_rescan_definition_parse_failure_sets_autosave_dirty() {
    let (_tmp, root, index) = make_batch_test_setup();
    let file_a = root.join("a.cs");
    let file_b = root.join("b.cs");
    let clean_a = crate::clean_path(&file_a.to_string_lossy());

    // Isolate one dirty file exactly like the content-only regression above.
    // Content reconcile will apply zero changes, while definition reconcile will
    // remove stale definitions for the same file after parsing fails.
    std::fs::remove_file(&file_b).unwrap();
    {
        let mut idx = index.write().unwrap();
        idx.files.truncate(1);
        idx.file_token_counts.truncate(1);
        idx.total_tokens = idx.file_token_counts.iter().map(|&count| count as u64).sum();
        if let Some(ref mut p2id) = idx.path_to_id {
            p2id.remove(&crate::path_identity_key(&file_b));
        }
        for postings in idx.index.values_mut() {
            postings.retain(|posting| posting.file_id == 0);
        }
        idx.index.retain(|_, postings| !postings.is_empty());
        idx.rebuild_file_tokens();
        idx.created_at = 0;
        idx.trigram_dirty = false;
    }

    let mut name_index = HashMap::new();
    name_index.insert("alpha".to_string(), vec![0]);
    let mut kind_index = HashMap::new();
    kind_index.insert(crate::definitions::DefinitionKind::Class, vec![0]);
    let mut file_def_index = HashMap::new();
    file_def_index.insert(0u32, vec![0]);
    let mut path_to_id = HashMap::new();
    path_to_id.insert(crate::path_identity_key(&file_a), 0u32);
    let def_index = Arc::new(RwLock::new(crate::definitions::DefinitionIndex {
        root: root.to_string_lossy().to_string(),
        created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![clean_a.clone()],
        definitions: vec![crate::definitions::DefinitionEntry {
            file_id: 0,
            name: "Alpha".to_string(),
            kind: crate::definitions::DefinitionKind::Class,
            line_start: 1,
            line_end: 1,
            parent: None,
            signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        }],
        name_index,
        kind_index,
        file_index: file_def_index,
        path_to_id,
        ..Default::default()
    }));

    let oversized = std::fs::OpenOptions::new().write(true).open(&file_a).unwrap();
    oversized.set_len(crate::MAX_INDEX_FILE_BYTES + 1).unwrap();
    drop(oversized);

    let stats = Arc::new(super::WatcherStats::new());
    let file_index_dirty = Arc::new(AtomicBool::new(false));
    let file_index = Arc::new(RwLock::new(None));
    let autosave_dirty = Arc::new(AtomicBool::new(false));
    let outcome = super::periodic_rescan_once(
        &index, &Some(Arc::clone(&def_index)), &file_index, &file_index_dirty,
        &root.to_string_lossy(),
        &["cs".to_string()],
        &["cs".to_string()],
        &stats,
        false,
        &autosave_dirty,
        &test_trigram_build_gate(),
    );

    assert!(outcome.drift_detected);
    assert_eq!(outcome.content_modified, 1);
    assert!(autosave_dirty.load(Ordering::Relaxed),
        "definition parse failure removes stale defs and must be checkpointed");

    let idx = index.read().unwrap();
    assert!(idx.index.contains_key("alpha"),
        "content index keeps old postings because content tokenization failed");
    assert_eq!(idx.created_at, 0,
        "content watermark must remain retryable even though def index changed");
    drop(idx);

    let def_idx = def_index.read().unwrap();
    assert!(!def_idx.file_index.contains_key(&0),
        "definition reconcile removes stale definitions when dirty parse fails");
    assert!(!def_idx.name_index.contains_key("alpha"));
    assert!(def_idx.path_to_id.contains_key(&crate::path_identity_key(&file_a)),
        "dirty parse failure is not a deletion; path mapping stays for retry");
    assert!(!def_idx.input_fingerprints.contains_key(
        &crate::definitions::definition_input_key(&file_a)
    ), "failed periodic parse must drop its stale source fingerprint");
    assert!(def_idx.created_at > 0,
        "definition reconcile advances its own watermark and needs autosave");
}


#[test]
fn periodic_rescan_detects_removed_file_and_reconciles_content() {
    let (_tmp, root, index) = make_batch_test_setup();
    let stats = Arc::new(super::WatcherStats::new());
    let file_index_dirty = Arc::new(AtomicBool::new(false));
    let file_index = Arc::new(RwLock::new(None));

    // Delete b.cs directly from disk.
    std::fs::remove_file(root.join("b.cs")).unwrap();

    let autosave_dirty = Arc::new(AtomicBool::new(false));
    let outcome = super::periodic_rescan_once(
        &index, &None, &file_index, &file_index_dirty,
        &root.to_string_lossy(),
        &["cs".to_string()],
        &["cs".to_string()],
        &stats,
        false,
        &autosave_dirty,
        &test_trigram_build_gate(),
    );

    assert!(outcome.drift_detected);
    assert_eq!(outcome.content_removed, 1);
    assert_eq!(stats.periodic_rescan_drift_events.load(Ordering::Relaxed), 1);

    let clean_b = crate::clean_path(&root.join("b.cs").to_string_lossy());
    let idx = index.read().unwrap();
    assert!(
        !idx.path_to_id.as_ref().unwrap()
            .contains_key(&content_path_key(Path::new(&clean_b))),
        "reconcile_content_index must have purged the deleted file"
    );
}

#[test]
fn periodic_rescan_file_index_drift_sets_dirty_flag() {
    // FileIndex tracks ALL files (incl. extensions outside --ext).
    // A new .json file added directly to disk must set
    // file_index_dirty even though it doesn't touch the content index.
    let (_tmp, root, index) = make_batch_test_setup();
    {
        let mut idx = index.write().unwrap();
        idx.created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 5;
    }
    let stats = Arc::new(super::WatcherStats::new());
    let file_index_dirty = Arc::new(AtomicBool::new(false));
    let file_index = Arc::new(RwLock::new(Some(crate::FileIndex {
        root: root.to_string_lossy().to_string(),
        format_version: crate::FILE_INDEX_VERSION,
        created_at: 0,
        max_age_secs: 86400,
        entries: vec![
            crate::FileEntry { path: "a.cs".to_string(), size: 0, modified: 0, is_dir: false },
            crate::FileEntry { path: "b.cs".to_string(), size: 0, modified: 0, is_dir: false },
        ],
        respect_git_exclude: false,
        hidden: false,
        no_ignore: false,
    })));

    std::fs::write(root.join("config.json"), "{}").unwrap();

    let autosave_dirty = Arc::new(AtomicBool::new(false));
    let outcome = super::periodic_rescan_once(
        &index, &None, &file_index, &file_index_dirty,
        &root.to_string_lossy(),
        &["cs".to_string()], // .json is OUTSIDE --ext on purpose
        &["cs".to_string()],
        &stats,
        false,
        &autosave_dirty,
        &test_trigram_build_gate(),
    );

    assert!(outcome.drift_detected, "file-list drift must be detected");
    assert_eq!(outcome.content_added, 0, ".json must NOT touch content index");
    assert_eq!(outcome.file_index_added, 1);
    assert!(!outcome.index_changed, "file-list-only drift must preserve continuation tokens");
    assert!(file_index_dirty.load(Ordering::Relaxed),
        "file_index_dirty must be set so the next xray_fast rebuilds");
}

// ─── start_periodic_rescan thread ────────────────────────────────────
//
// Phase 3 of the periodic-rescan rollout: thread that ticks
// `periodic_rescan_once` on a configurable interval. Tests cover the
// shutdown and clamping contracts.

#[test]
fn periodic_rescan_min_interval_is_ten_seconds() {
    // Guard against accidentally setting the floor too low and
    // schedule-walking a large workspace every second.
    assert_eq!(super::MIN_RESCAN_INTERVAL_SEC, 10);
}

#[test]
fn start_periodic_rescan_runs_at_least_one_tick_and_exits_on_generation_change() {
    let (tmp, _root, index) = make_batch_test_setup();
    let stats = Arc::new(super::WatcherStats::new());
    let file_index_dirty = Arc::new(AtomicBool::new(false));
    let file_index = Arc::new(RwLock::new(None));
    let generation = Arc::new(AtomicU64::new(0));

    // Use the minimum interval so the test takes ≤ ~12 s instead of 5 min.
    let autosave_dirty = Arc::new(AtomicBool::new(false));
    super::start_periodic_rescan(
        Arc::clone(&index),
        None,
        Arc::clone(&file_index),
        Arc::clone(&file_index_dirty),
        tmp.path().to_path_buf(),
        vec!["cs".to_string()],
        vec!["cs".to_string()],
        super::MIN_RESCAN_INTERVAL_SEC,
        Arc::clone(&generation),
        0,
        Arc::new(AtomicU64::new(1)),
        Arc::clone(&stats),
        false,
        autosave_dirty,
        test_trigram_build_gate(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(true)),
        [Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false))],
    );

    // Wait for the first tick (interval + small slack for thread scheduling).
    let deadline = Instant::now()
        + Duration::from_secs(super::MIN_RESCAN_INTERVAL_SEC + 5);
    while Instant::now() < deadline
        && stats.periodic_rescan_total.load(Ordering::Relaxed) == 0 {
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(
        stats.periodic_rescan_total.load(Ordering::Relaxed) >= 1,
        "rescan thread must tick at least once within {} s",
        super::MIN_RESCAN_INTERVAL_SEC + 5
    );

    // Bump generation — thread must exit within ~RESCAN_SHUTDOWN_POLL.
    generation.fetch_add(1, Ordering::Release);
    let exit_deadline = Instant::now() + Duration::from_secs(3);
    let ticks_at_signal = stats.periodic_rescan_total.load(Ordering::Relaxed);
    // Sleep one additional interval-floor — if the thread is still alive
    // it would tick again; if it exited cleanly the counter stays put.
    std::thread::sleep(Duration::from_secs(super::MIN_RESCAN_INTERVAL_SEC + 2));
    assert!(
        Instant::now() < exit_deadline.checked_add(Duration::from_secs(super::MIN_RESCAN_INTERVAL_SEC + 5)).unwrap(),
        "test shouldn't have wandered past its own deadline"
    );
    let ticks_after_wait = stats.periodic_rescan_total.load(Ordering::Relaxed);
    assert_eq!(
        ticks_after_wait, ticks_at_signal,
        "thread must stop ticking after generation change (ticks: {} → {})",
        ticks_at_signal, ticks_after_wait
    );
}

// ─── Phase 4: integration — recover from a "lost" notify event ───────
//
// These tests validate the full Phase 3 thread end-to-end: the
// rescan thread detects on-disk changes that the notify event stream
// would have delivered (in a real run) and reconciles the indexes.
// We simulate a perfectly-lost event by NOT spawning `start_watcher`
// at all — only `start_periodic_rescan`. If the periodic path catches
// the file, the architecture is sound regardless of how flaky the
// underlying notify backend is on a given platform.
//
// Each test waits ~MIN_RESCAN_INTERVAL_SEC for one tick (10 s today).
// Slow but unavoidable — the floor exists to prevent self-DoS in
// production. Marked `#[ignore]` would defeat the purpose of an
// integration check on the bug we're fixing, so they run on every
// `cargo test`.

#[test]
fn periodic_rescan_thread_waits_for_initial_build_completion() {
    let (_tmp, root, index) = make_batch_test_setup();
    let stats = Arc::new(super::WatcherStats::new());
    let generation = Arc::new(AtomicU64::new(0));
    let content_terminal = Arc::new(AtomicBool::new(false));
    let def_terminal = Arc::new(AtomicBool::new(true));
    super::start_periodic_rescan(
        Arc::clone(&index),
        None,
        Arc::new(RwLock::new(None)),
        Arc::new(AtomicBool::new(false)),
        root.clone(),
        vec!["cs".to_string()],
        vec!["cs".to_string()],
        super::MIN_RESCAN_INTERVAL_SEC,
        Arc::clone(&generation),
        0,
        Arc::new(AtomicU64::new(1)),
        Arc::clone(&stats),
        false,
        Arc::new(AtomicBool::new(false)),
        test_trigram_build_gate(),
        Arc::clone(&content_terminal),
        Arc::clone(&def_terminal),
        [Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false))],
    );
    let new_file = root.join("during_build.cs");
    std::fs::write(&new_file, "class DuringBuild {}").unwrap();

    let deadline = Instant::now()
        + Duration::from_secs(super::MIN_RESCAN_INTERVAL_SEC + 2);
    while Instant::now() < deadline
        && stats.periodic_rescan_total.load(Ordering::Relaxed) == 0
    {
        thread::sleep(Duration::from_millis(20));
    }
    let premature_ticks = stats.periodic_rescan_total.load(Ordering::Relaxed);
    let premature_file = index.read().unwrap().files.iter().any(|path| {
        crate::path_eq(path, &new_file.to_string_lossy())
    });
    let completed_at = Instant::now();
    content_terminal.store(true, Ordering::Release);
    def_terminal.store(true, Ordering::Release);
    let deadline = Instant::now()
        + Duration::from_secs(super::MIN_RESCAN_INTERVAL_SEC + 5);
    while Instant::now() < deadline
        && stats.periodic_rescan_drift_events.load(Ordering::Relaxed) == 0
    {
        thread::sleep(Duration::from_millis(20));
    }
    let resumed_after = completed_at.elapsed();
    generation.fetch_add(1, Ordering::Release);

    assert_eq!(premature_ticks, 0, "rescan must not race the initial build");
    assert!(!premature_file, "pending initial builds must not be mutated");
    assert!(
        resumed_after >= Duration::from_secs(super::MIN_RESCAN_INTERVAL_SEC),
        "first rescan interval must start after build completion",
    );
    assert!(
        stats.periodic_rescan_drift_events.load(Ordering::Relaxed) > 0,
        "rescan must resume after initial builds finish",
    );
    assert!(index.read().unwrap().files.iter().any(|path| {
        crate::path_eq(path, &new_file.to_string_lossy())
    }));
}

#[test]
fn periodic_rescan_thread_recovers_lost_create_event() {
    // Acceptance #4 of docs/todo_approved_2026-04-21_watcher-periodic-rescan.md:
    // simulate a fully-lost notify event by spawning ONLY the periodic
    // rescan thread — no watcher. A new file written directly to disk
    // must appear in both ContentIndex and FileIndex within one tick.
    let (_tmp, root, index) = make_batch_test_setup();
    let stats = Arc::new(super::WatcherStats::new());
    let file_index_dirty = Arc::new(AtomicBool::new(false));
    let file_index = Arc::new(RwLock::new(None));
    let generation = Arc::new(AtomicU64::new(0));
    let index_epoch = Arc::new(AtomicU64::new(1));

    let autosave_dirty = Arc::new(AtomicBool::new(false));
    super::start_periodic_rescan(
        Arc::clone(&index),
        None,
        Arc::clone(&file_index),
        Arc::clone(&file_index_dirty),
        root.clone(),
        vec!["cs".to_string()],
        vec!["cs".to_string()],
        super::MIN_RESCAN_INTERVAL_SEC,
        Arc::clone(&generation),
        0,
        Arc::clone(&index_epoch),
        Arc::clone(&stats),
        false,
        autosave_dirty,
        test_trigram_build_gate(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(true)),
        [Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false))],
    );

    // Drop a new .cs file directly on disk *without* notifying any
    // watcher — this is the bug scenario from
    // docs/bug-reports/bug-2026-04-21-watcher-misses-new-files-both-indexes.md.
    let new_file = root.join("gamma.cs");
    std::fs::write(&new_file, "class Gamma { Logger log; }").unwrap();
    let clean_new = crate::clean_path(&new_file.to_string_lossy());

    // Wait for the first tick + a small margin for thread scheduling
    // and the reconcile walk on a 3-file tree.
    let deadline = Instant::now()
        + Duration::from_secs(super::MIN_RESCAN_INTERVAL_SEC + 10);
    while Instant::now() < deadline
        && stats.periodic_rescan_drift_events.load(Ordering::Relaxed) == 0 {
        std::thread::sleep(Duration::from_millis(200));
    }

    // Stop the thread before assertions so a failure doesn't leak it
    // across the rest of the suite.
    generation.fetch_add(1, Ordering::Release);

    assert!(
        stats.periodic_rescan_drift_events.load(Ordering::Relaxed) >= 1,
        "rescan thread must register drift after a lost create event \
         (drift_events={}, total_ticks={})",
        stats.periodic_rescan_drift_events.load(Ordering::Relaxed),
        stats.periodic_rescan_total.load(Ordering::Relaxed)
    );

    let idx = index.read().unwrap();
    assert!(
        idx.files.iter().any(|f| f == &clean_new),
        "ContentIndex.files must contain reconciled new file {} \
         (got {} files: {:?})",
        clean_new, idx.files.len(), idx.files
    );
    drop(idx);

    assert!(
        file_index_dirty.load(Ordering::Relaxed),
        "file_index_dirty must be set so the next xray_fast rebuilds"
    );
    assert!(
        index_epoch.load(Ordering::Acquire) > 1,
        "periodic drift reconciliation must invalidate continuation tokens",
    );
}


// ─── record_watcher_event_error ────────────────────────────
//
// P2 follow-up from docs/code-reviews/2026-04-21_audit-3day-hidden-bugs.md:
// the `Ok(Err(e))` arm of the watcher loop was previously untested, so a
// 4-hour regression where `events_errors.fetch_add` was wired to the
// wrong counter shipped without any test catching it. Extracting the
// arm into `record_watcher_event_error` gives us a direct unit test.

#[test]
fn record_watcher_event_error_bumps_events_errors_and_nothing_else() {
    let stats = super::WatcherStats::new();
    let err = notify::Error::generic("simulated backend failure");

    super::record_watcher_event_error(&stats, &err);

    assert_eq!(stats.events_errors.load(Ordering::Relaxed), 1,
        "events_errors must bump on a notify backend error");
    // Guard against regressions that route the error into the wrong
    // counter (the exact class of bug that slipped through for 4 hours).
    assert_eq!(stats.events_total.load(Ordering::Relaxed), 0);
    assert_eq!(stats.events_empty_paths.load(Ordering::Relaxed), 0);
    assert_eq!(stats.periodic_rescan_total.load(Ordering::Relaxed), 0);
    assert_eq!(stats.periodic_rescan_drift_events.load(Ordering::Relaxed), 0);

    // Second error must accumulate (not clobber).
    super::record_watcher_event_error(&stats, &err);
    assert_eq!(stats.events_errors.load(Ordering::Relaxed), 2);
}

// ─── Stale `files` counter regression tests ─────────────────────────
//
// Regression coverage for `user-stories/stale-content-index-files-counter.md`:
// `idx.files` is a file_id allocator (append-only, never shrinks). On removal
// we tombstone the slot (clear the String); the live count is `path_to_id.len()`
// surfaced via `live_file_count()`. These tests pin the contract end-to-end so
// `xray_info`, `IndexMeta`, and memory estimates can no longer drift up after
// reconciliation removes files.

#[test]
fn live_file_count_matches_path_to_id_after_removal() {
    let (_tmp, root, index) = make_batch_test_setup();
    let file_a = root.join("a.cs");
    let clean_a = crate::clean_path(&file_a.to_string_lossy());

    let mut dirty = HashSet::new();
    let mut removed = HashSet::new();
    removed.insert(PathBuf::from(&clean_a));

    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());

    let idx = index.read().unwrap();
    assert_eq!(idx.live_file_count(), 1,
        "after removing 1 of 2 files, live_file_count must report 1, not the Vec capacity 2");
    assert_eq!(idx.files.len(), 2,
        "files Vec is append-only — capacity must stay at 2 (file_id stability)");
    assert!(idx.files[0].is_empty(),
        "removed file's slot must be tombstoned (empty string), got {:?}", idx.files[0]);
    assert!(!idx.files[1].is_empty(),
        "surviving file's slot must NOT be tombstoned");
    assert_eq!(idx.path_to_id.as_ref().unwrap().len(), 1,
        "path_to_id must reflect the live set");
}

#[test]
fn live_file_count_falls_back_to_files_when_no_path_to_id() {
    // Cold CLI build (no --watch) has path_to_id = None and no removals can
    // occur. live_file_count must fall back to files.len() (filtering empties).
    let mut idx = ContentIndex {
        root: ".".to_string(),
        files: vec!["a.cs".to_string(), "b.cs".to_string()],
        path_to_id: None,
        ..Default::default()
    };
    assert_eq!(idx.live_file_count(), 2,
        "no path_to_id → live count = non-empty files");

    // Defensive: legacy on-disk index containing tombstoned slots from an
    // old session must still report the correct live count after a cold load.
    idx.files.push(String::new());
    assert_eq!(idx.live_file_count(), 2,
        "empty tombstone slot must NOT be counted");
}

#[test]
fn build_watch_index_skips_tombstoned_slots() {
    // A legacy index loaded with --watch must not resurrect tombstoned files
    // into path_to_id (would create a junk PathBuf("") entry).
    let mut idx = ContentIndex {
        root: ".".to_string(),
        files: vec!["live.cs".to_string(), String::new(), "other.cs".to_string()],
        ..Default::default()
    };
    // Mimic the persisted state: trigram empty, path_to_id None on disk.
    idx.path_to_id = None;

    let watched = build_watch_index_from(idx);
    let p2id = watched.path_to_id.as_ref().expect("path_to_id must be Some");

    assert_eq!(p2id.len(), 2, "tombstone slot must NOT be inserted");
    assert!(p2id.contains_key(&PathBuf::from("live.cs")));
    assert!(p2id.contains_key(&PathBuf::from("other.cs")));
    assert!(!p2id.contains_key(&PathBuf::from("")),
        "empty PathBuf must never appear in path_to_id (regression: would loop forever in reconcile)");
    // file_id stability is preserved — "other.cs" must keep id=2, not be remapped to 1.
    assert_eq!(p2id[&PathBuf::from("other.cs")], 2);
}

#[test]
fn content_index_meta_uses_live_count_after_removal() {
    let (_tmp, root, index) = make_batch_test_setup();
    let file_a = root.join("a.cs");
    let clean_a = crate::clean_path(&file_a.to_string_lossy());

    let mut dirty = HashSet::new();
    let mut removed = HashSet::new();
    removed.insert(PathBuf::from(&clean_a));
    process_batch(&index, &None, &mut dirty, &mut removed, &test_trigram_build_gate());

    let idx = index.read().unwrap();
    let meta = crate::index::content_index_meta(&idx);
    assert_eq!(meta.files, 1,
        "IndexMeta.files MUST be the live count, not the Vec capacity. \
         This is the cross-session ratchet bug: meta is what later sessions \
         echo back via `serve: content loaded (files=N)` log.");
}


// ─── MCP-WCH-006: post-reconcile checkpoint ──────────────────────────────
//
// These tests cover both the pure decision helper
// `post_reconcile_checkpoint_needed` and the durability sequence it gates:
// after `start_watcher` runs `reconcile_content_index`, any add/remove
// activity must reach the on-disk `.meta` immediately — not only after the
// next 10-minute `periodic_autosave` tick. See
// `user-stories/meta-checkpoint-durability.md` (Hole #1).
//
// Two reviewer-caught regressions during PR review (commit-reviewer
// 2026-04-25), both fixed in this same change set:
//   HIGH (first pass): gate on add/remove COUNTS, not net live-count
//     delta — offline replace (delete A.cs + add B.cs) keeps live count
//     constant but mutates index.
//   MEDIUM (second pass): include MODIFIED in the gate — modify-only
//     reconcile rewrites postings in-place and would otherwise let
//     session C serve stale search results after a force-kill.

#[test]
fn test_post_reconcile_checkpoint_needed_triggers_on_content_add() {
    assert!(post_reconcile_checkpoint_needed(1, 0, 0, false),
        "add-only delta must trigger save");
    assert!(post_reconcile_checkpoint_needed(7, 0, 0, false),
        "multi-add must trigger save");
}

#[test]
fn test_post_reconcile_checkpoint_needed_triggers_on_content_removal() {
    assert!(post_reconcile_checkpoint_needed(0, 0, 1, false),
        "remove-only delta must trigger save (the original ratchet scenario)");
    assert!(post_reconcile_checkpoint_needed(0, 0, 5, false),
        "multi-remove must trigger save");
}

#[test]
fn test_post_reconcile_checkpoint_needed_triggers_on_content_modify() {
    // Reviewer-caught MEDIUM (commit-reviewer 2026-04-25, second pass):
    // modify-only reconcile rewrites postings in-place. Without this case
    // in the gate, force-kill of session B → session C loads stale postings
    // and serves outdated search results for the modified file. The bug
    // is silent (no counter mismatch in xray_info) but visible to xray_grep.
    assert!(post_reconcile_checkpoint_needed(0, 1, 0, false),
        "modify-only delta must trigger save — stale postings on disk \
         would serve outdated search results until the next periodic save");
    assert!(post_reconcile_checkpoint_needed(0, 4, 0, false),
        "multi-modify must trigger save for the same reason");
}

#[test]
fn test_post_reconcile_checkpoint_needed_triggers_on_content_replace() {
    // Offline replace: delete A.cs + add B.cs → net live count unchanged but
    // index allocator grew and tombstoned a slot. Reviewer-caught HIGH
    // (commit-reviewer 2026-04-25, first pass): pre-fix `before != after`
    // gate would have skipped this and let session C load stale
    // `idx.files[]` after a force-kill of session B.
    assert!(post_reconcile_checkpoint_needed(1, 0, 1, false),
        "replace (1 add + 1 remove) MUST trigger save — the index allocator \
         grew and a slot was tombstoned even though live count is unchanged");
    assert!(post_reconcile_checkpoint_needed(3, 0, 3, false),
        "multi-replace MUST trigger save for the same reason");
}

#[test]
fn test_post_reconcile_checkpoint_needed_triggers_on_def_change() {
    // Def change with no content delta still must save: def-index .meta
    // and binary payload encode per-file definitions, not just a count.
    assert!(post_reconcile_checkpoint_needed(0, 0, 0, true),
        "def-only change (e.g. modified .cs body, unchanged file set) must save");
}

#[test]
fn test_post_reconcile_checkpoint_needed_skipped_on_noop() {
    // True steady-state startup: nothing changed in either index → must NOT
    // save. Required to keep cold-start cost zero on in-sync workspaces.
    assert!(!post_reconcile_checkpoint_needed(0, 0, 0, false),
        "no-op reconcile must NOT trigger a save (would cost 1.5-3s on a 60K repo)");
}

// ---------------------------------------------------------------------
// PR-B (Hole #2 / MCP-WCH-007): autosave_due gate unit tests.
//
// `autosave_due(have_unsaved, since_last_save) -> bool` is the pure
// timing decision behind the `start_watcher` two-tier autosave. It must:
//   - Stay silent on idle workspaces (no unsaved + below max ceiling).
//   - Fire after AUTOSAVE_QUIET_INTERVAL when there's pending work
//     (bursty edits then idle — the data-loss hole this PR closes).
//   - Fire unconditionally past AUTOSAVE_MAX_INTERVAL (defensive
//     ceiling matching legacy behavior).
// ---------------------------------------------------------------------

#[test]
fn test_autosave_due_skipped_when_idle_and_below_max() {
    // No unsaved work, well below the max ceiling → must NOT save. This
    // is the steady-state idle workspace case (no edits in hours,
    // periodic_autosave should not write to disk).
    assert!(!autosave_due(false, Duration::from_secs(0)));
    assert!(!autosave_due(false, Duration::from_secs(29)));
    assert!(!autosave_due(false, Duration::from_secs(120)));
    assert!(!autosave_due(false, AUTOSAVE_MAX_INTERVAL - Duration::from_secs(1)));
}

#[test]
fn test_autosave_due_skipped_when_unsaved_but_below_quiet() {
    // We just applied a batch (have_unsaved=true) but the quiet interval
    // hasn't elapsed yet — must NOT save. This avoids per-event write
    // amplification on workspaces with rapid sustained activity (an
    // editor save burst, a `git checkout` storm, a build that touches
    // hundreds of files in <1s).
    assert!(!autosave_due(true, Duration::from_secs(0)));
    assert!(!autosave_due(true, Duration::from_secs(15)));
    assert!(!autosave_due(true, AUTOSAVE_QUIET_INTERVAL - Duration::from_secs(1)));
}

#[test]
fn test_autosave_due_fires_on_quiet_interval_with_unsaved() {
    // The bursty-edit-then-idle case (delete 50 files, idle for the
    // quiet window, force-kill). Pre-PR-B the legacy max-interval gate
    // would have lost all 50; with the quiet gate we save shortly
    // after the last batch.
    assert!(autosave_due(true, AUTOSAVE_QUIET_INTERVAL));
    assert!(autosave_due(true, AUTOSAVE_QUIET_INTERVAL + Duration::from_secs(1)));
    assert!(autosave_due(true, AUTOSAVE_QUIET_INTERVAL + Duration::from_secs(100)));
}

#[test]
fn test_autosave_due_fires_on_max_interval_even_when_idle() {
    // Defensive ceiling. Real `periodic_autosave` short-circuits via
    // its own `!idx.files.is_empty()` allocator-capacity gate when the
    // index has never held a file, so this is a no-op there — but the
    // gate itself must still fire to preserve legacy behavior.
    assert!(autosave_due(false, AUTOSAVE_MAX_INTERVAL));
    assert!(autosave_due(false, AUTOSAVE_MAX_INTERVAL + Duration::from_secs(1)));
    assert!(autosave_due(true, AUTOSAVE_MAX_INTERVAL));
}

#[test]
fn test_autosave_due_constants_have_expected_values() {
    // Pin the chosen budget so a future tweak lands intentionally
    // (and is reviewed against the durability/perf trade-off described
    // in `user-stories/meta-checkpoint-durability.md` Hole #2).
    //
    // 2026-05-05 history: briefly bumped to 900s/1800s to mitigate a
    // ~12s monolithic autosave cost on 78K-file workspaces, then
    // reverted back to 300s/600s after parallel content+def save,
    // parallel per-shard serialize, and 1 MB BufWriter together
    // collapsed Shared autosave to ~2.4s wall-clock (<1% of cadence).
    assert_eq!(AUTOSAVE_QUIET_INTERVAL, Duration::from_secs(300),
        "5min quiet interval bounds force-kill data loss to ~5min of unflushed activity; \
         autosave is ~2.4s on Shared post-parallelization (W1+W2+W3), so the cadence \
         is back to <1% wall-clock cost");
    assert_eq!(AUTOSAVE_MAX_INTERVAL, Duration::from_secs(600),
        "10min hard ceiling; clean-index ticks short-circuit cheaply via \
         `!idx.files.is_empty()` allocator-capacity gate");
    assert!(AUTOSAVE_QUIET_INTERVAL < AUTOSAVE_MAX_INTERVAL,
        "quiet interval must be tighter than max ceiling, otherwise have_unsaved gate is dead");
}

#[test]
fn test_autosave_success_clears_consumed_external_dirty_without_rearming() {
    let autosave_dirty = AtomicBool::new(true);
    let mut have_unsaved = false;

    let had_autosave_dirty = begin_autosave_attempt(&autosave_dirty);
    assert!(had_autosave_dirty);
    assert!(!autosave_dirty.load(Ordering::Relaxed));

    finish_autosave_attempt(true, had_autosave_dirty, &mut have_unsaved);

    assert!(!have_unsaved,
        "successful autosave must not copy the pre-save external dirty bit back into have_unsaved");
    assert!(!autosave_due(
        have_unsaved || autosave_dirty.load(Ordering::Relaxed),
        AUTOSAVE_QUIET_INTERVAL,
    ));
}

#[test]
fn test_autosave_success_preserves_external_dirty_set_during_save() {
    let autosave_dirty = AtomicBool::new(true);
    let mut have_unsaved = false;

    let had_autosave_dirty = begin_autosave_attempt(&autosave_dirty);
    autosave_dirty.store(true, Ordering::Relaxed);

    finish_autosave_attempt(true, had_autosave_dirty, &mut have_unsaved);

    assert!(!have_unsaved,
        "post-swap external dirty stays in the atomic channel, not the local one");
    assert!(autosave_dirty.load(Ordering::Relaxed),
        "external dirty set during serialization must survive for the next save");
    assert!(autosave_due(
        have_unsaved || autosave_dirty.load(Ordering::Relaxed),
        AUTOSAVE_QUIET_INTERVAL,
    ));
}

#[test]
fn test_autosave_failure_preserves_consumed_external_dirty_for_retry() {
    let autosave_dirty = AtomicBool::new(true);
    let mut have_unsaved = false;

    let had_autosave_dirty = begin_autosave_attempt(&autosave_dirty);
    finish_autosave_attempt(false, had_autosave_dirty, &mut have_unsaved);

    assert!(have_unsaved,
        "failed save must preserve retry pressure after consuming the external dirty bit");
    assert!(autosave_due(
        have_unsaved || autosave_dirty.load(Ordering::Relaxed),
        AUTOSAVE_QUIET_INTERVAL,
    ));
}

#[test]
fn test_periodic_autosave_returns_true_on_success() {
    // Sanity contract: a successful save must return true so callers
    // in start_watcher can clear `have_unsaved`. Pre-PR-B retry-fix
    // periodic_autosave returned (), so callers cleared have_unsaved
    // unconditionally and a transient write error meant we waited the
    // full AUTOSAVE_MAX_INTERVAL (10 min) before retrying.
    let (_tmp, _root, content_index) = make_batch_test_setup();
    let index_base = _tmp.path().join("idx");
    std::fs::create_dir_all(&index_base).unwrap();
    let result = periodic_autosave(&content_index, &None, &index_base);
    assert!(result, "successful save must return true");
}

#[test]
fn test_periodic_autosave_returns_true_on_empty_indexes() {
    // The allocator-capacity gate skips both saves when the index has
    // never held any file. That "nothing to do" outcome is durably
    // consistent with on-disk state by definition — must return true
    // so the caller clears `have_unsaved` and doesn't busy-retry on an
    // empty workspace.
    let tmp = tempfile::tempdir().unwrap();
    let index_base = tmp.path().to_path_buf();
    let empty_content = Arc::new(RwLock::new(ContentIndex::default()));
    let result = periodic_autosave(&empty_content, &None, &index_base);
    assert!(result,
        "empty (never-allocated) indexes are durably consistent — must return true");
}

#[test]
fn test_periodic_autosave_returns_false_on_poisoned_lock() {
    // Failure semantics: if the read lock is poisoned (a writer panicked
    // mid-update) we cannot safely save the index. Must return false so
    // the caller leaves `have_unsaved=true` for the next quiet-interval
    // tick to retry. Reviewer-caught (commit-reviewer 2026-04-25, PR-B
    // first review): pre-fix periodic_autosave returned () and callers
    // cleared the flag unconditionally, hiding the failure for up to
    // AUTOSAVE_MAX_INTERVAL.
    let (_tmp, _root, content_index) = make_batch_test_setup();
    let index_base = _tmp.path().join("idx");
    std::fs::create_dir_all(&index_base).unwrap();

    // Poison the lock by panicking while holding the write side.
    let idx_clone = Arc::clone(&content_index);
    let h = std::thread::spawn(move || {
        let _guard = idx_clone.write().unwrap();
        panic!("intentional poisoning for test");
    });
    let _ = h.join(); // expect Err — ignore, lock is now poisoned.
    assert!(content_index.read().is_err(),
        "lock should be poisoned after panicking writer");

    let result = periodic_autosave(&content_index, &None, &index_base);
    assert!(!result,
        "poisoned read lock must surface as save failure (return false) \
         so the caller retries instead of clearing `have_unsaved`");
}

#[test]
fn test_periodic_autosave_clone_snapshot_is_independent() {
    // Verify that ContentIndex::clone() produces an independent snapshot:
    // mutations to the live index after clone must NOT appear in the saved
    // file. The production autosave path no longer clones (it serializes
    // under read lock per user-stories/user-story_xray-autosave-clone-peak_2026-05-02.md),
    // but the Clone impl is still used by tests, manual snapshot APIs,
    // and is a load-bearing invariant if the clone-then-serialize pattern
    // is ever reintroduced. Test name kept for stability.
    let tmp = tempfile::tempdir().unwrap();
    let index_base = tmp.path();

    let content_index = Arc::new(RwLock::new(ContentIndex {
        root: tmp.path().to_string_lossy().to_string(),
        format_version: code_xray::CONTENT_INDEX_VERSION,
        files: vec!["original.cs".to_string()],
        index: {
            let mut m = HashMap::new();
            m.insert("original_token".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
            m
        },
        total_tokens: 1,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![1],
        ..Default::default()
    }));

    // Take a snapshot (simulating what periodic_autosave does)
    let snapshot = content_index.read().unwrap().clone();

    // Mutate the live index AFTER the snapshot was taken
    {
        let mut idx = content_index.write().unwrap();
        idx.files.push("mutated.cs".to_string());
        idx.index.insert("mutated_token".to_string(), vec![Posting { file_id: 1, lines: vec![2] }]);
        idx.total_tokens = 2;
        idx.file_token_counts.push(1);
    }

    // Save the snapshot (should contain only the ORIGINAL state)
    crate::save_content_index(&snapshot, index_base).unwrap();

    // Load back and verify it matches the snapshot, not the mutated live index
    let content_path = crate::index::content_index_path_for(
        &tmp.path().to_string_lossy(), "cs", index_base
    );
    assert!(content_path.exists(), "saved index file must exist");

    let loaded = crate::load_content_index(
        &tmp.path().to_string_lossy(), "cs", index_base
    ).unwrap();
    assert_eq!(loaded.files.len(), 1, "snapshot must have 1 file (original), not 2 (mutated)");
    assert!(loaded.index.contains_key("original_token"),
        "snapshot must contain original_token");
    assert!(!loaded.index.contains_key("mutated_token"),
        "snapshot must NOT contain mutated_token (added after clone)");
    assert_eq!(loaded.total_tokens, 1, "snapshot total_tokens must be 1 (original)");

    // Verify the live index has the mutation
    let live = content_index.read().unwrap();
    assert_eq!(live.files.len(), 2, "live index must have 2 files after mutation");
    assert!(live.index.contains_key("mutated_token"),
        "live index must contain mutated_token");
}



#[test]
fn test_post_reconcile_checkpoint_writes_meta_after_removal() {
    // End-to-end durability test for Hole #1:
    //   1. Build an index with 2 files on disk.
    //   2. Save it (mimics the previous session's `.meta` baseline).
    //   3. Remove one file from disk (mimics offline-edit between sessions).
    //   4. Run the post-reconcile sequence the way `start_watcher` does:
    //      reconcile (returns add/remove counts) → check
    //      `post_reconcile_checkpoint_needed` → save.
    //   5. Assert `.meta` on disk reflects the new live count (1, not 2)
    //      WITHOUT waiting for the 10-minute `AUTOSAVE_INTERVAL`.
    let (_tmp, dir, index) = make_batch_test_setup();
    let index_base = _tmp.path().join("idx");
    std::fs::create_dir_all(&index_base).unwrap();

    // Save the pre-removal baseline so an old `.meta` exists on disk.
    {
        let idx = index.read().unwrap();
        crate::save_content_index(&idx, &index_base).unwrap();
    }

    // Future-date `created_at` so the surviving b.cs is NOT spuriously
    // flagged as modified by this reconcile (its mtime falls below the
    // future-dated `created_at - 2s` threshold). Without this the test
    // would still pass on the gate (modified contributes via OR) but
    // would no longer cleanly isolate the remove-only case it claims
    // to validate. Same +5s pattern as the periodic-rescan tests above.
    {
        let mut idx = index.write().unwrap();
        idx.created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() + 5;
    }

    let content_path = crate::index::content_index_path_for(
        &dir.to_string_lossy(), "cs", &index_base,
    );
    let meta_path = {
        let mut p = content_path.as_os_str().to_owned();
        p.push(".meta");
        std::path::PathBuf::from(p)
    };
    let meta_before: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&meta_path).unwrap()
    ).unwrap();
    assert_eq!(meta_before["files"], 2, "baseline meta should record 2 files");

    // Simulate offline removal of one file between sessions.
    std::fs::remove_file(dir.join("a.cs")).unwrap();

    // Run the post-reconcile sequence start_watcher uses.
    let dir_str = crate::clean_path(&dir.to_string_lossy());
    let extensions = vec!["cs".to_string()];
    let (added, modified, removed) = crate::mcp::watcher::reconcile_content_index(
        &index, &dir_str, &extensions, false,
    );
    assert_eq!(added, 0, "no files added");
    assert_eq!(modified, 0, "surviving b.cs must not be flagged as modified \
        (future-dated created_at puts threshold above its mtime)");
    assert_eq!(removed, 1, "one file removed offline");
    assert_eq!(index.read().unwrap().live_file_count(), 1,
        "post-reconcile live count should be 1");
    assert!(post_reconcile_checkpoint_needed(added, modified, removed, false),
        "removal must trigger checkpoint");

    periodic_autosave(&index, &None, &index_base);

    // Verify `.meta` on disk now matches the new live count — this is the
    // file the next session loads at startup. Without the post-reconcile
    // save, a forced-kill within AUTOSAVE_INTERVAL would resurrect 2.
    let meta_after: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&meta_path).unwrap()
    ).unwrap();
    assert_eq!(meta_after["files"], 1,
        "post-reconcile checkpoint must rewrite .meta with the new live count");
}

#[test]
fn test_post_reconcile_checkpoint_writes_postings_after_modify_only() {
    // End-to-end durability test for the modify-only case (reviewer-caught
    // MEDIUM, commit-reviewer 2026-04-25 second pass).
    //
    // Scenario: session B starts, reconcile finds an offline-modified file
    // (no add, no remove), rewrites postings in RAM. Session B is force-
    // killed before the next periodic save. Session C must load the new
    // postings from disk, not the pre-modify ones.
    //
    //   1. Build an index with 2 files containing token "alpha".
    //   2. Save it (mimics the previous session's binary index baseline).
    //   3. Bump file mtime so reconcile sees it as modified, then OVERWRITE
    //      one file's content so its postings change (alpha → gamma).
    //   4. Run the post-reconcile sequence: reconcile (returns
    //      `modified=1`) → check `post_reconcile_checkpoint_needed` → save.
    //   5. Reload the index from disk and assert the new token "gamma" is
    //      in the on-disk inverted index for that file.
    //
    // Pre-MEDIUM-fix: gate was `added > 0 || removed > 0 || def_changed`,
    // so a pure-modify reconcile would skip the save and the on-disk
    // index would still serve stale "alpha" postings until the next
    // periodic autosave (up to 10 minutes) or shutdown.
    let (_tmp, dir, index) = make_batch_test_setup();
    let index_base = _tmp.path().join("idx");
    std::fs::create_dir_all(&index_base).unwrap();

    {
        let idx = index.read().unwrap();
        crate::save_content_index(&idx, &index_base).unwrap();
    }

    // Set created_at to now + 5s so reconcile only flags files modified
    // AFTER this baseline (the threshold is `created_at - 2s` whole
    // seconds, so future-dating by +5s puts the threshold ≥ 3s in the
    // future and any pre-existing fixture mtime falls safely below it).
    // Same trick the periodic-rescan tests use to avoid sleep-based
    // timing flakiness on Windows where mtime sub-second precision can
    // straddle a 1-2s sleep window.
    {
        let mut idx = index.write().unwrap();
        idx.created_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() + 5;
    }

    // Sleep past the future-dated threshold. created_at = floor(now)+5,
    // threshold = created_at - 2 = floor(now)+3 (whole seconds). The
    // overwrite below sets mtime ≈ now + sleep; we need
    // floor(now + sleep) > floor(now) + 3, i.e. sleep > 3s + (1 - frac(now)).
    // Worst case frac(now)≈0 → need sleep > 4s. Round to 5s for headroom
    // (reconcile uses strict `>` and FS mtime resolution can be 1s on some
    // filesystems).
    std::thread::sleep(std::time::Duration::from_millis(5000));
    std::fs::write(dir.join("a.cs"), "class Gamma { Telemetry tracer; }").unwrap();

    let dir_str = crate::clean_path(&dir.to_string_lossy());
    let extensions = vec!["cs".to_string()];
    let (added, modified, removed) = crate::mcp::watcher::reconcile_content_index(
        &index, &dir_str, &extensions, false,
    );
    assert_eq!(added, 0, "no files added");
    assert_eq!(modified, 1, "one file modified offline");
    assert_eq!(removed, 0, "no files removed");
    assert!(post_reconcile_checkpoint_needed(added, modified, removed, false),
        "modify-only must trigger checkpoint (MEDIUM fix)");

    periodic_autosave(&index, &None, &index_base);

    // Reload the on-disk index and assert it carries the new postings.
    // This proves the save committed the modify-only delta to disk.
    let content_path = crate::index::content_index_path_for(
        &dir.to_string_lossy(), "cs", &index_base,
    );
    let reloaded: ContentIndex = crate::index::load_content_index_at_path(&content_path)
        .expect("reload on-disk index");
    assert!(reloaded.index.contains_key("gamma"),
        "post-reconcile checkpoint must persist new 'gamma' token to disk \
         (modify-only case — pre-MEDIUM-fix would still serve stale 'alpha')");
    assert!(reloaded.index.contains_key("telemetry"),
        "post-reconcile checkpoint must persist new 'telemetry' token to disk");
}

#[test]
fn test_watcher_extension_scope_discards_queued_old_batch() {
    for (extension, applied) in [("cs", false), ("rs", true)] {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let file = root.join(format!("probe.{extension}"));
        std::fs::write(&file, "scope_marker\n").unwrap();
        let index = Arc::new(RwLock::new(build_watch_index_from(ContentIndex {
            root: crate::clean_path(&root.to_string_lossy()),
            extensions: vec!["rs".into()], ..Default::default()
        })));
        let outcome = process_watcher_batch(
            &index, &None, &mut HashSet::from([file]), &mut HashSet::new(),
            &crate::clean_path(&root.to_string_lossy()), &[extension.to_string()], &[], false,
            &Arc::new(crate::mcp::handlers::utils::TrigramRebuildGate::new()),
        );
        assert!(outcome.healthy);
        assert_eq!(outcome.index_changed, applied);
        let index = index.read().unwrap();
        assert_eq!(index.index.contains_key("scope_marker"), applied);
        assert_eq!(index.live_file_count(), usize::from(applied));
    }
}

#[test]
fn test_watcher_extension_scope_discards_old_reconciliation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let rust_file = root.join("probe.rs");
    std::fs::write(&rust_file, "rust_marker\n").unwrap();
    std::fs::write(root.join("probe.cs"), "csharp_marker\n").unwrap();
    let dir = crate::clean_path(&root.to_string_lossy());
    let index = Arc::new(RwLock::new(build_watch_index_from(ContentIndex {
        root: dir.clone(), extensions: vec!["rs".into()], ..Default::default()
    })));
    assert!(update_content_index(&index, &[], &[rust_file]).ok);
    let stale_extensions = vec!["cs".to_string()];
    let stale = scan_dir_state(&dir, &stale_extensions, false);
    assert_eq!(reconcile_content_index_with_disk_files(&index, stale.ext_matched, 1, &stale_extensions), (0, 0, 0));
    {
        let index = index.read().unwrap();
        assert!(index.index.contains_key("rust_marker"));
        assert!(!index.index.contains_key("csharp_marker"));
    }
    std::fs::write(root.join("fresh.rs"), "fresh_marker\n").unwrap();
    let current_extensions = vec!["rs".to_string()];
    let current = scan_dir_state(&dir, &current_extensions, false);
    let (added, _, _) = reconcile_content_index_with_disk_files(&index, current.ext_matched, 1, &current_extensions);
    assert_eq!(added, 1);
    assert!(index.read().unwrap().index.contains_key("fresh_marker"));
}
