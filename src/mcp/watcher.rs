use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
#[cfg(test)]
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ignore::WalkBuilder;
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tracing::{debug, error, info, warn};

use crate::{canonicalize_or_warn, clean_path, tokenize, ContentIndex, FileIndex, Posting, DEFAULT_MIN_TOKEN_LEN};
use crate::definitions::{self, DefinitionIndex};
pub(crate) use crate::is_inside_git_dir;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Lightweight, lock-free counters describing what the file watcher has
/// observed since startup. Shared via `Arc` between the watcher thread and
/// `xray_info` so operators can diagnose missed events (`notify` is
/// best-effort on every platform — see
/// `docs/bug-reports/bug-2026-04-21-watcher-misses-new-files-both-indexes.md`).
///
/// All fields use `Ordering::Relaxed` because they are pure observability
/// signals — no other data hangs off them.
#[derive(Debug, Default)]
pub struct WatcherStats {
    /// Total `Ok(event)` notifications pulled from the `notify` channel.
    pub events_total: AtomicU64,
    /// Subset of `events_total` where `event.paths` was empty. Some
    /// `notify` backends emit such events (e.g. `EventKind::Create(Any)`
    /// without a path), and they cannot trigger any index invalidation —
    /// a non-zero count here is a strong hint that index drift is caused
    /// by upstream backend behaviour, not by our event-loop logic.
    pub events_empty_paths: AtomicU64,
    /// `Err(notify_error)` notifications pulled from the channel.
    pub events_errors: AtomicU64,
    /// Number of times [`periodic_rescan_once`] detected drift between
    /// the on-disk filesystem state and at least one in-memory index.
    /// Non-zero in production means the `notify` event stream missed
    /// (or never received) a filesystem event — the rescan was the
    /// fail-safe that recovered. Phase 2 of the periodic-rescan rollout.
    pub periodic_rescan_drift_events: AtomicU64,
    /// Total number of [`periodic_rescan_once`] invocations completed.
    /// Useful for sanity-checking the rescan thread is alive when
    /// `periodic_rescan_drift_events` stays at zero.
    pub periodic_rescan_total: AtomicU64,
}

impl WatcherStats {
    pub fn new() -> Self {
        Self::default()
    }
}

pub(crate) fn is_included_by_index_rules(
    canonical_server_dir: &str,
    path: &Path,
    respect_git_exclude: bool,
    include_hidden: bool,
) -> bool {
    let paths = [path.to_path_buf()];
    included_paths_by_index_rules(
        canonical_server_dir,
        &paths,
        respect_git_exclude,
        include_hidden,
    )
    .contains(&crate::path_identity_key(path))
}

pub(crate) fn included_paths_by_index_rules(
    canonical_server_dir: &str,
    paths: &[PathBuf],
    respect_git_exclude: bool,
    include_hidden: bool,
) -> HashSet<PathBuf> {
    if paths.is_empty() {
        return HashSet::new();
    }
    let target_keys: HashSet<PathBuf> = paths.iter()
        .map(|path| crate::path_identity_key(path))
        .collect();
    let mut ancestor_keys = HashSet::new();
    for target in &target_keys {
        for ancestor in target.ancestors() {
            ancestor_keys.insert(ancestor.to_path_buf());
        }
    }

    let mut builder = WalkBuilder::new(canonical_server_dir);
    // Restrict the walk to the union of target ancestor chains.
    builder.filter_entry(move |entry| {
        ancestor_keys.contains(&crate::path_identity_key(entry.path()))
    });
    configure_watcher_walk(&mut builder, respect_git_exclude, include_hidden);
    builder.build().filter_map(Result::ok)
        .map(|entry| crate::path_identity_key(entry.path()))
        .filter(|path| target_keys.contains(path))
        .collect()
}

fn configure_watcher_walk(builder: &mut WalkBuilder, respect_git_exclude: bool, include_hidden: bool) {
    builder.follow_links(true);
    builder.hidden(!include_hidden);
    builder.parents(true);
    builder.ignore(true);
    builder.git_ignore(true);
    builder.git_global(true);
    builder.git_exclude(respect_git_exclude);
}


/// Start a file watcher thread that incrementally updates the in-memory index
/// Returns `true` if the given event kind should invalidate the file-list index.
///
/// MCP-WCH-001: previously this only matched `Create`, `Remove`, `Modify(Name)`,
/// and `Modify(Any)`. notify-rs on Windows (ReadDirectoryChangesW) and on macOS
/// (FSEvents in degraded mode) routinely delivers `Modify(Other)` and
/// `Modify(Metadata)` for newly-created files, which left `file_index_dirty`
/// at `false` and made `xray_fast` miss new files until the 5-min periodic
/// rescan ran. Inverting the predicate to "anything that isn't `Access(_)`"
/// is a safe over-approximation: false positives only cost one cheap rebuild
/// the next time `xray_fast` is called.
pub(crate) fn should_invalidate_file_index(kind: &EventKind) -> bool {
    !matches!(kind, EventKind::Access(_))
}

fn classify_event_paths<F>(
    kind: &EventKind,
    paths: &[PathBuf],
    mut should_track: F,
    dirty_files: &mut HashSet<PathBuf>,
    removed_files: &mut HashSet<PathBuf>,
) -> bool
where
    F: FnMut(&Path) -> bool,
{
    let mut queued = false;
    for (index, path) in paths.iter().enumerate() {
        if !should_track(path) {
            continue;
        }

        let queue_dirty = match kind {
            EventKind::Create(_) => Some(true),
            EventKind::Remove(_) => Some(false),
            EventKind::Modify(notify::event::ModifyKind::Name(
                notify::event::RenameMode::Both,
            )) if paths.len() >= 2 => Some(index > 0),
            EventKind::Modify(notify::event::ModifyKind::Name(
                notify::event::RenameMode::From,
            )) => Some(false),
            EventKind::Modify(notify::event::ModifyKind::Name(
                notify::event::RenameMode::To,
            )) => Some(true),
            EventKind::Modify(notify::event::ModifyKind::Name(_)) => Some(path.exists()),
            EventKind::Modify(_) => Some(true),
            _ => None,
        };

        match queue_dirty {
            Some(true) => {
                removed_files.remove(path);
                dirty_files.insert(path.clone());
                queued = true;
            }
            Some(false) => {
                dirty_files.remove(path);
                removed_files.insert(path.clone());
                queued = true;
            }
            None => {}
        }
    }
    queued
}

/// Outcome of [`wait_for_initial_builds`]. Public to the crate so watcher
/// thread and tests can share the same decision tree.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WaitOutcome {
    /// Both initial builds completed, successfully or otherwise.
    Ready,
    /// `watcher_generation` changed away from `my_generation` — caller
    /// should exit without reconciling.
    GenerationChanged,
}

/// Wait for the initial index build to complete before reconciliation
/// Polls the two initial-build completion flags every `poll` until both
/// are `true` or the generation counter changes.
///
/// Extracted for testability — the watcher thread invokes it with a
/// 50 ms poll / 300 s warning interval. A slow builder must never allow
/// reconciliation against an index that is still awaiting publication.
/// Owner flags (content, definitions) also cover companion builds on workspace switches.
pub(crate) fn wait_for_initial_builds(
    content_terminal: &AtomicBool,
    def_terminal: &AtomicBool,
    build_in_progress: [&AtomicBool; 2],
    watcher_generation: &AtomicU64,
    my_generation: u64,
    poll: Duration,
    warning_interval: Duration,
) -> WaitOutcome {
    let mut last_warning = Instant::now();
    loop {
        if watcher_generation.load(Ordering::Acquire) != my_generation {
            return WaitOutcome::GenerationChanged;
        }
        if content_terminal.load(Ordering::Acquire)
            && def_terminal.load(Ordering::Acquire)
            && build_in_progress.iter().all(|flag| !flag.load(Ordering::Acquire))
        {
            return WaitOutcome::Ready;
        }
        if last_warning.elapsed() >= warning_interval {
            warn!(
                content_terminal = content_terminal.load(Ordering::Acquire),
                def_terminal = def_terminal.load(Ordering::Acquire),
                content_building = build_in_progress[0].load(Ordering::Acquire),
                def_building = build_in_progress[1].load(Ordering::Acquire),
                "Index builds are still running; deferring filesystem reconciliation"
            );
            last_warning = Instant::now();
        }
        std::thread::sleep(poll);
    }
}

/// Record a notify backend error on the shared stats handle.
///
/// Extracted from the `start_watcher` event loop so the error-counter
/// path is unit-testable: an earlier regression left
/// `events_errors.fetch_add` wired to the wrong counter for ~4 hours
/// without any test catching it (see
/// `docs/code-reviews/2026-04-21_audit-3day-hidden-bugs.md` P2 finding).
/// The helper is tiny by design — its value is the assertion that the
/// error arm still bumps `events_errors` and nothing else.
pub(crate) fn record_watcher_event_error(stats: &WatcherStats, err: &notify::Error) {
    stats.events_errors.fetch_add(1, Ordering::Relaxed);
    warn!(error = %err, "File watcher error");
}

fn observe_trigram_event(
    gate: &crate::mcp::handlers::utils::TrigramRebuildGate,
    event: &Event,
    extensions: &[String],
    now: Instant,
) {
    if matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_))
        && event.paths.iter().any(|p| matches_extensions(p, extensions) && !is_inside_git_dir(p))
    {
        *gate.last_content_event.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
    }
}


#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectoryRoot {
    Descendants,
    Inclusive,
}

type DirectoryScopes = HashMap<PathBuf, DirectoryRoot>;

fn add_directory_scope(scopes: &mut DirectoryScopes, path: PathBuf, root: DirectoryRoot) {
    if root == DirectoryRoot::Inclusive {
        scopes.insert(path, root);
    } else {
        scopes.entry(path).or_insert(root);
    }
}

struct DirectoryRetry {
    due: Instant,
    delay: Duration,
    paths: DirectoryScopes,
}

#[derive(Default)]
struct WatcherBatch {
    dirty: HashSet<PathBuf>,
    removed: HashSet<PathBuf>,
    directories: DirectoryScopes,
    directory_retry: Option<DirectoryRetry>,
    started: Option<Instant>,
}

impl WatcherBatch {
    fn is_empty(&self) -> bool {
        self.directory_retry.is_none() && !self.has_ready_work(Instant::now())
    }

    fn has_ready_work(&self, now: Instant) -> bool {
        !self.dirty.is_empty() || !self.removed.is_empty() || !self.directories.is_empty()
            || self.directory_retry_due(now)
    }

    fn directory_retry_due(&self, now: Instant) -> bool {
        self.directory_retry.as_ref().is_some_and(|retry| now >= retry.due)
    }

    fn promote_directory_retry(&mut self) -> Duration {
        if self.directory_retry_due(Instant::now())
            && let Some(retry) = self.directory_retry.take()
        {
            for (path, root) in retry.paths {
                add_directory_scope(&mut self.directories, path, root);
            }
            return (retry.delay * 2).min(Duration::from_secs(30));
        }
        Duration::from_secs(1)
    }

    #[allow(clippy::too_many_arguments)]
    fn receive(
        &mut self,
        event: &Event,
        stats: &WatcherStats,
        file_index_dirty: &AtomicBool,
        def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
        dir: &str,
        content_extensions: &[String],
        definition_extensions: &[String],
        respect_git_exclude: bool,
        scope: &code_xray::IndexMutationScope,
        now: impl FnOnce() -> Instant,
        flush: impl FnOnce(&mut Self) -> bool,
    ) -> Option<bool> {
        const MAX_ACCUMULATE: Duration = Duration::from_secs(3);
        stats.events_total.fetch_add(1, Ordering::Relaxed);
        // An empty-path rescan flag is diagnostic, not an immediate full scan.
        // Missed changes rely on periodic reconciliation when it is enabled.
        if event.paths.is_empty() {
            stats.events_empty_paths.fetch_add(1, Ordering::Relaxed);
            debug!(kind = ?event.kind, "watcher: event with empty paths (cannot invalidate index)");
        } else {
            debug!(kind = ?event.kind, paths_len = event.paths.len(), "watcher: event received");
        }
        if should_invalidate_file_index(&event.kind)
            && event.paths.iter().any(|path| !is_inside_git_dir(path))
        {
            file_index_dirty.store(true, Ordering::Relaxed);
        }

        use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
        let may_name_folder = matches!(event.kind, EventKind::Modify(ModifyKind::Name(_))
            | EventKind::Create(CreateKind::Any | CreateKind::Other));
        let is_folder_event = matches!(event.kind,
            EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder))
            || matches!(event.kind, EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                && event.paths.len() == 2
                && event.paths.iter().any(|path| path.is_dir());
        let mut dirty = HashSet::new();
        let mut removed = HashSet::new();
        let mut queued = classify_event_paths(
            &event.kind, &event.paths,
            |path| !is_folder_event && !is_inside_git_dir(path) && !(may_name_folder && path.is_dir())
                && (matches_extensions(path, content_extensions)
                    || def_index.is_some()
                        && (definitions::is_definition_source(path, definition_extensions)
                            || is_angular_template_path(path))),
            &mut dirty, &mut removed,
        );
        let root = crate::path_identity_key(Path::new(dir));
        for path in &event.paths {
            if is_inside_git_dir(path) || !can_change_directory(&event.kind, path) {
                continue;
            }
            let key = crate::path_identity_key(path);
            if key != root && key.starts_with(&root) {
                add_directory_scope(&mut self.directories, key, DirectoryRoot::Descendants);
                queued = true;
            }
        }
        let relevant_dirty: Vec<_> = dirty.iter().filter(|path| {
            is_definition_update_candidate(path, definition_extensions, def_index)
        }).cloned().collect();
        let relevant_dirty = included_paths_by_index_rules(dir, &relevant_dirty, respect_git_exclude, true);
        let removed_paths: Vec<_> = removed.iter().cloned().collect();
        let (relevant_removed, _) = inspect_definition_batch(def_index, &removed_paths, &[]);
        observe_definition_paths(def_index, relevant_dirty.iter().chain(&relevant_removed), Some(scope), true);
        for path in dirty {
            self.removed.remove(&path);
            self.dirty.insert(path);
        }
        for path in removed {
            self.dirty.remove(&path);
            self.removed.insert(path);
        }
        let now = now();
        if self.directory_retry_due(now) {
            self.started = None;
            return Some(flush(self));
        }
        if queued && self.started.is_none() {
            self.started = Some(now);
        }
        if now.duration_since(self.started?) < MAX_ACCUMULATE {
            return None;
        }
        self.started = None;
        Some(flush(self))
    }
}

fn can_change_directory(kind: &EventKind, path: &Path) -> bool {
    use notify::event::{CreateKind, ModifyKind, RemoveKind};
    match kind {
        // Rename and untyped notifications can name directories that no longer exist.
        EventKind::Create(CreateKind::Folder)
        | EventKind::Modify(ModifyKind::Name(_))
        | EventKind::Remove(RemoveKind::Folder | RemoveKind::Any | RemoveKind::Other) => true,
        EventKind::Create(CreateKind::Any | CreateKind::Other) => !path.is_file(),
        _ => false,
    }
}

pub(crate) fn periodic_rescan_interval(enabled: bool, seconds: u64) -> Option<u64> {
    enabled.then_some(seconds)
}

#[allow(clippy::too_many_arguments)]
pub fn start_watcher(
    index: Arc<RwLock<ContentIndex>>,
    def_index: Option<Arc<RwLock<DefinitionIndex>>>,
    dir: PathBuf,
    content_extensions: Vec<String>,
    definition_extensions: Vec<String>,
    debounce_ms: u64,
    index_base: PathBuf,
    content_terminal: Arc<AtomicBool>,
    def_terminal: Arc<AtomicBool>,
    file_index_dirty: Arc<AtomicBool>,
    watcher_generation: Arc<AtomicU64>,
    my_generation: u64,
    index_epoch: Arc<AtomicU64>,
    stats: Arc<WatcherStats>,
    respect_git_exclude: bool,
    autosave_dirty: Arc<AtomicBool>,
    trigram_build_gate: Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
    build_in_progress: [Arc<AtomicBool>; 2],
) -> notify::Result<()> {
    let (tx, rx) = std::sync::mpsc::channel::<notify::Result<Event>>();

    // Observe before enqueueing: the consumer may be flushing a batch or saving
    // indexes. Only applied content changes below can schedule a rebuild.
    let event_gate = Arc::clone(&trigram_build_gate);
    let event_extensions = content_extensions.clone();
    let generation = Arc::clone(&watcher_generation);
    let mut watcher = RecommendedWatcher::new(move |result: notify::Result<Event>| {
        if let Ok(event) = &result && generation.load(Ordering::Acquire) == my_generation {
            observe_trigram_event(&event_gate, event, &event_extensions, Instant::now());
        }
        if tx.send(result).is_err() {
            debug!("watcher receiver closed");
        }
    }, Config::default())?;
    watcher.watch(&dir, RecursiveMode::Recursive)?;

    let dir_str = clean_path(&dir.to_string_lossy());
    let scope = code_xray::IndexMutationScope::for_worker(
        &dir_str, Arc::clone(&watcher_generation), my_generation,
    );

    info!(dir = %dir_str, debounce_ms, "File watcher started");

    std::thread::spawn(move || {
        let _watcher = watcher; // move watcher into thread to keep it alive

        // Check generation before starting reconciliation
        if watcher_generation.load(Ordering::Acquire) != my_generation {
            info!(my_generation, "Watcher generation changed before reconciliation, exiting");
            return;
        }

        // Keep notify events buffered until neither initial builder can
        // replace the index. Failed/disabled builds are terminal too.
        const READY_POLL: Duration = Duration::from_millis(50);
        const READY_WARNING_INTERVAL: Duration = Duration::from_secs(300);
        let wait_start = Instant::now();
        match wait_for_initial_builds(
            &content_terminal,
            &def_terminal,
            [build_in_progress[0].as_ref(), build_in_progress[1].as_ref()],
            &watcher_generation,
            my_generation,
            READY_POLL,
            READY_WARNING_INTERVAL,
        ) {
            WaitOutcome::Ready => {
                let waited = wait_start.elapsed();
                if waited > READY_POLL {
                    info!(
                        waited_ms = waited.as_millis() as u64,
                        "Watcher waited for initial index build before reconciliation"
                    );
                }
            }
            WaitOutcome::GenerationChanged => {
                info!(my_generation, "Watcher generation changed during startup wait, exiting");
                return;
            }
        }

        // ── Reconciliation: catch files added/modified/removed while server was offline ──
        // Watcher is already listening — events during reconciliation are buffered in rx channel.
        // Non-blocking: MCP requests work on old data during reconciliation.
        // Only the brief write lock in Phase 4 blocks readers.
        //
        // MCP-WCH-006: capture reconciliation deltas so we can checkpoint the
        // new baseline to disk if reconcile actually changed anything. Closes
        // the post-reconcile durability window: PR #208 stopped the in-memory
        // `xray_info` counter from reporting stale post-removal numbers, but
        // the `.meta` on disk is only refreshed every AUTOSAVE_INTERVAL
        // (10 min) by `periodic_autosave`. Without an explicit save here, a
        // forced kill (`Stop-Process -Force`, `cargo install --force`
        // overwriting the binary, OS crash, power loss) within that window
        // resurrects the pre-reconcile state on next start — exactly the
        // ratchet PR #208 fixed at the API layer.
        //
        // We gate the save on ANY content reconcile activity (add/modify/
        // remove) — not just net file-count delta. Three reviewer-caught
        // cases informed this:
        //   1. Pure removal (the original ratchet): `before > after` →
        //      need save so on-disk `files: N` matches RAM.
        //   2. Replace with equal cardinality (delete A.cs + add B.cs):
        //      `before == after` but the file-id allocator and inverted
        //      index diverged → need save (HIGH, commit-reviewer
        //      2026-04-25 first pass).
        //   3. Modify-only (`content_added == 0 && content_removed == 0
        //      && content_modified > 0`): postings purged and rewritten
        //      in-place, `created_at` and `trigram_dirty` updated. Without
        //      saving, force-kill → session C loads stale postings and
        //      serves outdated search results for the modified file
        //      (MEDIUM, commit-reviewer 2026-04-25 second pass).
        //
        // Note on poisoned locks: `reconcile_*` returns (0,0,0) on lock
        // failure, which suppresses the save (no harm: a poisoned content
        // lock will already cause `process_batch` to abort the watcher
        // thread on the next event, and `periodic_autosave` itself also
        // no-ops on read failure).
        let (content_added, content_modified, content_removed) =
            reconcile_content_index_with_scope(&index, &dir_str, &content_extensions, respect_git_exclude, &scope);
        if content_added + content_modified + content_removed > 0 {
            crate::mcp::handlers::schedule_watcher_trigram(&index, &trigram_build_gate);
        }

        let def_changed = if let Some(ref def_idx) = def_index {
            // Non-blocking reconciliation: parse files OUTSIDE the lock, apply INSIDE.
            // def_ready stays true — MCP requests work on old data during parsing.
            let (added, modified, removed) = definitions::reconcile_definition_index_with_scope(
                def_idx, &dir_str, &definition_extensions, respect_git_exclude, None, Some(&scope),
            );
            added + modified + removed > 0
        } else {
            false
        };

        if content_added + content_modified + content_removed > 0 || def_changed {
            index_epoch.fetch_add(1, Ordering::AcqRel);
        }

        let mut batch = WatcherBatch::default();
        let flush_batch = |batch: &mut WatcherBatch| {
            let outcome = flush_watcher_batch(
                &index,
                &def_index,
                batch,
                &dir_str,
                &content_extensions,
                &definition_extensions,
                respect_git_exclude,
                &trigram_build_gate,
                &scope,
            );
            if outcome.index_changed {
                index_epoch.fetch_add(1, Ordering::AcqRel);
            }
            outcome
        };
        let mut last_autosave = std::time::Instant::now();
        // MCP-WCH-007 (PR-B, Hole #2): tracks whether `process_batch` has
        // applied unsaved changes since the last save. When true, the autosave
        // gate `autosave_due()` fires after AUTOSAVE_QUIET_INTERVAL (5 min)
        // instead of waiting up to AUTOSAVE_MAX_INTERVAL (10 min). Bounds
        // force-kill data loss to minutes, not events.
        let mut have_unsaved = false;

        // MCP-WCH-006: post-reconcile checkpoint. Save iff reconcile actually
        // changed something (any add/modify/remove for content, any
        // add/modify/remove for definitions). Skipped on no-op so
        // steady-state startups stay free.
        if post_reconcile_checkpoint_needed(
            content_added, content_modified, content_removed, def_changed,
        ) {
            info!(
                content_added,
                content_modified,
                content_removed,
                def_changed,
                "Post-reconcile checkpoint: persisting new baseline to disk"
            );
            // Best-effort: warn already logged inside on failure. Cold-start
            // path — if save fails we leave `have_unsaved=true` so the next
            // quiet-interval tick in the watcher loop actually retries
            // (without this flag, callers would clear `have_unsaved` and the
            // retry could not happen until AUTOSAVE_MAX_INTERVAL).
            let saved_ok = periodic_autosave_with_scope(&index, &def_index, &index_base, Some(&scope));
            last_autosave = std::time::Instant::now();
            if !saved_ok {
                have_unsaved = true;
            }
        }

        loop {
            match rx.recv_timeout(Duration::from_millis(debounce_ms)) {
                Ok(Ok(event)) => {
                    if let Some(healthy) = batch.receive(
                        &event, &stats, &file_index_dirty, &def_index, &dir_str,
                        &content_extensions, &definition_extensions, respect_git_exclude,
                        &scope, Instant::now, |batch| {
                            let outcome = flush_batch(batch);
                            have_unsaved |= outcome.index_changed;
                            outcome.healthy
                        },
                    ) {
                            if !healthy {
                                error!("RwLock poisoned, watcher thread exiting");
                                break;
                            }
                            // MCP-WCH-004 + MCP-WCH-007: also check autosave
                            // after a forced flush. Under sustained event
                            // load the `Timeout` branch (where autosave
                            // normally fires) may not run for many minutes,
                            // so we'd otherwise lose every incremental update
                            // on crash. With the quiet-interval gate the
                            // first save now lands ~AUTOSAVE_QUIET_INTERVAL
                            // into a sustained burst instead of after the
                            // hard-ceiling AUTOSAVE_MAX_INTERVAL.
                            if autosave_due(have_unsaved || autosave_dirty.load(std::sync::atomic::Ordering::Relaxed), last_autosave.elapsed()) {
                                // MCP-WCH-007: bump `last_autosave` even on
                                // failure so a transient write error doesn't
                                // busy-retry every debounce tick — the next
                                // attempt is throttled to AUTOSAVE_QUIET_INTERVAL.
                                // Only clear `have_unsaved` on success so the
                                // retry actually happens.
                                let had_autosave_dirty = begin_autosave_attempt(&autosave_dirty);
                                let saved_ok = periodic_autosave_with_scope(&index, &def_index, &index_base, Some(&scope));
                                last_autosave = std::time::Instant::now();
                                finish_worker_autosave_attempt(saved_ok, had_autosave_dirty, &autosave_dirty, &mut have_unsaved);
                            }
                        }
                }
                Ok(Err(e)) => {
                    record_watcher_event_error(&stats, &e);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    // Check generation on each timeout (watcher restart)
                    if watcher_generation.load(Ordering::Acquire) != my_generation {
                        info!(dir = %dir_str, my_generation, "Watcher generation changed, exiting");
                        // MCP-WCH-005: drain through the scoped path. A
                        // superseded worker must not touch replacement indexes;
                        // the new worker reconciles changes from disk.
                        if !batch.is_empty() {
                            have_unsaved |= flush_batch(&mut batch).index_changed;
                        }
                        // MCP-WCH-007: thread is about to exit — there is no
                        // "next quiet-interval tick". Persist any unsaved work
                        // (from this final flush or a prior batch that hadn't
                        // hit the 5min mark yet) before we drop the receiver.
                        if have_unsaved || autosave_dirty.load(std::sync::atomic::Ordering::Relaxed) {
                            let _ = periodic_autosave_with_scope(&index, &def_index, &index_base, Some(&scope));
                        }
                        break;
                    }
                    // Debounce window expired — process batch
                    if !batch.has_ready_work(Instant::now()) {
                        // Check periodic autosave (idle-tick path: quiet
                        // interval flushes the tail of a recent burst,
                        // max interval is the unconditional ceiling).
                        if autosave_due(have_unsaved || autosave_dirty.load(std::sync::atomic::Ordering::Relaxed), last_autosave.elapsed()) {
                            let had_autosave_dirty = begin_autosave_attempt(&autosave_dirty);
                            let saved_ok = periodic_autosave_with_scope(&index, &def_index, &index_base, Some(&scope));
                            last_autosave = std::time::Instant::now();
                            finish_worker_autosave_attempt(saved_ok, had_autosave_dirty, &autosave_dirty, &mut have_unsaved);
                        }
                        continue;
                    }
                    let outcome = flush_batch(&mut batch);
                    if !outcome.healthy {
                        error!("RwLock poisoned, watcher thread exiting to avoid infinite error loop");
                        break;
                    }
                    have_unsaved |= outcome.index_changed;
                    batch.started = None;
                    // MCP-WCH-004 + MCP-WCH-007: opportunistic autosave on
                    // every successful batch flush, not only when the
                    // pending sets are empty. Quiet-interval gate makes the
                    // first save land ~AUTOSAVE_QUIET_INTERVAL after the
                    // burst started.
                    if autosave_due(have_unsaved || autosave_dirty.load(std::sync::atomic::Ordering::Relaxed), last_autosave.elapsed()) {
                        let had_autosave_dirty = begin_autosave_attempt(&autosave_dirty);
                        let saved_ok = periodic_autosave_with_scope(&index, &def_index, &index_base, Some(&scope));
                        last_autosave = std::time::Instant::now();
                        finish_worker_autosave_attempt(saved_ok, had_autosave_dirty, &autosave_dirty, &mut have_unsaved);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    info!("Watcher channel disconnected, stopping");
                    // MCP-WCH-005: flush any pending events before exit so we
                    // don't drop incremental updates that the FS already
                    // reported. `process_batch` is best-effort; if the lock
                    // is poisoned we simply give up (same as the live loop).
                    if !batch.is_empty() {
                        have_unsaved |= flush_batch(&mut batch).index_changed;
                    }
                    // MCP-WCH-007: thread is about to exit — see matching
                    // note on the generation-change path. Persist any
                    // unsaved work before the receiver is dropped.
                    if have_unsaved || autosave_dirty.load(std::sync::atomic::Ordering::Relaxed) {
                        let _ = periodic_autosave_with_scope(&index, &def_index, &index_base, Some(&scope));
                    }
                    break;
                }
            }
        }
    });

    Ok(())
}

/// Statistics returned by `reindex_paths_sync` describing the work done.
/// All counts are post-filter (after `--ext` and `.git/` exclusions).
#[derive(Debug, Clone, Default)]
pub(crate) struct ReindexStats {
    /// Number of dirty files that passed filters and were content-indexed.
    pub content_updated: usize,
    /// Number of dirty files that passed filters and were def-indexed (0 if def_index is None).
    pub def_updated: usize,
    /// Definition input paths fully applied by this synchronous attempt.
    pub def_updated_paths: Vec<PathBuf>,
    /// Definition input paths still pending after the bounded retry.
    pub def_pending_paths: Vec<PathBuf>,
    /// Number of dirty files skipped due to filters (`--ext` mismatch or inside `.git/`).
    pub skipped_filtered: usize,
    /// Wall-clock time of the sync reindex in milliseconds.
    pub elapsed_ms: f64,
    /// True iff content index lock was poisoned — caller should report a warning.
    pub content_lock_poisoned: bool,
    /// True iff def index lock was poisoned — caller should report a warning.
    pub def_lock_poisoned: bool,
    /// True when a definition snapshot raced twice and was not applied.
    pub def_update_pending: bool,
    /// Definition generation observed after the synchronous update attempt.
    pub definition_generation: Option<u64>,
    // Sub-timings for lock-contention diagnosis:
    /// Residual time: tokenization, parsing, and filtering.
    pub tokenize_ms: f64,
    /// Time waiting to acquire content index write lock.
    pub content_lock_wait_ms: f64,
    /// Time holding content index write lock (actual update work).
    pub content_update_ms: f64,
    /// Time waiting to acquire definition index write lock.
    pub def_lock_wait_ms: f64,
    /// Time holding definition index write lock (actual update work).
    pub def_update_ms: f64,
}

/// Result of a single `update_content_index` call with lock-wait timing.
struct ContentUpdateResult {
    ok: bool,
    publication_conflict: bool,
    lock_wait_ms: f64,
    update_ms: f64,
    applied_dirty: usize,
    applied_changes: bool,
}

#[allow(clippy::too_many_arguments)]
fn flush_watcher_batch(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    batch: &mut WatcherBatch,
    dir: &str,
    content_extensions: &[String],
    definition_extensions: &[String],
    respect_git_exclude: bool,
    trigram_build_gate: &Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
    scope: &code_xray::IndexMutationScope,
) -> BatchProcessResult {
    let retry_delay = batch.promote_directory_retry();
    let mut outcome = process_watcher_batch_with_scope(
        index, def_index, &mut batch.dirty, &mut batch.removed, dir, content_extensions,
        definition_extensions, respect_git_exclude, trigram_build_gate, scope,
    );
    if outcome.healthy && !batch.directories.is_empty() {
        let (healthy, changed) = reconcile_watcher_directories(
            index, def_index, batch, dir, content_extensions,
            definition_extensions, respect_git_exclude, trigram_build_gate, scope, retry_delay,
        );
        outcome.healthy = healthy;
        outcome.index_changed |= changed;
    }
    outcome
}

fn in_directory_scope(path: &Path, directories: &DirectoryScopes) -> bool {
    directories.get(path) == Some(&DirectoryRoot::Inclusive)
        || path.ancestors().skip(1).any(|parent| directories.contains_key(parent))
}

fn add_walk_retries(
    retry: &mut DirectoryScopes,
    directories: &DirectoryScopes,
    gaps: &definitions::DefinitionWalkGaps,
) {
    for gap in gaps.paths() {
        for (dir, root) in directories {
            if gap.starts_with(dir) {
                add_directory_scope(retry, gap.to_path_buf(), DirectoryRoot::Inclusive);
            } else if dir.starts_with(gap) {
                add_directory_scope(retry, dir.clone(), *root);
            }
        }
    }
}

fn walk_changed_directories(
    dir: &str,
    directories: &DirectoryScopes,
    respect_git_exclude: bool,
    include_hidden: bool,
) -> (HashMap<PathBuf, PathBuf>, definitions::DefinitionWalkGaps) {
    let ancestors: HashSet<PathBuf> = directories.keys()
        .flat_map(|path| path.ancestors().map(Path::to_path_buf))
        .collect();
    let directories = directories.clone();
    let descendants = directories.clone();
    let mut builder = WalkBuilder::new(dir);
    configure_watcher_walk(&mut builder, respect_git_exclude, include_hidden);
    builder.filter_entry(move |entry| {
        let path = crate::path_identity_key(entry.path());
        !is_inside_git_dir(&path) && (ancestors.contains(&path) || in_directory_scope(&path, &directories))
    });
    let mut found = HashMap::new();
    let mut gaps = definitions::DefinitionWalkGaps::default();
    for item in builder.build() {
        match item {
            Ok(entry) => {
                if let Some(error) = entry.error() {
                    debug!(%error, "Watcher directory walk using valid ignore rules");
                }
                if entry.file_type().is_some_and(|kind| kind.is_file()) {
                    let path = crate::path_identity_key(entry.path());
                    if in_directory_scope(&path, &descendants) {
                        found.insert(path, PathBuf::from(clean_path(&entry.path().to_string_lossy())));
                    }
                }
            }
            Err(error) => {
                warn!(%error, "Watcher directory walk incomplete; retaining unresolved paths");
                gaps.record(Path::new(dir), &error);
            }
        }
    }
    (found, gaps)
}

fn directory_file_delta(
    previous: Vec<PathBuf>,
    mut found: HashMap<PathBuf, PathBuf>,
    gaps: &definitions::DefinitionWalkGaps,
    mut accepts: impl FnMut(&Path) -> bool,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    found.retain(|key, path| !gaps.contains(key) && accepts(path));
    let removed = previous.into_iter()
        .filter(|path| !gaps.contains(path) && !found.contains_key(path))
        .collect();
    (removed, found.into_values().collect())
}

#[allow(clippy::too_many_arguments)]
fn reconcile_watcher_directories(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    batch: &mut WatcherBatch,
    dir: &str,
    content_extensions: &[String],
    definition_extensions: &[String],
    respect_git_exclude: bool,
    trigram_build_gate: &Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
    scope: &code_xray::IndexMutationScope,
    retry_delay: Duration,
) -> (bool, bool) {
    let directories = &mut batch.directories;
    let (content_generation, previous_content) = match index.read() {
        Ok(index) => {
            if !scope.matches(&index.root) || index.extensions != content_extensions {
                directories.clear();
                return (true, false);
            }
            let previous: Vec<_> = if let Some(paths) = &index.path_to_id {
                paths.keys().filter(|path| in_directory_scope(path, directories)).cloned().collect()
            } else {
                index.files.iter().filter(|path| !path.is_empty())
                    .map(|path| crate::path_identity_key(Path::new(path)))
                    .filter(|path| in_directory_scope(path, directories))
                    .collect()
            };
            (index.publication_generation, previous)
        }
        Err(error) => {
            error!(%error, "Failed to read content paths for watcher directory reconciliation");
            return (false, false);
        }
    };
    let definition_snapshot = if let Some(def_index) = def_index {
        match def_index.read() {
            Ok(index) if scope.matches(&index.root) => {
                let outstanding = index.freshness.outstanding();
                let previous = index.path_to_id.keys().chain(index.pending_definition_inputs.keys())
                    .chain(outstanding.keys())
                    .filter(|path| in_directory_scope(path, directories)).cloned()
                    .chain(index.template_owners.keys().map(|path| crate::path_identity_key(Path::new(path)))
                        .filter(|path| in_directory_scope(path, directories)))
                    .collect::<HashSet<_>>().into_iter().collect::<Vec<_>>();
                Some(((index.definition_generation, Arc::clone(&index.freshness)), previous))
            }
            Ok(_) => None,
            Err(error) => {
                error!(%error, "Failed to read definition paths for watcher directory reconciliation");
                return (false, false);
            }
        }
    } else {
        None
    };

    // Drop ambiguous file notifications once neither index has descendants and
    // none of the paths can hold a directory.
    if previous_content.is_empty()
        && definition_snapshot.as_ref().is_none_or(|(_, previous)| previous.is_empty())
        && directories.iter().all(|(path, root)| match std::fs::symlink_metadata(path) {
            Ok(metadata) => *root == DirectoryRoot::Descendants
                && !metadata.is_dir() && !metadata.file_type().is_symlink(),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        })
    {
        directories.clear();
        return (true, false);
    }

    let (found, gaps) = walk_changed_directories(dir, directories, respect_git_exclude, false);
    let (removed, dirty) = directory_file_delta(previous_content, found, &gaps,
        |path| matches_extensions(path, content_extensions));
    let mut retry = DirectoryScopes::new();
    add_walk_retries(&mut retry, directories, &gaps);
    let mut changed = false;
    if !removed.is_empty() || !dirty.is_empty() {
        let content = update_content_index_guarded(
            index, &removed, &dirty, Some(content_extensions), Some(scope), Some(content_generation),
        );
        if !content.ok || content.publication_conflict {
            return (content.ok, false);
        }
        if content.applied_changes {
            crate::mcp::handlers::schedule_watcher_trigram(index, trigram_build_gate);
            changed = true;
        }
    }

    if let Some((expected_definition, previous)) = definition_snapshot {
        let (found, gaps) = walk_changed_directories(dir, directories, respect_git_exclude, true);
        let (removed, dirty) = directory_file_delta(previous, found, &gaps,
            |path| is_definition_update_candidate(path, definition_extensions, def_index));
        add_walk_retries(&mut retry, directories, &gaps);
        let definition = update_definition_index_guarded(
            def_index, &removed, &dirty, Some(scope), Some(&expected_definition),
        );
        changed |= definition.applied_changes;
        batch.dirty.extend(definition.retry_dirty_paths);
        // A retried removal must be rediscovered: a directory may have moved
        // back while this batch was being prepared.
        if !definition.ok || !definition.retry_removed_paths.is_empty() {
            return (definition.ok, changed);
        }
    }
    directories.clear();
    if !retry.is_empty() {
        let pending = batch.directory_retry.get_or_insert_with(|| DirectoryRetry {
            due: Instant::now() + retry_delay,
            delay: retry_delay,
            paths: DirectoryScopes::new(),
        });
        for (path, root) in retry {
            add_directory_scope(&mut pending.paths, path, root);
        }
    }
    (true, changed)
}

/// Result of a single `update_definition_index` call with lock-wait timing.
struct DefUpdateResult {
    ok: bool,
    lock_wait_ms: f64,
    update_ms: f64,
    applied_dirty: usize,
    applied_changes: bool,
    applied_paths: Vec<PathBuf>,
    retry_dirty_paths: Vec<PathBuf>,
    retry_removed_paths: Vec<PathBuf>,
}

impl DefUpdateResult {
    fn unchanged() -> Self {
        Self {
            ok: true, lock_wait_ms: 0.0, update_ms: 0.0, applied_dirty: 0,
            applied_changes: false, applied_paths: Vec::new(),
            retry_dirty_paths: Vec::new(), retry_removed_paths: Vec::new(),
        }
    }
}

struct BatchProcessResult {
    healthy: bool,
    index_changed: bool,
    retry_dirty_paths: Vec<PathBuf>,
    retry_removed_paths: Vec<PathBuf>,
}

/// Synchronously reindex a small set of paths (typically 1–20 files), bypassing
/// the FS watcher debounce window. Used by `xray_edit` to ensure subsequent
/// `xray_grep`/`xray_definitions` queries see the new content immediately.
///
/// Applies the SAME filters as the watcher (`matches_extensions`, `is_inside_git_dir`)
/// for symmetry — files outside `--ext` or inside `.git/` are skipped (counted in
/// `skipped_filtered`).
///
/// Reuses the watcher's non-blocking implementation (`update_content_index` +
/// `update_definition_index`): tokenize/parse OUTSIDE the lock, apply INSIDE.
/// Write-lock window is < 1 ms per file.
///
/// Concurrent duplicate updates are idempotent: purge IDs are resolved under
/// the write lock, so a watcher replay cannot append a second posting set.
#[cfg(test)]
pub(crate) fn reindex_paths_sync(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    dirty: &[PathBuf],
    removed: &[PathBuf],
    extensions: &[String],
) -> ReindexStats {
    reindex_paths_sync_scoped(index, def_index, dirty, dirty, removed, extensions)
}


pub(crate) fn reindex_paths_sync_scoped(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    content_dirty: &[PathBuf],
    definition_dirty: &[PathBuf],
    removed: &[PathBuf],
    extensions: &[String],
) -> ReindexStats {
    let start = std::time::Instant::now();
    let mut stats = ReindexStats::default();

    // Apply the SAME filters as the watcher event loop ([watcher.rs:91-103]):
    //   1. Skip paths inside .git/ (git operations generate massive event floods).
    //   2. Skip paths whose extension is not in `--ext`.
    let mut skipped_paths = HashSet::new();
    let mut clean_paths = |paths: &[PathBuf], allow_angular_templates: bool| -> Vec<PathBuf> {
        paths.iter().filter_map(|path| {
            let extension_matches = matches_extensions(path, extensions)
                || allow_angular_templates && (is_angular_template_path(path)
                    || definitions::typescript_modules::is_typescript_config(path));
            if is_inside_git_dir(path) || !extension_matches {
                skipped_paths.insert(crate::path_identity_key(path));
                None
            } else {
                Some(PathBuf::from(clean_path(&path.to_string_lossy())))
            }
        }).collect()
    };
    let content_dirty_clean = clean_paths(content_dirty, false);
    let definition_dirty_clean = clean_paths(definition_dirty, true);
    let removed_clean = clean_paths(removed, true);
    stats.skipped_filtered = skipped_paths.len();

    if content_dirty_clean.is_empty()
        && definition_dirty_clean.is_empty()
        && removed_clean.is_empty()
    {
        stats.elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        return stats;
    }

    // Apply via the same non-blocking helpers used by the watcher.
    let (definition_removals, _) = inspect_definition_batch(def_index, &removed_clean, &[]);
    observe_definition_paths(def_index, definition_dirty_clean.iter().chain(&definition_removals), None, false);
    let content_result = update_content_index(index, &removed_clean, &content_dirty_clean);
    if !content_result.ok {
        stats.content_lock_poisoned = true;
    } else {
        stats.content_updated = content_result.applied_dirty;
    }
    stats.content_lock_wait_ms = content_result.lock_wait_ms;
    stats.content_update_ms = content_result.update_ms;

    let mut def_result =
        update_definition_index(def_index, &removed_clean, &definition_dirty_clean);
    let mut def_lock_wait_ms = def_result.lock_wait_ms;
    let mut def_update_ms = def_result.update_ms;
    if def_result.ok
        && (!def_result.retry_dirty_paths.is_empty()
            || !def_result.retry_removed_paths.is_empty())
    {
        let retry_removed_paths = def_result.retry_removed_paths.clone();
        let retry_dirty_paths = def_result.retry_dirty_paths.clone();
        let retry_result = update_definition_index(
            def_index,
            &retry_removed_paths,
            &retry_dirty_paths,
        );
        def_lock_wait_ms += retry_result.lock_wait_ms;
        def_update_ms += retry_result.update_ms;
        def_result = merge_definition_retry_result(def_result, retry_result);
    }
    if !def_result.ok {
        stats.def_lock_poisoned = true;
    } else if def_index.is_some() {
        stats.def_updated = def_result.applied_dirty;
        stats.def_updated_paths = def_result.applied_paths.clone();
        stats.def_pending_paths = def_result.retry_dirty_paths.clone();
        stats
            .def_pending_paths
            .extend(def_result.retry_removed_paths.iter().cloned());
        stats.def_pending_paths.sort_unstable();
        stats.def_pending_paths.dedup();
        stats.def_update_pending = !stats.def_pending_paths.is_empty();
    }
    if stats.def_update_pending {
        warn!(
            dirty = def_result.retry_dirty_paths.len(),
            removed = def_result.retry_removed_paths.len(),
            "Definition sync reindex still raced after one retry"
        );
    }
    stats.def_lock_wait_ms = def_lock_wait_ms;
    stats.def_update_ms = def_update_ms;
    stats.definition_generation = def_index.as_ref().and_then(|index| {
        index.read().ok().map(|index| index.definition_generation)
    });

    stats.elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    stats.tokenize_ms = stats.elapsed_ms
        - stats.content_lock_wait_ms - stats.content_update_ms
        - stats.def_lock_wait_ms - stats.def_update_ms;

    info!(
        content_updated = stats.content_updated,
        def_updated = stats.def_updated,
        def_update_pending = stats.def_update_pending,
        definition_generation = ?stats.definition_generation,
        elapsed_ms = format_args!("{:.1}", stats.elapsed_ms),
        tokenize_ms = format_args!("{:.1}", stats.tokenize_ms),
        content_lock_wait_ms = format_args!("{:.1}", stats.content_lock_wait_ms),
        content_update_ms = format_args!("{:.1}", stats.content_update_ms),
        def_lock_wait_ms = format_args!("{:.1}", stats.def_lock_wait_ms),
        def_update_ms = format_args!("{:.1}", stats.def_update_ms),
        "[reindex-trace] reindex_paths_sync complete"
    );

    stats
}

/// Process a batch of dirty (modified/created) and removed files by updating
/// the content index and definition index.
///
/// This is the core incremental update logic, extracted from the watcher event
/// loop to enable isolated unit testing.
///
/// Uses `batch_purge_files` for O(total_postings) instead of O(N × total_postings)
/// when many files change at once (e.g., git pull with 300+ files).
///
/// Returns `false` if a poisoned RwLock is detected, signaling the caller to exit.
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn process_watcher_batch(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    dirty_files: &mut HashSet<PathBuf>,
    removed_files: &mut HashSet<PathBuf>,
    canonical_server_dir: &str,
    content_extensions: &[String],
    definition_extensions: &[String],
    respect_git_exclude: bool,
    trigram_build_gate: &Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
) -> BatchProcessResult {
    process_watcher_batch_with_scope(
        index, def_index, dirty_files, removed_files, canonical_server_dir,
        content_extensions, definition_extensions, respect_git_exclude, trigram_build_gate,
        &code_xray::IndexMutationScope::for_root(canonical_server_dir),
    )
}

#[allow(clippy::too_many_arguments)]
fn process_watcher_batch_with_scope(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    dirty_files: &mut HashSet<PathBuf>,
    removed_files: &mut HashSet<PathBuf>,
    canonical_server_dir: &str,
    content_extensions: &[String],
    definition_extensions: &[String],
    respect_git_exclude: bool,
    trigram_build_gate: &Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
    scope: &code_xray::IndexMutationScope,
) -> BatchProcessResult {
    let dirty_paths: Vec<PathBuf> = dirty_files.drain().collect();
    let content_candidates: Vec<PathBuf> = dirty_paths.iter()
        .filter(|path| matches_extensions(path, content_extensions))
        .cloned()
        .collect();
    let definition_candidates: Vec<PathBuf> = if def_index.is_some() {
        dirty_paths
            .iter()
            .filter(|path| {
                is_definition_update_candidate(path, definition_extensions, def_index)
            })
            .cloned()
            .collect()
    } else {
        Vec::new()
    };

    let mut content_dirty_files = included_paths_by_index_rules(
        canonical_server_dir,
        &content_candidates,
        respect_git_exclude,
        false,
    );
    let mut definition_dirty_files = included_paths_by_index_rules(
        canonical_server_dir,
        &definition_candidates,
        respect_git_exclude,
        true,
    );

    let outcome = process_batch_with_scope(
        index,
        def_index,
        &mut content_dirty_files,
        &mut definition_dirty_files,
        removed_files,
        trigram_build_gate,
        Some(content_extensions),
        Some(scope),
    );
    dirty_files.extend(outcome.retry_dirty_paths.iter().cloned());
    removed_files.extend(outcome.retry_removed_paths.iter().cloned());
    outcome
}


#[cfg(test)]
pub(crate) fn process_batch(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    dirty_files: &mut HashSet<PathBuf>,
    removed_files: &mut HashSet<PathBuf>,
    trigram_build_gate: &Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
) -> bool {
    let mut definition_dirty_files = dirty_files.clone();
    process_batch_scoped(
        index,
        def_index,
        dirty_files,
        &mut definition_dirty_files,
        removed_files,
        trigram_build_gate,
        None,
    ).healthy
}


#[cfg(test)]
fn process_batch_scoped(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    content_dirty_files: &mut HashSet<PathBuf>,
    definition_dirty_files: &mut HashSet<PathBuf>,
    removed_files: &mut HashSet<PathBuf>,
    trigram_build_gate: &Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
    expected_extensions: Option<&[String]>,
) -> BatchProcessResult {
    process_batch_with_scope(
        index, def_index, content_dirty_files, definition_dirty_files, removed_files,
        trigram_build_gate, expected_extensions, None,
    )
}

#[allow(clippy::too_many_arguments)]
fn process_batch_with_scope(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    content_dirty_files: &mut HashSet<PathBuf>,
    definition_dirty_files: &mut HashSet<PathBuf>,
    removed_files: &mut HashSet<PathBuf>,
    trigram_build_gate: &Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
    expected_extensions: Option<&[String]>,
    scope: Option<&code_xray::IndexMutationScope>,
) -> BatchProcessResult {
    let content_update_count = content_dirty_files.len();
    let definition_update_count = definition_dirty_files.len();
    let remove_count = removed_files.len();

    let removed_clean: Vec<PathBuf> = removed_files.drain()
        .map(|path| PathBuf::from(clean_path(&path.to_string_lossy())))
        .collect();
    let content_dirty_clean: Vec<PathBuf> = content_dirty_files.drain()
        .map(|path| PathBuf::from(clean_path(&path.to_string_lossy())))
        .collect();
    let definition_dirty_clean: Vec<PathBuf> = definition_dirty_files.drain()
        .map(|path| PathBuf::from(clean_path(&path.to_string_lossy())))
        .collect();

    // MINOR-10: drain-before-apply is intentional and MUST stay in this order.
    //
    // SAFETY: we `drain()` the input `HashSet`s into owned `Vec`s BEFORE calling
    // `update_content_index` / `update_definition_index`. Rationale:
    //   * Both `update_*` helpers may return `false` on a poisoned lock; the
    //     caller of `process_batch` must NOT see the same file event again
    //     in the next batch — draining ensures the pending sets are empty
    //     even on early return.
    //   * Applying an index update is the side-effect the watcher performs
    //     "at most once" per debounced batch. After partial work, the FS
    //     watcher/rescan is the authoritative retry source.
    //   * Path normalization (`clean_path`) happens once per path here
    //     instead of inside every hot loop in the `update_*` helpers.

    let batch_start = std::time::Instant::now();

    let (definition_removals, _) = inspect_definition_batch(def_index, &removed_clean, &[]);
    observe_definition_paths(def_index, definition_dirty_clean.iter().chain(&definition_removals), scope, false);
    // Update content index using batch_purge for O(total_postings) instead of O(N × total_postings)
    let content_result = update_content_index_with_scope(index, &removed_clean, &content_dirty_clean, expected_extensions, scope);
    if !content_result.ok {
        return BatchProcessResult {
            healthy: false,
            index_changed: false,
            retry_dirty_paths: Vec::new(),
            retry_removed_paths: Vec::new(),
        };
    }
    if content_result.applied_changes {
        crate::mcp::handlers::schedule_watcher_trigram(index, trigram_build_gate);
    }

    // Update definition index (if available)
    let definition_result =
        update_definition_index_with_scope(def_index, &removed_clean, &definition_dirty_clean, scope);
    if !definition_result.ok {
        return BatchProcessResult {
            healthy: false,
            index_changed: content_result.applied_changes,
            retry_dirty_paths: Vec::new(),
            retry_removed_paths: Vec::new(),
        };
    }

    let elapsed_ms = batch_start.elapsed().as_secs_f64() * 1000.0;
    info!(
        content_updated = content_update_count,
        definitions_updated = definition_update_count,
        removed = remove_count,
        elapsed_ms = format_args!("{:.1}", elapsed_ms),
        "Incremental index update complete"
    );
    BatchProcessResult {
        healthy: true,
        index_changed: content_result.applied_changes || definition_result.applied_changes,
        retry_dirty_paths: definition_result.retry_dirty_paths,
        retry_removed_paths: definition_result.retry_removed_paths,
    }
}

#[cfg(test)]
struct ContentUpdateBeforeWriteHook {
    path: PathBuf,
    parties: usize,
    arrived: Mutex<usize>,
    ready: Condvar,
}

#[cfg(test)]
impl ContentUpdateBeforeWriteHook {
    fn new(path: &Path, parties: usize) -> Self {
        Self {
            path: content_path_key(path),
            parties,
            arrived: Mutex::new(0),
            ready: Condvar::new(),
        }
    }

    fn wait(&self) {
        let mut arrived = self.arrived.lock().unwrap();
        *arrived += 1;
        if *arrived >= self.parties {
            self.ready.notify_all();
            return;
        }
        let (arrived, timeout) = self.ready.wait_timeout_while(
            arrived,
            Duration::from_secs(5),
            |arrived| *arrived < self.parties,
        ).unwrap();
        drop(arrived);
        assert!(!timeout.timed_out(), "content update rendezvous timed out");
    }
}

#[cfg(test)]
static CONTENT_UPDATE_BEFORE_WRITE_HOOK: Mutex<Option<Arc<ContentUpdateBeforeWriteHook>>> =
    Mutex::new(None);

#[cfg(test)]
fn set_content_update_before_write_hook(hook: Option<Arc<ContentUpdateBeforeWriteHook>>) {
    *CONTENT_UPDATE_BEFORE_WRITE_HOOK.lock().unwrap() = hook;
}

#[cfg(test)]
fn wait_at_content_update_before_write_hook(tokenized_paths: &HashSet<PathBuf>) {
    let hook = CONTENT_UPDATE_BEFORE_WRITE_HOOK.lock().unwrap()
        .as_ref()
        .filter(|hook| tokenized_paths.contains(&hook.path))
        .map(Arc::clone);
    if let Some(hook) = hook {
        hook.wait();
    }
}

#[cfg(test)]
pub(crate) struct DefinitionUpdateBeforeWriteHook {
    path: PathBuf,
    parties_per_round: Vec<usize>,
    on_release: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    state: Mutex<(usize, usize)>,
    ready: Condvar,
}

#[cfg(test)]
impl DefinitionUpdateBeforeWriteHook {
    fn new(path: &Path, parties_per_round: Vec<usize>) -> Self {
        Self {
            path: content_path_key(path),
            parties_per_round,
            on_release: None,
            state: Mutex::new((0, 0)),
            ready: Condvar::new(),
        }
    }

    pub(crate) fn with_action(
        path: &Path,
        parties_per_round: Vec<usize>,
        on_release: Arc<dyn Fn(usize) + Send + Sync>,
    ) -> Self {
        Self {
            path: content_path_key(path),
            parties_per_round,
            on_release: Some(on_release),
            state: Mutex::new((0, 0)),
            ready: Condvar::new(),
        }
    }

    fn wait(&self) {
        let mut state = self.state.lock().unwrap();
        let round = state.0;
        let Some(&parties) = self.parties_per_round.get(round) else {
            return;
        };
        state.1 += 1;
        if state.1 >= parties {
            if let Some(on_release) = &self.on_release {
                on_release(round);
            }
            state.0 += 1;
            state.1 = 0;
            self.ready.notify_all();
            return;
        }
        let (state, timeout) = self
            .ready
            .wait_timeout_while(state, Duration::from_secs(5), |state| state.0 == round)
            .unwrap();
        drop(state);
        assert!(!timeout.timed_out(), "definition update rendezvous timed out");
    }
}

#[cfg(test)]
static DEFINITION_UPDATE_BEFORE_WRITE_HOOKS: std::sync::LazyLock<
    Mutex<HashMap<PathBuf, Arc<DefinitionUpdateBeforeWriteHook>>>,
> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(test)]
pub(crate) fn install_definition_update_before_write_hook(
    hook: Arc<DefinitionUpdateBeforeWriteHook>,
) {
    DEFINITION_UPDATE_BEFORE_WRITE_HOOKS
        .lock()
        .unwrap()
        .insert(hook.path.clone(), hook);
}

#[cfg(test)]
pub(crate) fn remove_definition_update_before_write_hook(path: &Path) {
    DEFINITION_UPDATE_BEFORE_WRITE_HOOKS
        .lock()
        .unwrap()
        .remove(&content_path_key(path));
}

#[cfg(test)]
fn wait_at_definition_update_before_write_hook(paths: &[PathBuf]) {
    let hooks = DEFINITION_UPDATE_BEFORE_WRITE_HOOKS.lock().unwrap();
    let hook = paths
        .iter()
        .find_map(|path| hooks.get(&content_path_key(path)).map(Arc::clone));
    drop(hooks);
    if let Some(hook) = hook {
        hook.wait();
    }
}

/// Update the content index: purge stale postings, remove deleted files,
/// re-tokenize modified/new files, and shrink oversized collections.
///
/// **Non-blocking:** Tokenizes all dirty files OUTSIDE the lock (Phase 1),
/// then resolves current purge IDs and applies under WRITE lock (Phase 2).
/// Steady-state write-lock work is proportional to affected postings and batch paths.
///
/// Returns `ok=false` if the RwLock is poisoned, signaling the caller to stop.
fn update_content_index(
    index: &Arc<RwLock<ContentIndex>>,
    removed_clean: &[PathBuf],
    dirty_clean: &[PathBuf],
) -> ContentUpdateResult {
    update_content_index_scoped(index, removed_clean, dirty_clean, None)
}

fn update_content_index_scoped(
    index: &Arc<RwLock<ContentIndex>>,
    removed_clean: &[PathBuf],
    dirty_clean: &[PathBuf],
    expected_extensions: Option<&[String]>,
) -> ContentUpdateResult {
    update_content_index_with_scope(index, removed_clean, dirty_clean, expected_extensions, None)
}

fn update_content_index_with_scope(
    index: &Arc<RwLock<ContentIndex>>,
    removed_clean: &[PathBuf],
    dirty_clean: &[PathBuf],
    expected_extensions: Option<&[String]>,
    scope: Option<&code_xray::IndexMutationScope>,
) -> ContentUpdateResult {
    update_content_index_guarded(index, removed_clean, dirty_clean, expected_extensions, scope, None)
}

fn update_content_index_guarded(
    index: &Arc<RwLock<ContentIndex>>,
    removed_clean: &[PathBuf],
    dirty_clean: &[PathBuf],
    expected_extensions: Option<&[String]>,
    scope: Option<&code_xray::IndexMutationScope>,
    expected_publication: Option<u64>,
) -> ContentUpdateResult {
    // ── Phase 1: Tokenize all dirty files OUTSIDE the lock (~5ms × N) ──
    // During this phase, MCP requests work normally on the current index data.
    let mut unique_dirty_paths = HashSet::new();
    let tokenized: Vec<TokenizedFileResult> = dirty_clean.iter()
        .filter(|path| unique_dirty_paths.insert(content_path_key(path)))
        .filter_map(|path| tokenize_file_standalone(path))
        .collect();
    let tokenized_paths: HashSet<PathBuf> = tokenized.iter()
        .map(|result| content_path_key(&result.path))
        .collect();
    // Only successfully tokenized dirty files are safe to purge. If a dirty
    // file becomes temporarily unreadable between the fs event and tokenization,
    // dropping its old postings would make search lose a still-known file and
    // break total_tokens == sum(file_token_counts). The watcher/rescan can retry
    // on a later event; until then the old index entry is safer than deletion.
    let removed_keys: HashSet<PathBuf> = removed_clean.iter()
        .map(|path| content_path_key(path))
        .collect();
    // This drives sync-reindex response booleans and autosave scheduling. It is
    // deliberately the number of dirty files actually tokenized, not the number
    // of dirty paths requested.
    let applied_dirty_count = tokenized.len();

    #[cfg(test)]
    wait_at_content_update_before_write_hook(&tokenized_paths);
    #[cfg(test)]
    if scope.is_some() {
        wait_at_definition_update_before_write_hook(dirty_clean);
    }

    // ── Phase 2: Apply under WRITE LOCK (targeted purge + ~0.1ms × N insert) ──
    let write_wait_start = std::time::Instant::now();
    match index.write() {
        Ok(mut idx) => {
            let lock_wait_ms = write_wait_start.elapsed().as_secs_f64() * 1000.0;
            let update_start = std::time::Instant::now();
            let idx = &mut *idx;
            if expected_extensions.is_some_and(|extensions| idx.extensions != extensions)
                || scope.is_some_and(|scope| !scope.matches(&idx.root)) {
                debug!("Discarding watcher content batch after extension scope changed");
                return ContentUpdateResult {
                    ok: true, publication_conflict: false, lock_wait_ms, update_ms: 0.0,
                    applied_dirty: 0, applied_changes: false,
                };
            }
            if expected_publication.is_some_and(|generation| generation != idx.publication_generation) {
                debug!("Deferring watcher directory content update after concurrent publication");
                return ContentUpdateResult {
                    ok: true, publication_conflict: true, lock_wait_ms, update_ms: 0.0,
                    applied_dirty: 0, applied_changes: false,
                };
            }
            if idx.path_to_id.is_none() {
                ensure_path_to_id(idx);
            }
            // Re-resolve IDs after waiting: a concurrent update may have inserted the path.
            let mut purge_ids = HashSet::new();
            if let Some(ref p2id) = idx.path_to_id {
                for path_key in &removed_keys {
                    if let Some(fid) = content_file_id(p2id, path_key) {
                        purge_ids.insert(fid);
                    }
                }
                for path in &tokenized_paths {
                    if let Some(fid) = content_file_id(p2id, path) {
                        purge_ids.insert(fid);
                    }
                }
            }
            if !idx.file_tokens_authoritative {
                idx.file_tokens.clear();
            }
            if idx.file_tokens_authoritative && idx.file_tokens.is_empty() {
                // Disk-loaded indexes do not persist `file_tokens`. Rebuild at
                // the first mutable watch update instead of on every read-only
                // CLI load, so `xray grep` never pays reverse-map memory/cpu.
                idx.rebuild_file_tokens();
            }
            let previous_vocab_len = idx.index.len();
            let mut touched_tokens = Vec::new();

            // Batch purge: touch only stale files' token posting lists when
            // `file_tokens` is available. This is the hot path this change is
            // protecting: a one-file edit should scale with tokens in that file,
            // not with every posting in a monorepo-sized inverted index.
            let purge_start = std::time::Instant::now();
            if !purge_ids.is_empty() {
                // Counts are adjusted only for files we are actually purging:
                // deleted files and dirty files with a successful replacement
                // tokenization. Failed dirty tokenizations keep their old count
                // and old postings until a later successful update.
                for &fid in &purge_ids {
                    let old_count = if (fid as usize) < idx.file_token_counts.len() {
                        idx.file_token_counts[fid as usize] as u64
                    } else {
                        0u64
                    };
                    idx.total_tokens = idx.total_tokens.saturating_sub(old_count);
                }
                touched_tokens = batch_purge_files(
                    &mut idx.index,
                    &mut idx.file_tokens,
                    &idx.file_token_counts,
                    &purge_ids,
                );
            }
            let purge_ms = purge_start.elapsed().as_secs_f64() * 1000.0;

            // Process removed files: update path_to_id, zero token counts,
            // tombstone the files[] slot. We never reuse file_id, so the slot
            // stays in the Vec as an empty string — it’s no longer counted as
            // a live file (see ContentIndex::live_file_count) but file_id
            // assignments remain stable.
            for path_key in &removed_keys {
                let file_id = idx.path_to_id.as_ref()
                    .and_then(|p2id| content_file_id(p2id, path_key));
                if let Some(fid) = file_id {
                    if (fid as usize) < idx.file_token_counts.len() {
                        idx.file_token_counts[fid as usize] = 0;
                    }
                    if (fid as usize) < idx.files.len() {
                        idx.files[fid as usize].clear();
                    }
                    if let Some(ref mut p2id) = idx.path_to_id {
                        p2id.remove(path_key);
                    }
                }
            }

            let applied_changes = !purge_ids.is_empty() || !tokenized.is_empty();

            // Apply pre-tokenized results after purge. New files get a fresh
            // file_id; existing dirty files reuse the same file_id whose old
            // postings were removed above.
            let insert_start = std::time::Instant::now();
            let maintain_file_tokens = idx.file_tokens_authoritative;
            for result in tokenized {
                touched_tokens.extend(apply_tokenized_file(idx, result, maintain_file_tokens));
            }
            let insert_ms = insert_start.elapsed().as_secs_f64() * 1000.0;

            if applied_changes {
                idx.publication_generation = idx.publication_generation.wrapping_add(1);
                // A targeted batch cannot certify the whole index: another path
                // may still need a retry. Only reconciliation can
                // advance the persisted content watermark.
                update_trigram_membership(idx, previous_vocab_len, &touched_tokens);
            }

            // Conditionally shrink collections after retain() to release excess capacity.
            shrink_if_oversized_targeted(idx, &touched_tokens);

            let update_ms = update_start.elapsed().as_secs_f64() * 1000.0;
            if update_ms > 100.0 {
                info!(
                    purge_ms = format_args!("{:.1}", purge_ms),
                    insert_ms = format_args!("{:.1}", insert_ms),
                    update_ms = format_args!("{:.1}", update_ms),
                    purge_ids = purge_ids.len(),
                    dirty_files = dirty_clean.len(),
                    "[reindex-trace] update_content_index write lock breakdown"
                );
            }
            ContentUpdateResult {
                ok: true,
                publication_conflict: false,
                lock_wait_ms,
                update_ms,
                applied_dirty: applied_dirty_count,
                applied_changes,
            }
        }
        Err(e) => {
            error!(error = %e, "Failed to acquire content index write lock (poisoned)");
            ContentUpdateResult {
                ok: false,
                publication_conflict: false,
                lock_wait_ms: 0.0,
                update_ms: 0.0,
                applied_dirty: 0,
                applied_changes: false,
            }
        }
    }
}

/// Update the definition index: remove deleted files, re-parse modified/new files.
///
/// **Non-blocking:** Parses all dirty files OUTSIDE the write lock (Phase 1),
/// then applies results + removals under a brief write lock (Phase 2).
/// Write lock time: from `N × 30ms` → `N × 0.1ms`.
///
/// Returns `ok=false` if the RwLock is poisoned, signaling the caller to stop.
fn merge_definition_retry_result(
    mut initial: DefUpdateResult,
    retry: DefUpdateResult,
) -> DefUpdateResult {
    initial.ok &= retry.ok;
    initial.lock_wait_ms += retry.lock_wait_ms;
    initial.update_ms += retry.update_ms;
    initial.applied_dirty += retry.applied_dirty;
    initial.applied_changes |= retry.applied_changes;
    initial.applied_paths.extend(retry.applied_paths);
    initial.applied_paths.sort_unstable();
    initial.applied_paths.dedup();
    initial.retry_dirty_paths = retry.retry_dirty_paths;
    initial.retry_removed_paths = retry.retry_removed_paths;
    initial
}

fn inspect_definition_batch(
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    removed_paths: &[PathBuf],
    dirty_paths: &[PathBuf],
) -> (Vec<PathBuf>, bool) {
    let Some(def_index) = def_index else {
        return (Vec::new(), false);
    };
    match def_index.read() {
        Ok(index) => {
            let removals = removed_paths
                .iter()
                .filter(|path| {
                    index
                        .path_to_id
                        .contains_key(&crate::path_identity_key(path))
                        || index
                            .template_owners
                            .contains_key(&definitions::definition_input_key(path))
                        || index
                            .pending_definition_inputs
                            .contains_key(&crate::path_identity_key(path))
                        || index.freshness.contains(path)
                })
                .cloned()
                .collect();
            let has_exhausted_dirty = dirty_paths.iter().any(|path| {
                index
                    .pending_definition_inputs
                    .get(&crate::path_identity_key(path))
                    .is_some_and(|pending| {
                        pending.attempts >= definitions::MAX_TRANSIENT_DEFINITION_ATTEMPTS
                    })
            });
            (removals, has_exhausted_dirty)
        }
        Err(_) => (removed_paths.to_vec(), true),
    }
}


fn reactivate_exhausted_definition_inputs(
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    dirty_paths: &[PathBuf],
    has_exhausted_dirty: bool,
    scope: Option<&code_xray::IndexMutationScope>,
) -> bool {
    if !has_exhausted_dirty {
        return true;
    }
    let Some(def_index) = def_index else {
        return true;
    };
    match def_index.write() {
        Ok(mut index) => {
            if scope.is_some_and(|scope| !scope.matches(&index.root)) { return true; }
            for path in dirty_paths {
                let key = crate::path_identity_key(path);
                if index
                    .pending_definition_inputs
                    .get(&key)
                    .is_some_and(|pending| {
                        pending.attempts >= definitions::MAX_TRANSIENT_DEFINITION_ATTEMPTS
                    })
                {
                    index.pending_definition_inputs.remove(&key);
                }
            }
            true
        }
        Err(error) => {
            error!(%error, "Failed to reactivate exhausted definition inputs");
            false
        }
    }
}


fn observe_definition_paths<'a>(
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    paths: impl IntoIterator<Item = &'a PathBuf>,
    scope: Option<&code_xray::IndexMutationScope>,
    supersede: bool,
) {
    if let Some(index) = def_index.as_ref().and_then(|index| index.read().ok())
        && scope.is_none_or(|scope| scope.matches(&index.root))
    {
        index.freshness.observe(paths, supersede);
    }
}

fn update_definition_index(
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    removed_clean: &[PathBuf],
    dirty_clean: &[PathBuf],
) -> DefUpdateResult {
    update_definition_index_with_scope(def_index, removed_clean, dirty_clean, None)
}

fn update_definition_index_with_scope(
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    removed_clean: &[PathBuf],
    dirty_clean: &[PathBuf],
    scope: Option<&code_xray::IndexMutationScope>,
) -> DefUpdateResult {
    update_definition_index_guarded(def_index, removed_clean, dirty_clean, scope, None)
}

fn update_definition_index_guarded(
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    removed_clean: &[PathBuf],
    dirty_clean: &[PathBuf],
    scope: Option<&code_xray::IndexMutationScope>,
    expected_publication: Option<&(u64, Arc<definitions::DefinitionFreshness>)>,
) -> DefUpdateResult {
    let (relevant_removed, has_exhausted_dirty) =
        inspect_definition_batch(def_index, removed_clean, dirty_clean);
    let removed_clean = relevant_removed.as_slice();
    if removed_clean.is_empty() && dirty_clean.is_empty() {
        return DefUpdateResult {
            ok: true,
            lock_wait_ms: 0.0,
            update_ms: 0.0,
            applied_dirty: 0,
            applied_changes: false,
            applied_paths: Vec::new(),
            retry_dirty_paths: Vec::new(),
            retry_removed_paths: Vec::new(),
        };
    }

    if !reactivate_exhausted_definition_inputs(
        def_index,
        dirty_clean,
        has_exhausted_dirty,
        scope,
    ) {
        return DefUpdateResult {
            ok: false,
            lock_wait_ms: 0.0,
            update_ms: 0.0,
            applied_dirty: 0,
            applied_changes: false,
            applied_paths: Vec::new(),
            retry_dirty_paths: Vec::new(),
            retry_removed_paths: Vec::new(),
        };
    }


    update_definition_index_batch(def_index, removed_clean, dirty_clean, scope, expected_publication)
}

fn update_definition_index_batch(
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    removed_clean: &[PathBuf],
    dirty_clean: &[PathBuf],
    scope: Option<&code_xray::IndexMutationScope>,
    expected_publication: Option<&(u64, Arc<definitions::DefinitionFreshness>)>,
) -> DefUpdateResult {
    let Some(def_idx) = def_index else {
        return DefUpdateResult {
            ok: true,
            lock_wait_ms: 0.0,
            update_ms: 0.0,
            applied_dirty: 0,
            applied_changes: false,
            applied_paths: Vec::new(),
            retry_dirty_paths: Vec::new(),
            retry_removed_paths: Vec::new(),
        };
    };

    let all_changed_paths: Vec<PathBuf> = removed_clean
        .iter()
        .chain(dirty_clean)
        .cloned()
        .collect();
    let mut deferred_removed = HashSet::new();
    let mut deferred_dirty = HashSet::new();
    let publication_conflicts = |index: &DefinitionIndex| {
        expected_publication.is_some_and(|(generation, freshness)| {
            *generation != index.definition_generation || !Arc::ptr_eq(freshness, &index.freshness)
        })
    };
    let retry_directory = || {
        debug!("Deferring watcher directory definition update after concurrent publication");
        DefUpdateResult {
            retry_dirty_paths: dirty_clean.to_vec(),
            retry_removed_paths: removed_clean.to_vec(),
            ..DefUpdateResult::unchanged()
        }
    };

    let (workspace_root, existing_owner_keys, freshness, tickets, indexed_extensions) = match def_idx.read() {
        Ok(index) => {
            if scope.is_some_and(|scope| !scope.matches(&index.root)) {
                return DefUpdateResult::unchanged();
            }
            if publication_conflicts(&index) {
                return retry_directory();
            }
            let owner_keys = all_changed_paths
                .iter()
                .map(|path| definitions::definition_input_key(path))
                .filter(|owner_key| index.template_owners.contains_key(owner_key))
                .collect();
            let tickets = index.freshness.observe(&all_changed_paths, false);
            (index.root.clone(), owner_keys, Arc::clone(&index.freshness), tickets, index.extensions.clone())
        }
        Err(error) => {
            error!(%error, "Failed to acquire definition index read lock (poisoned)");
            return DefUpdateResult {
                ok: false,
                lock_wait_ms: 0.0,
                update_ms: 0.0,
                applied_dirty: 0,
                applied_changes: false,
                applied_paths: Vec::new(),
                retry_dirty_paths: Vec::new(),
                retry_removed_paths: Vec::new(),
            };
        }
    };

    let mut parsed = Vec::new();
    let mut transient_paths = HashMap::new();
    for (index, path) in dirty_clean.iter().enumerate() {
        match definitions::try_parse_file_standalone(path, index as u32) {
            Ok(Some(result)) => parsed.push(result),
            Ok(None) => {}
            Err(error) if definitions::is_transient_definition_input_error(&error) => {
                transient_paths.insert(
                    path.clone(),
                    definitions::definition_input_revision(path),
                );
            }
            Err(error) => {
                debug!(
                    file = %path.display(),
                    %error,
                    "Definition input could not be parsed"
                );
            }
        }
    }

    if !transient_paths.is_empty() {
        let retry_paths: Vec<_> = transient_paths.keys().cloned().collect();
        transient_paths.clear();
        for (index, path) in retry_paths.iter().enumerate() {
            match definitions::try_parse_file_standalone(path, index as u32) {
                Ok(Some(result)) => parsed.push(result),
                Ok(None) => {}
                Err(error) if definitions::is_transient_definition_input_error(&error) => {
                    transient_paths.insert(
                    path.clone(),
                    definitions::definition_input_revision(path),
                );
                }
                Err(error) => {
                    debug!(
                        file = %path.display(),
                        %error,
                        "Definition input could not be parsed after retry"
                    );
                }
            }
        }
    }
    // HTML is a host input only when the index selected it; owned templates update separately.
    parsed.retain(|result: &definitions::ParsedFileResult| {
        !result.typescript_input.as_ref().is_some_and(definitions::typescript_modules::ModuleInput::is_host)
            || definitions::is_definition_source(&result.path, &indexed_extensions)
    });

    let mut stable_dirty: Vec<PathBuf> = dirty_clean
        .iter()
        .filter(|path| !transient_paths.contains_key(*path))
        .cloned()
        .collect();
    let mut stable_removed = removed_clean.to_vec();
    let mut changed_paths: Vec<PathBuf> = stable_removed
        .iter()
        .chain(stable_dirty.iter())
        .cloned()
        .collect();
    let mut angular_updates = definitions::prepare_angular_template_updates(
        &workspace_root,
        &mut parsed,
        &changed_paths,
        &existing_owner_keys,
    );
    #[cfg(all(test, feature = "lang-rust"))]
    tests::change_prepared_input(&changed_paths);
    let unstable = definitions::validate_prepared_definition_inputs(
        &parsed,
        &angular_updates,
    );
    if !unstable.is_empty() {
        let rejected_keys = unstable
            .iter()
            .map(|path| definitions::definition_input_key(path))
            .collect();
        let rejected_keys = definitions::retain_stable_prepared_definition_inputs(
            &mut parsed,
            &mut angular_updates,
            rejected_keys,
        );
        definitions::defer_rejected_definition_paths(
            &mut stable_dirty,
            &rejected_keys,
            &mut deferred_dirty,
        );
        definitions::defer_rejected_definition_paths(
            &mut stable_removed,
            &rejected_keys,
            &mut deferred_removed,
        );
        changed_paths.clear();
        changed_paths.extend(
            stable_removed
                .iter()
                .chain(stable_dirty.iter())
                .cloned(),
        );
        warn!(
            unstable = unstable.len(),
            deferred = deferred_dirty.len() + deferred_removed.len(),
            "Definition snapshot changed before validation; applying stable paths"
        );
    }

    let mut input_keys: HashSet<String> = changed_paths
        .iter()
        .map(|path| definitions::definition_input_key(path))
        .collect();
    input_keys.extend(
        parsed
            .iter()
            .map(|result| definitions::definition_input_key(&result.path)),
    );
    input_keys.extend(
        angular_updates
            .iter()
            .map(|update| update.owner_key.clone()),
    );
    input_keys.extend(transient_paths.keys().map(|path| definitions::definition_input_key(path)));
    let expected_fingerprints = match def_idx.read() {
        Ok(index) => input_keys
            .into_iter()
            .map(|key| {
                let fingerprint = index.input_fingerprints.get(&key).cloned();
                (key, fingerprint)
            })
            .collect::<HashMap<_, _>>(),
        Err(error) => {
            error!(%error, "Failed to acquire definition index read lock (poisoned)");
            return DefUpdateResult {
                ok: false,
                lock_wait_ms: 0.0,
                update_ms: 0.0,
                applied_dirty: 0,
                applied_changes: false,
                applied_paths: Vec::new(),
                retry_dirty_paths: Vec::new(),
                retry_removed_paths: Vec::new(),
            };
        }
    };

    #[cfg(test)]
    wait_at_definition_update_before_write_hook(&all_changed_paths);

    let write_wait_start = std::time::Instant::now();
    match def_idx.write() {
        Ok(mut index) => {
            if scope.is_some_and(|scope| !scope.matches(&index.root)) {
                return DefUpdateResult::unchanged();
            }
            if publication_conflicts(&index) {
                return retry_directory();
            }
            let lock_wait_ms = write_wait_start.elapsed().as_secs_f64() * 1000.0;
            let update_start = std::time::Instant::now();
            if !Arc::ptr_eq(&freshness, &index.freshness) {
                return DefUpdateResult::unchanged();
            }
            let mut conflicts = definitions::definition_fingerprint_conflicts(
                &index,
                &expected_fingerprints,
            );
            conflicts.extend(freshness.conflicts(&tickets).iter().map(|path| definitions::definition_input_key(path)));
            transient_paths.retain(|path, _| {
                if conflicts.contains(&definitions::definition_input_key(path)) {
                    deferred_dirty.insert(path.clone());
                    false
                } else {
                    true
                }
            });
            if !conflicts.is_empty() {
                let rejected_keys = definitions::retain_stable_prepared_definition_inputs(
                    &mut parsed,
                    &mut angular_updates,
                    conflicts,
                );
                definitions::defer_rejected_definition_paths(
                    &mut stable_dirty,
                    &rejected_keys,
                    &mut deferred_dirty,
                );
                definitions::defer_rejected_definition_paths(
                    &mut stable_removed,
                    &rejected_keys,
                    &mut deferred_removed,
                );
                changed_paths.clear();
                changed_paths.extend(
                    stable_removed
                        .iter()
                        .chain(stable_dirty.iter())
                        .cloned(),
                );
                warn!(
                    dirty = deferred_dirty.len(),
                    removed = deferred_removed.len(),
                    "Definition baseline changed before apply; applying stable paths"
                );
            }

            let parsed_paths: HashSet<PathBuf> = parsed
                .iter()
                .map(|result| result.path.clone())
                .collect();
            let mut applied_path_set = parsed_paths.clone();
            applied_path_set.extend(
                angular_updates
                    .iter()
                    .filter(|update| update.triggered_by_change)
                    .map(|update| update.path.clone()),
            );

            let resolved_paths = changed_paths
                .iter()
                .chain(angular_updates.iter().map(|update| &update.path))
                .cloned()
                .collect::<Vec<_>>();
            let transient_resolution = definitions::resolve_transient_definition_inputs(
                &mut index,
                &transient_paths,
                resolved_paths,
            );
            applied_path_set.extend(transient_resolution.exhausted_paths.iter().cloned());
            definitions::mark_pending_definition_conflicts(&mut index, &deferred_dirty);

            let removed_indexed_paths: Vec<PathBuf> = stable_removed
                .iter()
                .filter(|path| !parsed_paths.contains(*path))
                .filter(|path| {
                    index
                        .path_to_id
                        .contains_key(&crate::path_identity_key(path))
                })
                .cloned()
                .collect();
            let stale_cleanup = stable_dirty.iter().any(|path| {
                !parsed_paths.contains(path) && index.path_to_id.contains_key(&crate::path_identity_key(path))
            });
            let removed_indexed = !removed_indexed_paths.is_empty();
            applied_path_set.extend(removed_indexed_paths);
            let exhausted = !transient_resolution.exhausted_paths.is_empty();
            let applied_changes = !parsed.is_empty()
                || !angular_updates.is_empty()
                || removed_indexed
                || stale_cleanup
                || exhausted;

            for path in &stable_removed {
                definitions::remove_file_from_def_index(&mut index, path);
            }
            for result in parsed {
                definitions::apply_parsed_result(&mut index, result);
            }
            for path in &stable_dirty {
                if !parsed_paths.contains(path) {
                    definitions::remove_file_from_def_index(&mut index, path);
                }
            }
            definitions::apply_prepared_angular_template_updates(
                &mut index,
                std::mem::take(&mut angular_updates),
            );
            definitions::compact_definitions_if_needed(&mut index);

            if applied_changes {
                index.definition_generation = index.definition_generation.saturating_add(1);
            }

            let mut applied_paths: Vec<_> = applied_path_set.into_iter().collect();
            applied_paths.sort_unstable();
            let applied_dirty = applied_paths.len();
            let mut retry_dirty_paths = transient_resolution.retry_paths;
            retry_dirty_paths.extend(deferred_dirty);
            retry_dirty_paths.sort_unstable();
            retry_dirty_paths.dedup();
            let mut retry_removed_paths: Vec<_> = deferred_removed.into_iter().collect();
            retry_removed_paths.sort_unstable();
            let unresolved = retry_dirty_paths.iter().chain(&retry_removed_paths)
                .map(|path| crate::path_identity_key(path)).collect();
            freshness.acknowledge(&tickets, &unresolved);
            DefUpdateResult {
                ok: true,
                lock_wait_ms,
                update_ms: update_start.elapsed().as_secs_f64() * 1000.0,
                applied_dirty,
                applied_changes,
                applied_paths,
                retry_dirty_paths,
                retry_removed_paths,
            }
        }
        Err(error) => {
            error!(%error, "Failed to acquire definition index write lock (poisoned)");
            DefUpdateResult {
                ok: false,
                lock_wait_ms: 0.0,
                update_ms: 0.0,
                applied_dirty: 0,
                applied_changes: false,
                applied_paths: Vec::new(),
                retry_dirty_paths: Vec::new(),
                retry_removed_paths: Vec::new(),
            }
        }
    }
}

fn update_trigram_membership(idx: &mut ContentIndex, previous_len: usize, touched: &[String]) {
    if idx.trigram_dirty || idx.trigram.live_len() != previous_len {
        idx.invalidate_trigram();
        return;
    }
    let mut changed = false;
    for token in touched {
        changed |= idx.trigram.update_membership(token, idx.index.contains_key(token));
        if idx.trigram.needs_compaction() {
            idx.trigram.delta = Default::default();
            idx.invalidate_trigram();
            debug!("trigram update: full rebuild required");
            return;
        }
    }
    if idx.trigram.live_len() != idx.index.len() {
        idx.invalidate_trigram();
        warn!("Incomplete trigram update; scheduling a full rebuild");
    } else if changed {
        debug!("trigram update: incremental");
    } else {
        debug!("trigram update: unchanged vocabulary");
    }
}

/// Conditionally shrink collections after retain() to release excess capacity.
/// Only shrinks when capacity > 2 × len to avoid unnecessary realloc storms.
fn shrink_if_oversized_targeted(idx: &mut ContentIndex, touched_tokens: &[String]) {
    // The old shrink path walked every posting list after every purge. That was
    // small in test repos and expensive in monorepos. We already know exactly
    // which posting lists were retained/inserted, so only those can need Vec
    // capacity cleanup.
    for token in touched_tokens {
        if let Some(postings) = idx.index.get_mut(token)
            && postings.capacity() > postings.len() * 2 {
                postings.shrink_to_fit();
            }
    }
    if idx.index.capacity() > idx.index.len() * 2 {
        idx.index.shrink_to_fit();
    }
    if let Some(ref mut p2id) = idx.path_to_id
        && p2id.capacity() > p2id.len() * 2 {
            p2id.shrink_to_fit();
        }
}

#[cfg(test)]
fn shrink_if_oversized(idx: &mut ContentIndex) {
    let touched_tokens: Vec<String> = idx.index.keys().cloned().collect();
    shrink_if_oversized_targeted(idx, &touched_tokens);
}

/// Result of tokenizing a file outside the ContentIndex lock.
/// Contains pre-computed token → line_numbers map ready to be applied.
struct TokenizedFileResult {
    path: PathBuf,
    tokens: HashMap<String, Vec<u32>>,  // token → line numbers
    total_tokens: u32,
}

/// Tokenize a file WITHOUT any lock on ContentIndex.
///
/// Reads the file (lossy UTF-8), tokenizes, and returns the result.
/// Used by non-blocking update paths to move I/O outside the write lock.
fn tokenize_file_standalone(path: &Path) -> Option<TokenizedFileResult> {
    let (content, _was_lossy) = crate::read_file_lossy(path).ok()?;
    let mut tokens: HashMap<String, Vec<u32>> = HashMap::new();
    let mut total: u32 = 0;
    for (line_num, line) in content.lines().enumerate() {
        for token in tokenize(line, DEFAULT_MIN_TOKEN_LEN) {
            total += 1;
            tokens.entry(token).or_default().push((line_num + 1) as u32);
        }
    }
    Some(TokenizedFileResult {
        path: path.to_path_buf(),
        tokens,
        total_tokens: total,
    })
}

/// Apply a pre-tokenized file to the ContentIndex under write lock.
///
/// For existing files (already in path_to_id), assumes old postings have been
/// purged via `batch_purge_files`. For new files, assigns a new file_id.
fn apply_tokenized_file(
    index: &mut ContentIndex,
    result: TokenizedFileResult,
    maintain_file_tokens: bool,
) -> Vec<String> {
    // In-place mutation requires a stable path lookup. If this helper is
    // accidentally called on a read-only index, do nothing rather than inventing
    // unstable file_ids.
    let path_key = content_path_key(&result.path);
    let file_id = if let Some(ref mut p2id) = index.path_to_id {
        if let Some(fid) = content_file_id(p2id, &result.path) {
            fid  // existing file (already purged via batch_purge)
        } else {
            // new file — assign new file_id
            let fid = index.files.len() as u32;
            index.files.push(result.path.to_string_lossy().to_string());
            p2id.insert(path_key, fid);
            index.file_token_counts.push(0); // will be updated below
            fid
        }
    } else {
        return Vec::new();
    };

    let mut token_names = Vec::with_capacity(result.tokens.len());

    // Collect the token name while consuming the token map. The same token list
    // becomes the reverse-map entry used by the next targeted purge.
    for (token, lines) in result.tokens {
        index.total_tokens += lines.len() as u64;
        token_names.push(token.clone());
        index.index.entry(token)
            .or_default()
            .push(Posting { file_id, lines });
    }
    token_names.sort_unstable();

    if maintain_file_tokens {
        let file_slot = file_id as usize;
        // New files append dense file_ids; resizing keeps file_tokens indexed by the
        // same file_id namespace as files[] and file_token_counts[].
        if index.file_tokens.len() <= file_slot {
            index.file_tokens.resize_with(file_slot + 1, Vec::new);
        }
        index.file_tokens[file_slot] = token_names.clone();
    }

    // Update file token count
    if (file_id as usize) < index.file_token_counts.len() {
        index.file_token_counts[file_id as usize] = result.total_tokens;
    }

    token_names
}

/// Decide whether the post-reconcile checkpoint must run.
///
/// Returns `true` iff reconcile actually changed in-memory state in a way
/// that diverges from the on-disk `.meta` + binary index snapshot:
/// - `content_added > 0`: file_id allocator grew → divergent `idx.files[]`.
/// - `content_removed > 0`: slot tombstoned → divergent `idx.files[]` and
///   stale `live_file_count` on disk (the original ratchet scenario).
/// - `content_modified > 0`: postings purged and rewritten in-place,
///   `created_at` and `trigram_dirty` updated → on-disk inverted index
///   serves stale results for the modified file. Reviewer-caught MEDIUM
///   (commit-reviewer 2026-04-25, second pass): omitting modify left a
///   force-kill window where session C would load stale postings even
///   though file_id allocation was unchanged.
/// - `def_changed`: any add/modify/remove in the definition index — the
///   def-index `.meta` and binary payload encode per-file definitions.
///
/// Returns `false` only when reconcile was a true no-op (the steady-state
/// startup case). This keeps cold-start cost zero for in-sync workspaces.
pub(crate) fn post_reconcile_checkpoint_needed(
    content_added: usize,
    content_modified: usize,
    content_removed: usize,
    def_changed: bool,
) -> bool {
    content_added > 0
        || content_modified > 0
        || content_removed > 0
        || def_changed
}

// MCP-WCH-007 (PR-B, Hole #2 from `user-stories/meta-checkpoint-durability.md`):
// two-tier autosave timing in `start_watcher`'s event loop. The quiet
// interval bounds data loss in the bursty-edit-then-idle case (delete 50
// files → quiet → force-kill loses all 50 pre-PR-B; post-PR-B at most
// `AUTOSAVE_QUIET_INTERVAL` of unflushed activity is lost).
//
// **2026-05-05 cadence history:** these were briefly bumped to 900s/1800s
// to mitigate ~12s autosave wall-clock on large workspaces, then reverted
// once the parallel content+def save (`periodic_autosave`), parallel
// per-shard serialize (`save_sharded`), and 1 MB BufWriter together
// collapsed Shared autosave from ~12s to ~2.4s wall-clock. At 2.4s the
// 5min cadence is back to <1% wall-clock cost, so the original recovery
// window (force-kill loses ≤5min of unflushed activity) is preferred.
pub(crate) const AUTOSAVE_QUIET_INTERVAL: Duration = Duration::from_secs(300);
pub(crate) const AUTOSAVE_MAX_INTERVAL: Duration = Duration::from_secs(600);

/// Two-tier autosave gate (PR-B, Hole #2). Returns `true` when the
/// `start_watcher` event loop should run `periodic_autosave`:
///
/// - `have_unsaved && since_last_save >= AUTOSAVE_QUIET_INTERVAL`: bursty
///   activity recently completed; flush within ~AUTOSAVE_QUIET_INTERVAL
///   of the last batch so a force-kill loses at most that much of
///   unflushed mutations.
/// - `since_last_save >= AUTOSAVE_MAX_INTERVAL`: hard ceiling, fires
///   even with `have_unsaved == false` (matches legacy behavior; on a
///   clean index the actual `periodic_autosave` call short-circuits via
///   its existing `!idx.files.is_empty()` allocator-capacity gate).
///
/// Pure function for unit testability (no `Instant`, no I/O).
fn begin_autosave_attempt(autosave_dirty: &AtomicBool) -> bool {
    // Clear the external dirty channel before taking snapshots. Any mutation that
    // set this bit before the swap is about to be included in this save attempt;
    // any mutation that sets it after the swap happened during serialization and
    // must remain visible for the next attempt.
    autosave_dirty.swap(false, Ordering::Relaxed)
}

fn finish_autosave_attempt(saved_ok: bool, had_autosave_dirty: bool, have_unsaved: &mut bool) {
    if saved_ok {
        // A successful save covers all local watcher batches flushed before the
        // attempt plus any external dirty bit consumed by begin_autosave_attempt.
        // Do not copy `had_autosave_dirty` back into have_unsaved: that was the
        // pre-save bit and would keep the watcher re-armed forever after a
        // reconcile-only save.
        *have_unsaved = false;
    } else if had_autosave_dirty {
        // The attempt consumed an external dirty bit but failed before it became
        // durable. Preserve retry pressure through the local channel; concurrent
        // external mutations after the swap remain in the atomic channel.
        *have_unsaved = true;
    }
}


pub(crate) fn autosave_due(have_unsaved: bool, since_last_save: Duration) -> bool {
    (have_unsaved && since_last_save >= AUTOSAVE_QUIET_INTERVAL)
        || since_last_save >= AUTOSAVE_MAX_INTERVAL
}

/// Periodically save in-memory indexes to disk to protect against data loss
/// from forced process termination (e.g., VS Code killing the MCP server).
///
/// Takes READ locks only — MCP queries are NOT blocked during save.
/// Watcher incremental updates (which need write locks) will be briefly delayed.
/// Returns `true` when the in-memory state is durably reflected on disk
/// after this call:
///   - both indexes were skipped because they have never held any file
///     (allocator capacity == 0),
///   - or every attempted save succeeded.
///
/// Returns `false` when at least one attempted save failed (lock poisoned
/// or write error). Callers in `start_watcher` use the return value to
/// decide whether the unsaved-changes flag may be cleared — on failure,
/// the next quiet-interval tick will re-attempt the save while still
/// throttling at AUTOSAVE_QUIET_INTERVAL instead of busy-retrying every
/// debounce tick.
fn finish_worker_autosave_attempt(
    saved_ok: bool,
    had_autosave_dirty: bool,
    autosave_dirty: &AtomicBool,
    have_unsaved: &mut bool,
) {
    if !saved_ok && had_autosave_dirty { autosave_dirty.store(true, Ordering::Release); }
    finish_autosave_attempt(saved_ok, had_autosave_dirty, have_unsaved);
}

#[cfg(test)]
fn periodic_autosave(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    index_base: &std::path::Path,
) -> bool {
    periodic_autosave_with_scope(index, def_index, index_base, None)
}

fn periodic_autosave_with_scope(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    index_base: &std::path::Path,
    scope: Option<&code_xray::IndexMutationScope>,
) -> bool {
    let start = std::time::Instant::now();

    // Content + definition saves run concurrently under `std::thread::scope`.
    // They take SEPARATE RwLocks (different indexes) and write to SEPARATE
    // files — no contention. `save_sharded` streams each shard sequentially
    // through `FrameEncoder` directly to disk (no intermediate compressed
    // buffers). The smaller def-index save overlaps entirely inside the
    // content-index save, so wall-clock is dominated by the content branch.
    //
    // Serialization holds a read lock: cloning a ~1.7 GB content index
    // doubled peak RSS on Shared and risked OOM on 16 GB dev machines (see
    // user-stories/user-story_xray-autosave-clone-peak_2026-05-02.md).
    // RwLock is std::sync::RwLock — concurrent readers (`xray_grep`,
    // `xray_definitions`) keep working; only WRITERS (watcher incremental
    // mutations) wait. Mutations are already debounced and tolerate the pause.
    let (content_outcome, def_outcome): (
        (Option<String>, bool),
        (Option<String>, bool),
    ) = std::thread::scope(|s| {
        let content_handle = s.spawn(|| {
            // Gate: `idx.files.is_empty()` — allocator-capacity check, NOT
            // live count. If all files were removed during this session,
            // `live_file_count() == 0` but the index is still dirty (the
            // on-disk copy holds stale entries). We MUST checkpoint that
            // "now empty" state so a forced kill doesn't resurrect them.
            // We only skip when the index has never held any file.
            match index.read() {
                Ok(idx) => {
                    if scope.is_some_and(|scope| !scope.matches(&idx.root)) {
                        return (None, false);
                    }
                    if idx.files.is_empty() {
                        return (None, true);
                    }
                    let serialize_start = std::time::Instant::now();
                    match crate::save_content_index(&idx, index_base) {
                        Ok(()) => {
                            let serialize_ms =
                                serialize_start.elapsed().as_secs_f64() * 1000.0;
                            (
                                Some(format!(
                                    "content({} files, serializeMs={:.0})",
                                    idx.live_file_count(),
                                    serialize_ms
                                )),
                                true,
                            )
                        }
                        Err(e) => {
                            warn!(error = %e, "Periodic autosave: failed to save content index");
                            (None, false)
                        }
                    }
                }
                Err(e) => {
                    warn!(error = %e, "Periodic autosave: failed to read content index");
                    (None, false)
                }
            }
        });

        let def_handle = s.spawn(|| {
            let Some(def_idx) = def_index.as_ref() else {
                return (None, true);
            };
            match def_idx.read() {
                Ok(idx) => {
                    if scope.is_some_and(|scope| !scope.matches(&idx.root)) {
                        return (None, false);
                    }
                    if idx.files.is_empty() {
                        return (None, true);
                    }
                    let serialize_start = std::time::Instant::now();
                    match crate::definitions::save_definition_index(&idx, index_base) {
                        Ok(()) => {
                            let serialize_ms =
                                serialize_start.elapsed().as_secs_f64() * 1000.0;
                            (
                                Some(format!(
                                    "def({} defs, serializeMs={:.0})",
                                    idx.definitions.len(),
                                    serialize_ms
                                )),
                                true,
                            )
                        }
                        Err(e) => {
                            warn!(error = %e, "Periodic autosave: failed to save definition index");
                            (None, false)
                        }
                    }
                }
                Err(e) => {
                    warn!(error = %e, "Periodic autosave: failed to read definition index");
                    (None, false)
                }
            }
        });

        (
            content_handle.join().unwrap_or_else(|_| {
                warn!("Periodic autosave: content save thread panicked");
                (None, false)
            }),
            def_handle.join().unwrap_or_else(|_| {
                warn!("Periodic autosave: definition save thread panicked");
                (None, false)
            }),
        )
    });

    let mut saved = Vec::new();
    // Capture whether each branch produced output BEFORE we move the strings
    // out of the outcome tuples (we re-use these flags for the collect gate).
    let content_did_save = content_outcome.0.is_some();
    let def_did_save = def_outcome.0.is_some();
    if let Some(s) = content_outcome.0 { saved.push(s); }
    if let Some(s) = def_outcome.0 { saved.push(s); }
    let all_ok = content_outcome.1 && def_outcome.1;

    if !saved.is_empty() {
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        info!(
            elapsed_ms = format_args!("{:.1}", elapsed_ms),
            saved = %saved.join(", "),
            "Periodic autosave complete"
        );
    }

    // Release transient bincode/lz4 encoder buffers retained by mimalloc.
    // Streaming save eliminated the large compressed Vec<u8> buffers, but
    // the encoder and BufWriter still allocate per-thread. Run on EVERY
    // exit path that did real work (succeeded OR failed).
    if content_did_save || def_did_save || !all_ok {
        crate::index::force_mimalloc_collect();
    }

    all_ok
}


pub(crate) fn matches_extensions(path: &Path, extensions: &[String]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| extensions.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

pub(crate) fn is_angular_template_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("html"))
}

fn is_definition_update_candidate(
    path: &Path,
    definition_extensions: &[String],
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
) -> bool {
    if definitions::is_definition_source(path, definition_extensions) {
        return true;
    }
    if !is_angular_template_path(path) {
        return false;
    }
    let Some(def_index) = def_index else {
        return false;
    };
    match def_index.read() {
        Ok(index) => index
            .template_owners
            .contains_key(&definitions::definition_input_key(path)),
        Err(_) => true,
    }
}

fn content_path_key(path: &Path) -> PathBuf {
    crate::path_identity_key(path)
}

fn content_file_id(path_to_id: &HashMap<PathBuf, u32>, path: &Path) -> Option<u32> {
    path_to_id.get(&content_path_key(path)).copied()
}

fn content_files_by_key(
    files: &HashMap<PathBuf, SystemTime>,
) -> HashMap<PathBuf, (&PathBuf, SystemTime)> {
    files.iter()
        .map(|(path, modified)| (content_path_key(path), (path, *modified)))
        .collect()
}

fn ensure_path_to_id(index: &mut ContentIndex) {
    let mut path_to_id = HashMap::with_capacity(index.files.len());
    let mut duplicate_ids = HashSet::new();
    for (file_id, path) in index.files.iter().enumerate() {
        if path.is_empty() {
            continue;
        }
        if let Some(previous) = path_to_id.insert(
            content_path_key(Path::new(path)),
            file_id as u32,
        ) {
            duplicate_ids.insert(previous);
        }
    }

    if !duplicate_ids.is_empty() {
        for &file_id in &duplicate_ids {
            let slot = file_id as usize;
            let old_count = index.file_token_counts.get(slot).copied().unwrap_or(0) as u64;
            index.total_tokens = index.total_tokens.saturating_sub(old_count);
            if let Some(count) = index.file_token_counts.get_mut(slot) {
                *count = 0;
            }
            if let Some(path) = index.files.get_mut(slot) {
                path.clear();
            }
            if let Some(tokens) = index.file_tokens.get_mut(slot) {
                tokens.clear();
            }
        }
        for postings in index.index.values_mut() {
            postings.retain(|posting| !duplicate_ids.contains(&posting.file_id));
        }
        index.index.retain(|_, postings| !postings.is_empty());
        index.invalidate_trigram();
        warn!(duplicates = duplicate_ids.len(), "Removed duplicate content-index path IDs");
    }

    index.path_to_id = Some(path_to_id);
}

/// Build a ContentIndex with mutation lookups enabled (for watch mode).
/// The per-file reverse-token map stays lazy until the first mutable update.
pub fn build_watch_index_from(mut index: ContentIndex) -> ContentIndex {
    ensure_path_to_id(&mut index);
    index.file_tokens.clear();
    index.file_tokens_authoritative = true;
    index
}


/// Schedule a background rebuild of the per-file reverse-token map
/// (`ContentIndex.file_tokens`) for an index that just entered watch mode.
///
/// Background: `rebuild_file_tokens()` is O(total_postings) — ~14M iterations
/// on a 76k-file workspace, ~2.6 s of `String::clone`. The lazy guard inside
/// [`update_content_index`] runs it under the exclusive write lock on the
/// first user edit, blocking every concurrent reader for that whole duration.
///
/// This helper moves the work to a dedicated thread, executed during the
/// idle window between content-ready announcement and the first user edit.
/// The lazy guard remains as the source of truth (and as a safety net if
/// the background thread loses the race or fails to spawn).
///
/// Idempotent and race-safe: the worker re-checks `file_tokens_authoritative`
/// and `file_tokens.is_empty()` under the write lock before doing work, so
/// repeated or concurrent calls do at most one rebuild.
pub fn schedule_rebuild_file_tokens(index: Arc<RwLock<ContentIndex>>) {
    let _ = std::thread::Builder::new()
        .name("xray-rebuild-file-tokens".into())
        .spawn(move || {
            // Cheap pre-check under the read lock: avoid contending for the
            // write lock when there is provably nothing to do.
            match index.read() {
                Ok(idx) => {
                    if !idx.file_tokens_authoritative || !idx.file_tokens.is_empty() {
                        return;
                    }
                }
                Err(e) => {
                    warn!(error = %e, "Background file_tokens rebuild aborted (poisoned read lock)");
                    return;
                }
            }
            // Acquire the write lock and re-validate — the state may have
            // changed between the read drop and the write acquire.
            match index.write() {
                Ok(mut idx) => {
                    if !idx.file_tokens_authoritative || !idx.file_tokens.is_empty() {
                        return;
                    }
                    let start = Instant::now();
                    idx.rebuild_file_tokens();
                    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                    info!(
                        elapsed_ms = format_args!("{:.0}", elapsed_ms),
                        "Background file_tokens rebuild complete"
                    );
                }
                Err(e) => {
                    warn!(error = %e, "Background file_tokens rebuild aborted (poisoned write lock)");
                }
            }
        });
    // Best-effort: a thread-spawn failure (resource exhaustion) leaves the
    // existing lazy guard in [`update_content_index`] to do the rebuild on
    // first user edit — same behavior as before this helper existed.
}

/// Update a single file in the index (incremental).
///
/// Uses brute-force scan of the inverted index to remove old postings for the file,
/// avoiding the need for a forward index (which consumed ~1.5 GB of RAM).
///
/// Used by tests for verifying single-file update behavior.
/// Production code uses the non-blocking `tokenize_file_standalone` + `apply_tokenized_file` path.
#[cfg(test)]
fn update_file_in_index(index: &mut ContentIndex, path: &Path) {
    let path_str = path.to_string_lossy().to_string();
    let path_key = content_path_key(path);

    // Read the file (lossy UTF-8 for non-UTF8 files like Windows-1252)
    let (content, _was_lossy) = match crate::read_file_lossy(path) {
        Ok(r) => r,
        Err(_) => return, // File might have been deleted between event and processing
    };

    if let Some(ref mut path_to_id) = index.path_to_id {
        if let Some(file_id) = content_file_id(path_to_id, path) {
            // EXISTING FILE — remove old tokens, add new ones
            // Subtract old token count from total before re-tokenizing
            let old_count = if (file_id as usize) < index.file_token_counts.len() {
                index.file_token_counts[file_id as usize] as u64
            } else {
                0u64
            };
            index.total_tokens = index.total_tokens.saturating_sub(old_count);

            // Remove all postings for this file_id from the inverted index (brute-force scan).
            // This replaces the forward index lookup — O(total_tokens) but saves ~1.5 GB RAM.
            purge_file_from_inverted_index(&mut index.index, file_id);

            // Re-tokenize file
            let mut file_tokens: std::collections::HashMap<String, Vec<u32>> = std::collections::HashMap::new();
            let mut file_total: u32 = 0;
            for (line_num, line) in content.lines().enumerate() {
                for token in tokenize(line, DEFAULT_MIN_TOKEN_LEN) {
                    index.total_tokens += 1;
                    file_total += 1;
                    file_tokens.entry(token).or_default().push((line_num + 1) as u32);
                }
            }

            // Add new tokens to inverted index
            for (token, lines) in &file_tokens {
                index.index.entry(token.clone())
                    .or_default()
                    .push(Posting { file_id, lines: lines.clone() });
            }

            // Update file token count
            if (file_id as usize) < index.file_token_counts.len() {
                index.file_token_counts[file_id as usize] = file_total;
            } else {
                warn!(file_id, len = index.file_token_counts.len(), "file_token_counts out of bounds, TF-IDF scores may be stale");
            }
        } else {
            // NEW FILE — assign new file_id
            let file_id = index.files.len() as u32;
            index.files.push(path_str.clone());
            path_to_id.insert(path_key, file_id);

            let mut file_tokens: std::collections::HashMap<String, Vec<u32>> = std::collections::HashMap::new();
            let mut file_total: u32 = 0;
            for (line_num, line) in content.lines().enumerate() {
                for token in tokenize(line, DEFAULT_MIN_TOKEN_LEN) {
                    index.total_tokens += 1;
                    file_total += 1;
                    file_tokens.entry(token).or_default().push((line_num + 1) as u32);
                }
            }

            for (token, lines) in &file_tokens {
                index.index.entry(token.clone())
                    .or_default()
                    .push(Posting { file_id, lines: lines.clone() });
            }

            index.file_token_counts.push(file_total);
        }
    }
}

/// Batch purge multiple files from the inverted index.
///
/// With a populated `file_tokens` reverse map, this is targeted:
/// O(tokens_in_purged_files * affected_posting_len) instead of walking every
/// token/posting list in the index. That is the difference between a one-file
/// edit blocking readers for milliseconds and blocking them for seconds on a
/// monorepo-sized content index.
///
/// If `file_tokens` is empty, the index has not entered mutable watch mode yet
/// (or a test is intentionally exercising the legacy path), so we fall back to
/// the old full scan. If `file_tokens` is non-empty but inconsistent, panic: a
/// partial reverse map is corruption and silently degrading would leave stale
/// postings in search results.
fn batch_purge_files(
    inverted: &mut std::collections::HashMap<String, Vec<Posting>>,
    file_tokens: &mut [Vec<String>],
    file_token_counts: &[u32],
    file_ids: &HashSet<u32>,
) -> Vec<String> {
    if file_ids.is_empty() {
        return Vec::new();
    }

    if file_tokens.is_empty() {
        // Compatibility path for cold/deserialized indexes before
        // `rebuild_file_tokens()` has run. It is slower, but correct because it
        // inspects every posting instead of trusting absent reverse data.
        let mut touched_tokens = Vec::new();
        inverted.retain(|token, postings| {
            let before = postings.len();
            postings.retain(|p| !file_ids.contains(&p.file_id));
            if postings.len() != before {
                touched_tokens.push(token.clone());
            }
            !postings.is_empty()
        });
        touched_tokens.sort_unstable();
        return touched_tokens;
    }

    // A non-empty reverse map is an all-or-bug contract: every live file_id in
    // the mutable index must have a slot. Truncation would otherwise make the
    // targeted path skip stale postings without noticing.
    let max_file_id = file_ids.iter().copied().max().unwrap_or(0) as usize;
    assert!(
        max_file_id < file_tokens.len(),
        "file_tokens missing entry for file_id {}",
        max_file_id
    );

    let mut touched_tokens = Vec::new();
    for &file_id in file_ids {
        let file_slot = file_id as usize;
        let token_count = file_token_counts.get(file_slot).copied().unwrap_or(0);
        // An empty slot is valid only for tombstoned/zero-token files. For a live
        // file with tokens, an empty reverse entry means the targeted purge would
        // touch nothing while old postings remained searchable.
        assert!(
            token_count == 0 || !file_tokens[file_slot].is_empty(),
            "file_tokens empty for file_id {} with {} indexed tokens",
            file_id,
            token_count
        );
        touched_tokens.extend(file_tokens[file_slot].iter().cloned());
    }
    // Multiple files commonly share hot tokens such as `class`; dedup before
    // retaining so each posting list is scanned once per batch.
    touched_tokens.sort_unstable();
    touched_tokens.dedup();

    for token in &touched_tokens {
        let remove_token = if let Some(postings) = inverted.get_mut(token) {
            postings.retain(|p| !file_ids.contains(&p.file_id));
            postings.is_empty()
        } else {
            false
        };
        if remove_token {
            inverted.remove(token);
        }
    }

    for &file_id in file_ids {
        // Keep the reverse map aligned with the forward index: after purge, this
        // file_id has no postings until apply_tokenized_file inserts new ones.
        file_tokens[file_id as usize].clear();
    }

    touched_tokens
}


/// Remove all postings for a given file_id from the inverted index.
/// This is a brute-force O(total_tokens) scan that replaces the forward index lookup.
/// Typically takes ~50-100ms for 400K tokens, which is acceptable for single-file events.
///
/// For batch operations (git pull, git checkout), prefer `batch_purge_files` which
/// removes multiple file_ids in a single pass — O(total_postings) regardless of N.
///
/// Used by tests and by `update_file_in_index` / `remove_file_from_index`.
#[cfg(test)]
fn purge_file_from_inverted_index(
    inverted: &mut std::collections::HashMap<String, Vec<Posting>>,
    file_id: u32,
) {
    inverted.retain(|_token, postings| {
        postings.retain(|p| p.file_id != file_id);
        !postings.is_empty()
    });
}

/// Remove a file from the index.
///
/// Uses brute-force scan of the inverted index instead of forward index lookup,
/// saving ~1.5 GB of RAM at the cost of ~50-100ms per file removal.
///
/// Used by tests. Production code uses batch_purge-based removal.
#[cfg(test)]
fn remove_file_from_index(index: &mut ContentIndex, path: &Path) {
    let path_key = content_path_key(path);
    if let Some(ref mut path_to_id) = index.path_to_id
        && let Some(file_id) = content_file_id(path_to_id, &path_key) {
            // Subtract this file's token count from total
            let old_count = if (file_id as usize) < index.file_token_counts.len() {
                index.file_token_counts[file_id as usize] as u64
            } else {
                0u64
            };
            index.total_tokens = index.total_tokens.saturating_sub(old_count);
            // Zero out the file's token count (file stays in vec as tombstone)
            if (file_id as usize) < index.file_token_counts.len() {
                index.file_token_counts[file_id as usize] = 0;
            }

            // Remove all postings for this file from inverted index (brute-force scan)
            purge_file_from_inverted_index(&mut index.index, file_id);

            path_to_id.remove(&path_key);
            // Don't remove from files vec to preserve file_id stability
        }
}

/// Snapshot of the on-disk state of a workspace directory, captured by a
/// single [`scan_dir_state`] walk. Two views over the same set of files:
///
/// * `all_files` — every regular file under `dir`, with `.git/` excluded
///   (matches the file-list / `xray_fast` view).
/// * `ext_matched` — strict subset of `all_files` whose extension is in
///   `extensions` (matches the content / definition-index view).
///
/// Captured once so callers (`reconcile_content_index` today, the upcoming
/// `periodic_rescan_once` in Phase 2) avoid two filesystem walks per
/// reconciliation cycle.
#[derive(Debug, Default, Clone)]
pub(crate) struct DirState {
    pub all_files: HashMap<PathBuf, SystemTime>,
    pub ext_matched: HashMap<PathBuf, SystemTime>,
}

/// Walk `dir` once and classify every regular file into the two
/// [`DirState`] views.
///
/// Uses the production walker rules; `.git/` remains an explicit caller-side exclusion.
///
/// Path keys are normalised through [`clean_path`] so they can be
/// compared 1:1 against `path_to_id` keys (which use the same
/// normalisation).
///
/// Errors from individual `WalkBuilder` entries are silently skipped to
/// preserve the previous behaviour of `reconcile_content_index` —
/// reconciliation must not abort on a single I/O glitch.
pub(crate) fn scan_dir_state(dir: &str, extensions: &[String], respect_git_exclude: bool) -> DirState {
    let dir_path = canonicalize_or_warn(dir);

    let mut walker = WalkBuilder::new(&dir_path);
    walker
        .follow_links(true)
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(respect_git_exclude);

    let mut all_files: HashMap<PathBuf, SystemTime> = HashMap::new();
    let mut ext_matched: HashMap<PathBuf, SystemTime> = HashMap::new();

    for entry in walker.build() {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.path();
        if is_inside_git_dir(path) {
            continue;
        }

        let mtime = entry.metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .unwrap_or(UNIX_EPOCH);
        let clean = PathBuf::from(clean_path(&path.to_string_lossy()));

        let ext_match = path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| extensions.iter().any(|x| x.eq_ignore_ascii_case(e)));

        if ext_match {
            ext_matched.insert(clean.clone(), mtime);
        }
        all_files.insert(clean, mtime);
    }

    DirState { all_files, ext_matched }
}

/// Outcome of a single [`periodic_rescan_once`] call. Returned for tests
/// and for `xray_info` / log emission. All counts are post-filter
/// (`.git/` excluded, extension-matching where applicable).
#[derive(Debug, Default, Clone)]
#[allow(dead_code)] // individual fields are read by tests; aggregate not yet used by the binary
pub(crate) struct RescanOutcome {
    /// Wall-clock time of the rescan in milliseconds.
    pub elapsed_ms: f64,
    /// `path_to_id` entries missing from disk for `--ext`-matching files.
    pub content_removed: usize,
    /// `--ext`-matching files on disk missing from `path_to_id`.
    pub content_added: usize,
    /// `--ext`-matching files present in both but with `mtime` newer
    /// than `index.created_at - 2s`.
    pub content_modified: usize,
    /// Files in the file-list view that disappeared from disk.
    pub file_index_removed: usize,
    /// Files on disk missing from the file-list view.
    pub file_index_added: usize,
    /// `true` if content, file-list, or definition drift was detected.
    pub drift_detected: bool,
    /// `true` iff content or definition data changed in memory.
    pub index_changed: bool,
}

/// Compare the on-disk state in `state.ext_matched` against the
/// in-memory `ContentIndex` and return drift counts.
///
/// Pure read-side helper — no mutation. The 2-second `created_at`
/// safety margin matches `reconcile_content_index` so a fresh write
/// landing within the same second as the previous reconciliation is
/// still detected.
fn compute_content_drift(
    index: &Arc<RwLock<ContentIndex>>,
    ext_matched: &HashMap<PathBuf, SystemTime>,
) -> (usize, usize, usize) {
    let idx = match index.read() {
        Ok(g) => g,
        Err(e) => {
            error!(error = %e, "periodic_rescan: content index read lock poisoned");
            return (0, 0, 0);
        }
    };
    let Some(ref p2id) = idx.path_to_id else {
        // Watcher disabled or index built without path_to_id — nothing
        // to compare against, so report zero drift (the rescan thread
        // will not be running in that mode anyway).
        return (0, 0, 0);
    };
    let ext_matched_by_key = content_files_by_key(ext_matched);
    let threshold = UNIX_EPOCH + Duration::from_secs(idx.created_at.saturating_sub(2));
    let mut added = 0usize;
    let mut modified = 0usize;
    for (path_key, (_, mtime)) in &ext_matched_by_key {
        if let Some(_fid) = content_file_id(p2id, path_key) {
            if *mtime > threshold {
                modified += 1;
            }
        } else {
            added += 1;
        }
    }
    let mut removed = 0usize;
    for path_key in p2id.keys() {
        if !ext_matched_by_key.contains_key(&content_path_key(path_key)) {
            removed += 1;
        }
    }
    (added, removed, modified)
}

/// Compare the on-disk state in `state.all_files` against the in-memory
/// `FileIndex` and return `(added, removed)` counts.
///
/// `FileIndex.entries[].path` and `all_files` keys are both absolute,
/// forward-slash `clean_path`-normalised strings (see `build_index`
/// in `src/index.rs` and `scan_dir_state` in this file), so we compare
/// them via direct set-difference in O(n) — no `ends_with` heuristic.
///
/// On Windows both sides are lowercased before comparison so that a
/// drive-letter case mismatch (`C:/Repos/Xray` vs `c:/repos/xray`
/// between `canonicalize_or_warn` and `build_index`) does not report
/// every file as both added and removed on every tick.
///
/// If the `FileIndex` slot is `None` (lazy: not yet built — happens
/// before the first `xray_fast` call), drift is reported as
/// `(0, 0)` because `file_index_dirty` is already set to `true` at
/// watcher startup; counting "lazy init" as drift would inflate the
/// `periodic_rescan_drift_events` metric whose semantics are
/// "notify missed an event".
fn compute_file_index_drift(
    file_index: &Arc<RwLock<Option<FileIndex>>>,
    all_files: &HashMap<PathBuf, SystemTime>,
) -> (usize, usize) {
    let guard = match file_index.read() {
        Ok(g) => g,
        Err(e) => {
            error!(error = %e, "periodic_rescan: file index read lock poisoned");
            return (0, 0);
        }
    };
    let Some(ref fi) = *guard else {
        // Not yet built — do NOT count as drift. Lazy build is handled
        // by the existing `file_index_dirty` flag set at watcher init.
        return (0, 0);
    };

    // Normalise once. On Windows lowercase to tolerate drive-letter
    // case drift between `canonicalize_or_warn` output and the path
    // stored by `build_index` (both are `clean_path`-normalised but
    // Windows canonicalise sometimes yields uppercase `C:` while the
    // user-supplied `--dir` may be `c:`).
    #[cfg(windows)]
    fn norm(s: &str) -> String { s.to_lowercase() }
    #[cfg(not(windows))]
    fn norm(s: &str) -> String { s.to_string() }

    // `FileIndex.entries[].path` may be either absolute (production,
    // built from an absolute `--dir`) or relative to `fi.root` (tests,
    // and historical indexes). Normalise to absolute by joining with
    // `fi.root` whenever the entry does not already contain the root
    // prefix. `all_files` keys are always absolute and already
    // `clean_path`-normalised.
    let root_norm = norm(&clean_path(&fi.root));
    let resolve = |p: &str| -> String {
        let p_norm = norm(&clean_path(p));
        if p_norm.starts_with(&root_norm) || p_norm.starts_with('/') || p_norm.chars().nth(1) == Some(':') {
            p_norm
        } else {
            let sep = if root_norm.ends_with('/') { "" } else { "/" };
            format!("{}{}{}", root_norm, sep, p_norm)
        }
    };

    let in_index: HashSet<String> = fi.entries.iter()
        .filter(|e| !e.is_dir)
        .map(|e| resolve(&e.path))
        .collect();
    let on_disk_set: HashSet<String> = all_files.keys()
        .map(|p| norm(&p.to_string_lossy()))
        .collect();

    let added = on_disk_set.difference(&in_index).count();
    let removed = in_index.difference(&on_disk_set).count();
    (added, removed)
}

fn angular_template_drift_paths(
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
) -> Vec<PathBuf> {
    let Some(def_index) = def_index else {
        return Vec::new();
    };
    let template_inputs = match def_index.read() {
        Ok(index) => index
            .template_owners
            .iter()
            .map(|(owner_key, owners)| {
                let unavailable_reason = owners.iter().find_map(|definition_index| {
                    match index.angular_components.get(definition_index) {
                        Some(definitions::AngularComponentRecord {
                            template: definitions::AngularTemplateSource::UnavailableExternal {
                                reason,
                                ..
                            },
                            ..
                        }) => Some(reason.clone()),
                        _ => None,
                    }
                });
                (
                    PathBuf::from(owner_key),
                    index.input_fingerprints.get(owner_key).cloned(),
                    unavailable_reason,
                    index.pending_definition_inputs
                        .contains_key(&crate::path_identity_key(Path::new(owner_key))),
                )
            })
            .collect::<Vec<_>>(),
        Err(error) => {
            error!(%error, "Failed to inspect Angular template fingerprints");
            return Vec::new();
        }
    };

    template_inputs
        .into_iter()
        .filter_map(|(path, fingerprint, unavailable_reason, pending)| {
            (pending
                || !definitions::angular_template_snapshot_matches(
                    &path,
                    fingerprint.as_ref(),
                    unavailable_reason.as_deref(),
                ))
            .then_some(path)
        })
        .collect()
}


/// Single rescan tick of the periodic-rescan fail-safe (Phase 2 of the
/// rollout in `docs/todo_approved_2026-04-21_watcher-periodic-rescan.md`).
///
/// Walks the workspace once, compares the on-disk state against the
/// three in-memory indexes, and — when any drift is detected —
/// (a) sets `file_index_dirty` so the next `xray_fast` rebuilds the
/// file-list view, and (b) delegates to the existing reconcilers to
/// fix the content and definition indexes.
///
/// **Idempotent and non-blocking.** Safe to call concurrently with the
/// `notify` event-loop; the worst case is double work, which produces
/// the same final index state.
///
/// Counter semantics:
/// * `periodic_rescan_total` bumps on every call.
/// * `periodic_rescan_drift_events` bumps only when at least one
///   index was out of sync — operators reading `xray_info` can
///   distinguish "rescan ran, all good" from "rescan recovered a
///   missed event" at a glance.
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(crate) fn periodic_rescan_once(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    file_index: &Arc<RwLock<Option<FileIndex>>>,
    file_index_dirty: &Arc<AtomicBool>,
    dir: &str,
    content_extensions: &[String],
    definition_extensions: &[String],
    stats: &Arc<WatcherStats>,
    respect_git_exclude: bool,
    autosave_dirty: &Arc<AtomicBool>,
    trigram_build_gate: &Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
) -> RescanOutcome {
    periodic_rescan_once_with_scope(
        index, def_index, file_index, file_index_dirty, dir, content_extensions,
        definition_extensions, stats, respect_git_exclude, autosave_dirty, trigram_build_gate,
        &code_xray::IndexMutationScope::for_root(dir),
    )
}

#[allow(clippy::too_many_arguments)]
fn periodic_rescan_once_with_scope(
    index: &Arc<RwLock<ContentIndex>>,
    def_index: &Option<Arc<RwLock<DefinitionIndex>>>,
    file_index: &Arc<RwLock<Option<FileIndex>>>,
    file_index_dirty: &Arc<AtomicBool>,
    dir: &str,
    content_extensions: &[String],
    definition_extensions: &[String],
    stats: &Arc<WatcherStats>,
    respect_git_exclude: bool,
    autosave_dirty: &Arc<AtomicBool>,
    trigram_build_gate: &Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
    scope: &code_xray::IndexMutationScope,
) -> RescanOutcome {
    let start = Instant::now();
    stats.periodic_rescan_total.fetch_add(1, Ordering::Relaxed);

    // Capture walk start time BEFORE scan_dir_state so files modified during
    // the walk/reconcile remain eligible for the next rescan. Mirrors the
    // contract reconcile_content_index normally enforces internally; we lift
    // it out here because the same DirState is reused for the reconcile call
    // below (avoiding a redundant whole-tree walk on a 78K-file workspace).
    let walk_start_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or(std::time::Duration::ZERO)
        .as_secs();
    let state = scan_dir_state(dir, content_extensions, respect_git_exclude);
    // `state.ext_matched` is moved into reconcile_content_index_with_disk_files
    // when content drift is detected; capture lengths up-front for the no-drift
    // debug log that runs after the move would otherwise have happened.
    let ext_files_len = state.ext_matched.len();
    let all_files_len = state.all_files.len();
    let (content_added, content_removed, content_modified) =
        compute_content_drift(index, &state.ext_matched);
    let (file_index_added, file_index_removed) =
        compute_file_index_drift(file_index, &state.all_files);

    let content_drift = content_added + content_removed + content_modified > 0;
    let file_drift = file_index_added + file_index_removed > 0;
    let angular_definition_paths = angular_template_drift_paths(def_index);
    let angular_definition_drift = !angular_definition_paths.is_empty();
    let (definition_work_pending, definition_source_drift) =
        def_index.as_ref().and_then(|index| index.read().ok()).map_or((false, false), |index| {
            let pending = index.freshness.needs_retry(!index.pending_definition_inputs.is_empty());
            // Content can already cover a missed edit while definitions still need to reconcile it.
            let threshold = UNIX_EPOCH + Duration::from_secs(index.created_at.saturating_sub(2));
            let drift = !content_drift && !angular_definition_drift
                && state.all_files.iter().any(|(path, mtime)| {
                    *mtime > threshold && index.path_to_id.contains_key(&crate::path_identity_key(path))
                });
            (pending, drift)
        });
    let definition_drift = angular_definition_drift || definition_source_drift;
    let definition_scan_needed = content_drift || definition_drift || definition_work_pending;
    let drift_detected = content_drift || file_drift || definition_drift;
    let mut index_changed = false;

    // Any drift — content or file-list — means the file-list index
    // is stale relative to disk. Setting the dirty flag is cheap and
    // defensive: xray_fast's next call will rebuild. In particular,
    // when `file_index` is `None` at rescan time (lazy init), a later
    // build would miss files that were added without a notify event
    // unless we force a rebuild here.
    if content_drift || file_drift {
        file_index_dirty.store(true, Ordering::Relaxed);
    }
    if definition_scan_needed {
        // Reuse the DirState snapshot from above for content reconcile —
        // skips one whole-tree walk (~1.9 s on a 78K-file workspace).
        // The definition reconcile keeps its own walk because its walker
        // options differ (`hidden(false)` vs `scan_dir_state`'s `hidden(true)`,
        // matching `build_definition_index`'s contract).
        //
        // Both reconcilers run concurrently in a `thread::scope`: content
        // reconcile is mostly I/O (read/tokenize files), def reconcile is
        // CPU-bound (tree-sitter parse). Wall time = max(content, def)
        // instead of sum — saves ~2 s per drift-positive tick on a 78K-file
        // workspace where def reconcile alone took 2.8 s with applied=0.
        // Both functions take their own internal locks; the only shared state
        // is the FS itself (read-only walks tolerate parallelism).
        let ext_matched = state.ext_matched;
        let dir_owned = dir.to_string();
        let def_extensions_owned = definition_extensions.to_vec();
        let (content_outcome, def_outcome) = std::thread::scope(|threads| {
            let content_handle = content_drift.then(|| {
                threads.spawn(|| {
                    reconcile_content_index_with_disk_files_scoped(
                        index,
                        ext_matched,
                        walk_start_secs,
                        content_extensions,
                        Some(scope),
                    )
                })
            });
            let def_handle = threads.spawn(|| {
                def_index.as_ref().map(|definition_index| {
                    definitions::reconcile_definition_index_with_scope(
                        definition_index,
                        &dir_owned,
                        &def_extensions_owned,
                        respect_git_exclude,
                        Some(&angular_definition_paths),
                        Some(scope),
                    )
                })
            });
            // unwrap_or — a panicked reconcile worker should not crash the
            // rescan thread; treat it as a no-op so the next tick retries.
            (
                content_handle
                    .map(|handle| handle.join().unwrap_or((0, 0, 0)))
                    .unwrap_or((0, 0, 0)),
                def_handle.join().unwrap_or(None),
            )
        });
        let (applied_added, applied_modified, applied_removed) = content_outcome;
        let definition_changed = def_outcome
            .map(|(a, m, r)| a + m + r > 0)
            .unwrap_or(false);
        // Schedule autosave from applied content changes, not merely detected
        // content drift. If content tokenization failed, the old content snapshot
        // is intentionally kept in memory and should not be checkpointed as the
        // new baseline. Definition reconcile is different: a dirty file that
        // fails to parse can still remove stale definitions and advance the def
        // watermark, so any reported def delta must also be persisted.
        let content_changed = applied_added + applied_modified + applied_removed > 0;
        if content_changed {
            crate::mcp::handlers::schedule_watcher_trigram(index, trigram_build_gate);
        }
        index_changed = content_changed || definition_changed;
        if index_changed {
            autosave_dirty.store(true, Ordering::Relaxed);
        }
    }

    if drift_detected {
        stats.periodic_rescan_drift_events.fetch_add(1, Ordering::Relaxed);
        warn!(
            content_added,
            content_removed,
            content_modified,
            file_index_added,
            file_index_removed,
            angular_definition_drift,
            definition_source_drift,
            "periodic rescan detected drift — notify event stream missed at least one event"
        );
    } else {
        debug!(
            ext_files = ext_files_len,
            all_files = all_files_len,
            "periodic rescan: no drift"
        );
    }

    RescanOutcome {
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
        content_added,
        content_removed,
        content_modified,
        file_index_added,
        file_index_removed,
        drift_detected,
        index_changed,
    }
}

/// Minimum allowed value of `--rescan-interval-sec`. Values below are
/// silently raised in [`start_periodic_rescan`] so a typo cannot
/// schedule a self-DoS on a large workspace (a single tick walks the
/// whole tree).
pub(crate) const MIN_RESCAN_INTERVAL_SEC: u64 = 10;

/// Granularity of the shutdown-poll inside the rescan sleep loop.
/// Small enough to keep workspace-switch latency low, large enough to
/// keep idle CPU at zero. The thread checks `watcher_generation`
/// every tick.
const RESCAN_SHUTDOWN_POLL: Duration = Duration::from_millis(500);

/// Spawn the periodic-rescan fail-safe thread (Phase 3 of the rollout
/// in `docs/todo_approved_2026-04-21_watcher-periodic-rescan.md`).
///
/// Ticks [`periodic_rescan_once`] on `interval_sec` (clamped to
/// [`MIN_RESCAN_INTERVAL_SEC`]). Sleeps in [`RESCAN_SHUTDOWN_POLL`]
/// slices so workspace switches (`watcher_generation` bump) cause the
/// thread to exit within ~500 ms instead of waiting for a full
/// interval. Idempotent: safe to spawn alongside the live notify
/// event loop — drift is rare on the happy path and produces no
/// extra index work (internal fast paths bail out).
///
/// Returns immediately after spawning; the join handle is dropped on
/// purpose (the thread self-terminates on generation change, mirroring
/// the watcher event loop's shutdown contract).
#[allow(clippy::too_many_arguments)]
pub fn start_periodic_rescan(
    index: Arc<RwLock<ContentIndex>>,
    def_index: Option<Arc<RwLock<DefinitionIndex>>>,
    file_index: Arc<RwLock<Option<FileIndex>>>,
    file_index_dirty: Arc<AtomicBool>,
    dir: PathBuf,
    content_extensions: Vec<String>,
    definition_extensions: Vec<String>,
    interval_sec: u64,
    watcher_generation: Arc<AtomicU64>,
    my_generation: u64,
    index_epoch: Arc<AtomicU64>,
    stats: Arc<WatcherStats>,
    respect_git_exclude: bool,
    autosave_dirty: Arc<AtomicBool>,
    trigram_build_gate: Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
    content_terminal: Arc<AtomicBool>,
    def_terminal: Arc<AtomicBool>,
    build_in_progress: [Arc<AtomicBool>; 2],
) {
    let effective = interval_sec.max(MIN_RESCAN_INTERVAL_SEC);
    if effective != interval_sec {
        warn!(
            requested = interval_sec,
            effective,
            min = MIN_RESCAN_INTERVAL_SEC,
            "periodic rescan interval clamped to minimum"
        );
    }
    let dir_str = clean_path(&dir.to_string_lossy());
    let scope = code_xray::IndexMutationScope::for_worker(
        &dir_str, Arc::clone(&watcher_generation), my_generation,
    );
    info!(dir = %dir_str, interval_sec = effective, "periodic rescan thread starting");

    std::thread::spawn(move || {
        if wait_for_initial_builds(
            &content_terminal,
            &def_terminal,
            [build_in_progress[0].as_ref(), build_in_progress[1].as_ref()],
            &watcher_generation,
            my_generation,
            RESCAN_SHUTDOWN_POLL,
            Duration::from_secs(300),
        ) == WaitOutcome::GenerationChanged {
            info!(my_generation, "periodic rescan generation changed during startup wait, exiting");
            return;
        }
        let interval = Duration::from_secs(effective);
        // Count the first interval from build completion, not process startup.
        loop {
            // Sleep in slices for prompt shutdown.
            let sleep_start = Instant::now();
            while sleep_start.elapsed() < interval {
                if watcher_generation.load(Ordering::Acquire) != my_generation {
                    info!(my_generation, "periodic rescan generation changed, exiting");
                    return;
                }
                std::thread::sleep(RESCAN_SHUTDOWN_POLL);
            }

            // Re-check after the sleep before doing real work.
            if watcher_generation.load(Ordering::Acquire) != my_generation {
                info!(my_generation, "periodic rescan generation changed, exiting");
                return;
            }

            let outcome = periodic_rescan_once_with_scope(
                &index,
                &def_index,
                &file_index,
                &file_index_dirty,
                &dir_str,
                &content_extensions,
                &definition_extensions,
                &stats,
                respect_git_exclude,
                &autosave_dirty,
                &trigram_build_gate,
                &scope,
            );
            if outcome.index_changed {
                index_epoch.fetch_add(1, Ordering::AcqRel);
            }
        }
    });
}

/// Reconcile content index with filesystem after loading from disk cache.
///
/// Walks the filesystem and compares with the in-memory index to find:
/// - **Added** files: exist on disk but not in `path_to_id` → tokenize and add
/// - **Modified** files: exist in both but `mtime > index.created_at` → re-tokenize
/// - **Deleted** files: exist in `path_to_id` but not on disk → remove
///
/// **Non-blocking:** Uses a 4-phase pattern:
/// - Phase 1: Walk filesystem (NO lock)
/// - Phase 2: Determine changes (READ lock — instant)
/// - Phase 3: Tokenize all new/modified files (NO lock)
/// - Phase 4: batch_purge + apply (WRITE lock — brief)
///
/// Uses a 2-second safety margin on `created_at` to handle clock precision.
#[cfg(test)]
fn reconcile_content_index(
    index: &Arc<RwLock<ContentIndex>>,
    dir: &str,
    extensions: &[String],
    respect_git_exclude: bool,
) -> (usize, usize, usize) {
    reconcile_content_index_with_scope(
        index, dir, extensions, respect_git_exclude,
        &code_xray::IndexMutationScope::for_root(dir),
    )
}

fn reconcile_content_index_with_scope(
    index: &Arc<RwLock<ContentIndex>>,
    dir: &str,
    extensions: &[String],
    respect_git_exclude: bool,
    scope: &code_xray::IndexMutationScope,
) -> (usize, usize, usize) {
    // Capture walk start time BEFORE the walk so files modified during the
    // walk/tokenize phases remain eligible for the next reconciliation.
    let walk_start = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or(std::time::Duration::ZERO)
        .as_secs();
    let dir_state = scan_dir_state(dir, extensions, respect_git_exclude);
    reconcile_content_index_with_disk_files_scoped(index, dir_state.ext_matched, walk_start, extensions, Some(scope))
}

/// Same as [`reconcile_content_index`] but consumes a pre-built `disk_files`
/// snapshot instead of walking the filesystem itself.
///
/// Used by [`periodic_rescan_once`] to avoid a redundant walk: that path
/// already produced a fresh `DirState` for drift detection. Caller MUST pass:
/// - `disk_files` produced by [`scan_dir_state`] using the SAME extensions and
///   `respect_git_exclude` flag the content index was built with (otherwise
///   files visible to the build path will look "deleted" here);
/// - `walk_start` captured BEFORE the walk producing `disk_files` (this value
///   is stored in `idx.created_at` only when no already-indexed file fails
///   tokenization, to bound the next rescan's mtime threshold).
#[cfg(test)]
pub(crate) fn reconcile_content_index_with_disk_files(
    index: &Arc<RwLock<ContentIndex>>,
    disk_files: HashMap<PathBuf, SystemTime>,
    walk_start: u64,
    expected_extensions: &[String],
) -> (usize, usize, usize) {
    reconcile_content_index_with_disk_files_scoped(index, disk_files, walk_start, expected_extensions, None)
}

fn reconcile_content_index_with_disk_files_scoped(
    index: &Arc<RwLock<ContentIndex>>,
    disk_files: HashMap<PathBuf, SystemTime>,
    walk_start: u64,
    expected_extensions: &[String],
    scope: Option<&code_xray::IndexMutationScope>,
) -> (usize, usize, usize) {
    let start = std::time::Instant::now();
    let disk_files = &disk_files;
    let disk_files_by_key = content_files_by_key(disk_files);

    let scanned = disk_files.len();

    // ── Phase 2: Determine changes (READ LOCK — instant) ──
    let (to_tokenize, to_remove, purge_ids, added, modified) = match index.read() {
        Ok(idx) => {
            if idx.extensions != expected_extensions || scope.is_some_and(|scope| !scope.matches(&idx.root)) {
                debug!("Discarding content reconciliation after extension scope changed");
                return (0, 0, 0);
            }
            let threshold = UNIX_EPOCH + Duration::from_secs(idx.created_at.saturating_sub(2));

            let mut to_tokenize: Vec<PathBuf> = Vec::new();
            let mut to_remove: Vec<PathBuf> = Vec::new();
            let mut purge_ids: HashSet<u32> = HashSet::new();
            let mut added = 0usize;
            let mut modified = 0usize;

            if let Some(ref p2id) = idx.path_to_id {
                // Check for new and modified files
                for (path_key, (path, mtime)) in &disk_files_by_key {
                    if content_file_id(p2id, path_key).is_some() {
                        // Existing file: decide whether it should be retokenized.
                        // Do not add its file_id to purge_ids here; purge is safe
                        // only after Phase 3 successfully produces replacement
                        // tokens for this path.
                        if *mtime > threshold {
                            to_tokenize.push((*path).clone());
                            modified += 1;
                        }
                    } else {
                        // New file
                        to_tokenize.push((*path).clone());
                        added += 1;
                    }
                }

                // Check for deleted files
                for (path_key, &fid) in p2id.iter() {
                    if !disk_files_by_key.contains_key(&content_path_key(path_key)) {
                        to_remove.push(path_key.clone());
                        purge_ids.insert(fid);
                    }
                }
            }

            (to_tokenize, to_remove, purge_ids, added, modified)
        }
        Err(e) => {
            error!(error = %e, "Failed to read content index for reconciliation");
            return (0, 0, 0);
        }
    };
    // READ lock released here

    let removed = to_remove.len();

    if to_tokenize.is_empty() && to_remove.is_empty() {
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        info!(
            scanned,
            elapsed_ms = format_args!("{:.1}", elapsed_ms),
            "Content index reconciliation: all files up to date"
        );
        return (0, 0, 0);
    }

    // ── Phase 3: Tokenize all new/modified files (NO LOCK) ──
    // During this phase, MCP requests work normally on the old index data.
    let mut failed_paths = Vec::new();
    let tokenized: Vec<TokenizedFileResult> = to_tokenize.iter()
        .filter_map(|path| {
            let result = tokenize_file_standalone(path);
            if result.is_none() {
                failed_paths.push(path);
            }
            result
        })
        .collect();

    // ── Phase 4: Apply under WRITE LOCK (targeted purge + ~0.1ms × N insert) ──
    #[cfg(test)]
    if scope.is_some() {
        let paths = tokenized.iter().map(|result| result.path.clone()).collect::<Vec<_>>();
        wait_at_definition_update_before_write_hook(&paths);
    }
    let mut applied_added = 0usize;
    let mut applied_modified = 0usize;
    match index.write() {
        Ok(mut idx) => {
            let idx = &mut *idx;
            if idx.extensions != expected_extensions || scope.is_some_and(|scope| !scope.matches(&idx.root)) {
                debug!("Discarding prepared content reconciliation after extension scope changed");
                return (0, 0, 0);
            }
            let has_failed_indexed_files = idx.path_to_id.as_ref().is_some_and(|p2id| {
                failed_paths.iter().any(|path| content_file_id(p2id, path).is_some())
            });
            if !idx.file_tokens_authoritative {
                idx.file_tokens.clear();
            }
            if idx.file_tokens_authoritative && idx.file_tokens.is_empty() {
                // Reconciliation can run immediately after startup on an index
                // loaded from disk. Build the derived reverse map at this mutable
                // gateway instead of in generic read-only load paths.
                idx.rebuild_file_tokens();
            }
            let mut purge_ids = purge_ids;
            if let Some(ref p2id) = idx.path_to_id {
                // Modified files are added to purge_ids only after tokenization
                // succeeds. If read/tokenize fails, keep old postings/counts so
                // the index remains internally consistent and future rescans can
                // retry without having hidden a known file from search.
                for result in &tokenized {
                    if let Some(fid) = content_file_id(p2id, &result.path) {
                        purge_ids.insert(fid);
                        applied_modified += 1;
                    } else {
                        applied_added += 1;
                    }
                }
            }
            let previous_vocab_len = idx.index.len();
            let mut touched_tokens = Vec::new();

            // Batch purge stale postings through file_tokens when available.
            // The set contains deleted files plus modified files that have a
            // successful replacement tokenization ready to insert.
            if !purge_ids.is_empty() {
                for &fid in &purge_ids {
                    let old_count = if (fid as usize) < idx.file_token_counts.len() {
                        idx.file_token_counts[fid as usize] as u64
                    } else {
                        0u64
                    };
                    idx.total_tokens = idx.total_tokens.saturating_sub(old_count);
                }
                touched_tokens = batch_purge_files(
                    &mut idx.index,
                    &mut idx.file_tokens,
                    &idx.file_token_counts,
                    &purge_ids,
                );
            }

            // Process removed files: update path_to_id, zero token counts,
            // tombstone the files[] slot (see comment in update_content_index).
            for path in &to_remove {
                let fid = idx.path_to_id.as_ref()
                    .and_then(|p2id| p2id.get(&crate::path_identity_key(path)).copied());
                if let Some(fid) = fid {
                    if (fid as usize) < idx.file_token_counts.len() {
                        idx.file_token_counts[fid as usize] = 0;
                    }
                    if (fid as usize) < idx.files.len() {
                        idx.files[fid as usize].clear();
                    }
                    if let Some(ref mut p2id) = idx.path_to_id {
                        p2id.remove(&crate::path_identity_key(path));
                    }
                }
            }

            // Apply pre-tokenized results after purge. New files append file_ids;
            // modified files reuse the file_id whose stale postings were purged.
            let maintain_file_tokens = idx.file_tokens_authoritative;
            for result in tokenized {
                touched_tokens.extend(apply_tokenized_file(idx, result, maintain_file_tokens));
            }

            shrink_if_oversized_targeted(idx, &touched_tokens);

            if applied_added > 0 || applied_modified > 0 || removed > 0 {
                idx.publication_generation = idx.publication_generation.wrapping_add(1);
                // Partial progress is safe to persist, but must not move the
                // shared threshold past a file whose old postings we retained.
                // Failed additions remain absent from path_to_id and retry
                // regardless of mtime, so they do not need to hold this back.
                if !has_failed_indexed_files {
                    idx.created_at = walk_start;
                }
                update_trigram_membership(idx, previous_vocab_len, &touched_tokens);
            }

            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

            if applied_added > 0 || applied_modified > 0 || removed > 0 {
                info!(
                    scanned,
                    added = applied_added,
                    modified = applied_modified,
                    removed,
                    detected_added = added,
                    detected_modified = modified,
                    elapsed_ms = format_args!("{:.1}", elapsed_ms),
                    "Content index reconciliation complete (non-blocking)"
                );
            } else if added > 0 || modified > 0 {
                info!(
                    scanned,
                    detected_added = added,
                    detected_modified = modified,
                    elapsed_ms = format_args!("{:.1}", elapsed_ms),
                    "Content index reconciliation: changes detected but no files tokenized"
                );
            } else {
                info!(
                    scanned,
                    elapsed_ms = format_args!("{:.1}", elapsed_ms),
                    "Content index reconciliation: all files up to date"
                );
            }

            crate::index::log_memory(&format!(
                "watcher: content reconciliation non-blocking (scanned={}, added={}, modified={}, removed={}, detected_added={}, detected_modified={}, {:.0}ms)",
                scanned, applied_added, applied_modified, removed, added, modified, elapsed_ms
            ));
        }
        Err(e) => {
            error!(error = %e, "Failed to acquire content index write lock for reconciliation");
            return (0, 0, 0);
        }
    }

    (applied_added, applied_modified, removed)
}

#[cfg(test)]
#[path = "watcher_tests.rs"]
mod tests;
