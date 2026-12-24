//! MCP server startup and configuration.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use tracing::{info, warn};

use crate::{
    load_content_index, find_content_index_for_dir,
    index_dir, ContentIndex, TrigramIndex,
};
use crate::definitions;
use crate::git::cache::GitHistoryCache;
use crate::mcp;

use super::args::ServeArgs;
#[cfg(test)]
use super::args::ContentIndexArgs;

/// Compute thread budgets for content and definition cold builds during `serve`.
///
/// Without env overrides, the total budget equals `available_parallelism()`.
/// When both content and definitions need cold building simultaneously,
/// the budget is split so that the combined worker count does not substantially
/// exceed the number of logical cores.
///
/// Content walk is I/O-bound (benefits from many threads for async reads),
/// while definition parsing is CPU-bound (tree-sitter). The split favours
/// definitions slightly since content walk parallelism is usually limited
/// by disk throughput rather than core count.
///
/// Env overrides (values ≥ 1):
///   XRAY_CONTENT_THREADS  — override content build thread count
///   XRAY_DEFINITION_THREADS — override definition build thread count
///
/// When only one index needs a cold build, the other gets 0 (unused)
/// and the active one gets the full budget.
/// Pure budget computation — no I/O, no env reads, no logging.
/// Testable with arbitrary inputs.
fn compute_budget_split(
    total: usize,
    env_content: Option<usize>,
    env_def: Option<usize>,
    need_content_build: bool,
    need_def_build: bool,
) -> (usize, usize) {
    let content_threads = if !need_content_build {
        0
    } else if let Some(n) = env_content {
        n
    } else if need_def_build && env_def.is_none() {
        // Both need building — split the budget.
        // Content walk is I/O-bound; give it roughly half.
        // Definitions (CPU-bound parsing) get the rest.
        total.max(2) / 2
    } else {
        // Only content needs building, or def has explicit override — full budget.
        total
    };

    let def_threads = if !need_def_build {
        0
    } else if let Some(n) = env_def {
        n
    } else if need_content_build && env_content.is_none() {
        // Both need building — definitions get the remainder.
        let content_share = total.max(2) / 2;
        (total.saturating_sub(content_share)).max(1)
    } else {
        // Only def needs building, or content has explicit override — full budget.
        total
    };

    (content_threads, def_threads)
}

/// Read env overrides, compute budget, and log the result.
fn compute_thread_budget(
    need_content_build: bool,
    need_def_build: bool,
) -> (usize, usize) {
    let total = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);

    let env_content = std::env::var("XRAY_CONTENT_THREADS").ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n >= 1);
    let env_def = std::env::var("XRAY_DEFINITION_THREADS").ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n >= 1);

    let (content_threads, def_threads) = compute_budget_split(
        total, env_content, env_def, need_content_build, need_def_build,
    );

    crate::index::log_phase("threadBudget", &[
        ("availableParallelism", total.to_string()),
        ("contentThreads", content_threads.to_string()),
        ("definitionThreads", def_threads.to_string()),
        ("budgetAssumedContentBuild", need_content_build.to_string()),
        ("budgetAssumedDefBuild", need_def_build.to_string()),
        ("envContentThreads", env_content.map(|n| n.to_string()).unwrap_or_else(|| "auto".to_string())),
        ("envDefThreads", env_def.map(|n| n.to_string()).unwrap_or_else(|| "auto".to_string())),
    ]);

    (content_threads, def_threads)
}


pub fn cmd_serve(args: ServeArgs) {
    cmd_serve_with_index_dir(args, index_dir());
}

fn cmd_serve_with_index_dir(args: ServeArgs, idx_base: PathBuf) {
    mcp::server::run_server(build_context_with_index_dir(args, idx_base));
    crate::index::log_memory("serve: event loop exited");
}

pub(super) fn build_context(args: ServeArgs) -> mcp::handlers::HandlerContext {
    build_context_with_index_dir(args, index_dir())
}

fn build_context_with_index_dir(args: ServeArgs, idx_base: PathBuf) -> mcp::handlers::HandlerContext {
    let dir_str = args.dir.clone();
    // Flatten multi-value --ext: supports both ["rs", "md"] and ["rs,md"]
    let extensions: Vec<String> = args.ext.iter()
        .flat_map(|s| s.split(','))
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let exts_for_load = extensions.join(",");

    init_logging(&args, &dir_str, &exts_for_load, &idx_base);

    // ─── Workspace binding: determine BEFORE index building ───
    let extensions_vec: Vec<String> = exts_for_load.split(',').map(|s| s.to_string()).collect();
    let ws_binding = mcp::handlers::determine_initial_binding(&dir_str, &extensions_vec, args.respect_git_exclude);
    let is_unresolved = ws_binding.status == mcp::handlers::WorkspaceStatus::Unresolved;
    if is_unresolved {
        let reason = if std::path::Path::new(&ws_binding.dir).is_dir() {
            "no source files"
        } else {
            "directory does not exist"
        };
        warn!(target: "xray::startup", dir = %ws_binding.dir, reason, "workspace UNRESOLVED, skipping index build");
    }

    let workspace = Arc::new(RwLock::new(ws_binding));

    // ─── Async startup flags ───
    let content_ready = Arc::new(AtomicBool::new(false));
    let def_ready = Arc::new(AtomicBool::new(false));
    let content_build_terminal = Arc::new(AtomicBool::new(false));
    let def_build_terminal = Arc::new(AtomicBool::new(false));
    let file_index_dirty = Arc::new(AtomicBool::new(true));
    let content_building = Arc::new(AtomicBool::new(false));
    let def_building = Arc::new(AtomicBool::new(false));
    let index_epoch = Arc::new(AtomicU64::new(1));

    let primary_build_lock = acquire_or_wait_primary_build_lock(&dir_str, &idx_base, is_unresolved);

    // ─── Thread budget for cold builds ───
    // Compute BEFORE spawning build threads so both get a coordinated budget.
    // If a cache hit occurs, the budget is simply unused.
    let (content_thread_budget, def_thread_budget) = if is_unresolved {
        (0, 0)
    } else {
        compute_thread_budget(true, args.definitions)
    };

    let definition_load = if args.definitions {
        let workspace = Arc::clone(&workspace);
        let def_dir_str = dir_str.clone();
        let def_extensions = extensions.clone();
        let def_idx_base = idx_base.clone();
        let def_exts_for_load = exts_for_load.clone();
        let def_ready_for_load = Arc::clone(&def_ready);
        let def_build_terminal_for_load = Arc::clone(&def_build_terminal);
        let def_building_for_load = Arc::clone(&def_building);
        let def_respect_git_exclude = args.respect_git_exclude;
        Some(std::thread::spawn(move || {
            load_or_build_definition_index(
                &def_dir_str, &def_extensions, &def_idx_base, &def_exts_for_load,
                is_unresolved, true,
                &def_ready_for_load, &def_build_terminal_for_load, &def_building_for_load,
                def_respect_git_exclude,
                def_thread_budget,
                &workspace,
            )
        }))
    } else {
        None
    };

    // ─── Trigram rebuild gate: shared between startup warm-up, watcher edits,
    // and the grep handler's single-flight rebuild path. Constructed BEFORE
    // `load_or_build_content_index` so the warm-up thread it spawns can
    // serialise against any incoming `xray_edit` rebuilds via the same gate,
    // and reused unchanged when the `HandlerContext` is built below — the
    // identity of the `Arc<TrigramRebuildGate>` matters for single-flight
    // semantics, so the context must NOT construct a fresh one.
    let trigram_build_gate = Arc::new(crate::mcp::handlers::utils::TrigramRebuildGate::new());

    // ─── Content index: load from disk or build in background ───
    // Returns the effective `respect_git_exclude` resolved against any persisted
    // value on disk — see `resolve_respect_git_exclude` in `super`. This must be
    // used downstream (watcher, periodic rescan, HandlerContext) instead of the
    // raw CLI flag, otherwise long-running paths silently drop the user's
    // original opt-in (Bug 4 follow-up, 2026-04-24).
    let (index, effective_respect_content) = load_or_build_content_index(
        &dir_str, &exts_for_load, &extensions, &idx_base,
        is_unresolved, args.watch, args.respect_git_exclude,
        &content_ready, &content_build_terminal, &index_epoch,
        &trigram_build_gate,
    );

    // ─── Definition index: same async pattern ───
    let (def_index, def_extensions_vec, definition_reconcile_extensions, effective_respect_def) = if let Some(definition_load) = definition_load {
        match definition_load.join() {
            Ok(result) => result,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    } else {
        load_or_build_definition_index(
            &dir_str, &extensions, &idx_base, &exts_for_load,
            is_unresolved, false,
            &def_ready, &def_build_terminal, &def_building,
            args.respect_git_exclude,
            def_thread_budget,
            &workspace,
        )
    };

    let cache_hit_content = content_ready.load(Ordering::Acquire);
    let cache_hit_definitions = args.definitions && def_ready.load(Ordering::Acquire);
    let startup_mode = if is_unresolved {
        "unresolved"
    } else if cache_hit_content && (!args.definitions || cache_hit_definitions) {
        "hotLoad"
    } else if cache_hit_content || cache_hit_definitions {
        "mixed"
    } else {
        "coldBuild"
    };
    crate::index::log_phase("serveStartup", &[
        ("startupMode", startup_mode.to_string()),
        ("cacheHitContent", cache_hit_content.to_string()),
        ("cacheHitDefinitions", cache_hit_definitions.to_string()),
        ("definitionsEnabled", args.definitions.to_string()),
        ("watchEnabled", args.watch.to_string()),
    ]);

    // Pick the canonical effective value for watcher / periodic rescan /
    // HandlerContext. Content and definition indexes are normally built with
    // the same flag value; if they differ (exotic mixed-state on disk),
    // prefer the stricter `true` so excluded files do not leak back via the
    // walker. Both `resolve_respect_git_exclude` calls have already warned
    // about any persisted-vs-CLI mismatch.
    let effective_respect_git_exclude = effective_respect_content || effective_respect_def;
    if effective_respect_content != effective_respect_def {
        warn!(
            target: "xray::startup",
            content = effective_respect_content,
            definitions = effective_respect_def,
            chosen = effective_respect_git_exclude,
            "Content and definition indexes have different persisted respect_git_exclude values; using the stricter (true) for watcher / reindex paths. Run `xray index-content` and `xray index-definitions` to align them explicitly.",
        );
    }

    release_primary_build_lock_when_terminal(
        primary_build_lock,
        Arc::clone(&content_build_terminal),
        Arc::clone(&def_build_terminal),
        Arc::clone(&content_ready),
        Arc::clone(&def_ready),
        args.definitions,
    );

    // ─── File watcher ───
    let watcher_generation = Arc::new(AtomicU64::new(0));
    let watcher_stats = Arc::new(mcp::watcher::WatcherStats::new());
    let file_index = Arc::new(RwLock::new(None));
    let autosave_dirty = Arc::new(AtomicBool::new(false));
    if args.watch && !is_unresolved {
        let content_extensions = index.read().unwrap_or_else(|e| e.into_inner()).extensions.clone();
        let watch_dir = std::fs::canonicalize(&dir_str)
            .unwrap_or_else(|_| PathBuf::from(&dir_str));
        crate::index::log_memory("serve: starting watcher");
        if let Err(e) = mcp::watcher::start_watcher(
            Arc::clone(&index),
            def_index.as_ref().map(Arc::clone),
            watch_dir.clone(),
            content_extensions.clone(),
            definition_reconcile_extensions.clone(),
            args.debounce_ms,
            idx_base.clone(),
            Arc::clone(&content_build_terminal),
            Arc::clone(&def_build_terminal),
            Arc::clone(&file_index_dirty),
            Arc::clone(&watcher_generation),
            0, // initial generation
            Arc::clone(&index_epoch),
            Arc::clone(&watcher_stats),
            effective_respect_git_exclude,
            Arc::clone(&autosave_dirty),
            Arc::clone(&trigram_build_gate),
            [Arc::clone(&content_building), Arc::clone(&def_building)],
        ) {
            warn!(error = %e, "Failed to start file watcher");
        }

        // ─── Periodic rescan fail-safe (Phase 3) ───
        // Catches filesystem events that the OS-level `notify` watcher
        // dropped (best-effort on every platform — see
        // `docs/bug-reports/bug-2026-04-21-watcher-misses-new-files-both-indexes.md`).
        if let Some(interval) = mcp::watcher::periodic_rescan_interval(!args.no_periodic_rescan, args.rescan_interval_sec) {
            mcp::watcher::start_periodic_rescan(
                Arc::clone(&index),
                def_index.as_ref().map(Arc::clone),
                Arc::clone(&file_index),
                Arc::clone(&file_index_dirty),
                watch_dir,
                content_extensions,
                definition_reconcile_extensions,
                interval,
                Arc::clone(&watcher_generation),
                0,
                Arc::clone(&index_epoch),
                Arc::clone(&watcher_stats),
                effective_respect_git_exclude,
                Arc::clone(&autosave_dirty),
                Arc::clone(&trigram_build_gate),
                Arc::clone(&content_build_terminal),
                Arc::clone(&def_build_terminal),
                [Arc::clone(&content_building), Arc::clone(&def_building)],
            );
        }
    }

    // ─── Git history cache: background build ───
    let (git_cache, git_cache_ready) = build_git_cache_background(
        &dir_str,
        &idx_base,
        is_unresolved,
        &workspace,
        GitCacheReadiness {
            content_terminal: Arc::clone(&content_build_terminal),
            def_terminal: Arc::clone(&def_build_terminal),
            content_ready: Arc::clone(&content_ready),
            def_ready: Arc::clone(&def_ready),
            wait_for_def_terminal: args.definitions,
        },
    );

    // ─── Detect current branch ───
    let current_branch = crate::background_command("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(&dir_str)
        .output()
        .ok()
        .and_then(|o| if o.status.success() {
            String::from_utf8(o.stdout).ok().map(|s| s.trim().to_string())
        } else { None });

    if let Some(ref branch) = current_branch {
        info!(branch = %branch, "Detected current branch");
    }

    let max_response_bytes = if args.max_response_kb == 0 { 0 } else { args.max_response_kb * 1024 };

    let ctx = mcp::handlers::HandlerContext {
        index,
        def_index,
        workspace,
        server_ext: exts_for_load,
        metrics: args.metrics,
        index_base: idx_base,
        max_response_bytes,
        content_ready,
        def_ready,
        content_build_terminal: Arc::clone(&content_build_terminal),
        def_build_terminal,
        git_cache,
        git_cache_ready,
        current_branch,
        def_extensions: def_extensions_vec,
        file_index,
        file_index_generation: Arc::new(AtomicU64::new(0)),
        grep_extension_scope: Arc::default(),
        file_index_dirty: Arc::clone(&file_index_dirty),
        content_building,
        content_build_failure: Arc::new(RwLock::new(None)),
        def_building,
        index_epoch,
        watcher_generation,
        watch_enabled: args.watch,
        watch_debounce_ms: args.debounce_ms,
        respect_git_exclude: effective_respect_git_exclude,
        watcher_stats,
        periodic_rescan_enabled: !args.no_periodic_rescan,
        rescan_interval_sec: args.rescan_interval_sec,
        branch_name_cache: Arc::new(RwLock::new(std::collections::HashMap::new())),
        current_branch_cache: Arc::new(RwLock::new(std::collections::HashMap::new())),
        live_branch_probe_enabled: true,
        file_index_build_gate: Arc::new(crate::mcp::handlers::utils::FileIndexBuildGate::new()),
        trigram_build_gate: Arc::clone(&trigram_build_gate),
        autosave_dirty: Arc::clone(&autosave_dirty),
        policy_reminder_mode: crate::mcp::handlers::utils::policy_reminder_mode(),
        policy_reminder_state: Arc::new(
            crate::mcp::handlers::utils::PolicyReminderState::new(),
        ),
        updates: crate::mcp::updates::Session::from_env(index_dir()),
    };

    if !is_unresolved && !ctx.content_ready.load(Ordering::Acquire) {
        mcp::handlers::start_content_index_build(&ctx, content_thread_budget, content_build_terminal);
    }

    // Periodic memory + cache-size snapshot for leak diagnosis.
    // Interval via XRAY_MEM_SNAPSHOT_SEC (default 60, 0 = disabled).
    spawn_memory_snapshot_thread(
        Arc::clone(&ctx.index),
        ctx.def_index.as_ref().map(Arc::clone),
        Arc::clone(&ctx.git_cache),
        Arc::clone(&ctx.file_index),
        Arc::clone(&ctx.watcher_stats),
    );

    ctx
}

/// Spawn a background thread that emits one `memorySnapshot` phase log
/// every `XRAY_MEM_SNAPSHOT_SEC` seconds (default 60). Set to 0 to disable.
///
/// Captures: WS/peak/commit, per-cache entry counts, and uses `try_read`
/// so a stuck cache lock surfaces as `<locked>` instead of blocking the
/// diagnostic thread itself. Designed for leak triage — emit one line per
/// minute, correlate growth between consecutive lines to the cache that
/// changed.
#[allow(clippy::type_complexity)]
fn spawn_memory_snapshot_thread(
    index: Arc<RwLock<crate::ContentIndex>>,
    def_index: Option<Arc<RwLock<crate::definitions::DefinitionIndex>>>,
    git_cache: Arc<RwLock<Option<crate::git::cache::GitHistoryCache>>>,
    file_index: Arc<RwLock<Option<crate::FileIndex>>>,
    watcher_stats: Arc<crate::mcp::watcher::WatcherStats>,
) {
    let interval_secs: u64 = std::env::var("XRAY_MEM_SNAPSHOT_SEC")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);
    if interval_secs == 0 {
        return;
    }

    if let Err(e) = std::thread::Builder::new()
        .name("xray-mem-snapshot".to_string())
        .spawn(move || {
            // Stagger first snapshot so it lands after warmup, not during.
            std::thread::sleep(Duration::from_secs(interval_secs));
            loop {
                emit_memory_snapshot(&index, &def_index, &git_cache, &file_index, &watcher_stats);
                std::thread::sleep(Duration::from_secs(interval_secs));
            }
        })
    {
        warn!(error = %e, "Failed to spawn xray-mem-snapshot thread; diagnostics disabled");
    }
}

#[allow(clippy::type_complexity)]
fn emit_memory_snapshot(
    index: &Arc<RwLock<crate::ContentIndex>>,
    def_index: &Option<Arc<RwLock<crate::definitions::DefinitionIndex>>>,
    git_cache: &Arc<RwLock<Option<crate::git::cache::GitHistoryCache>>>,
    file_index: &Arc<RwLock<Option<crate::FileIndex>>>,
    watcher_stats: &Arc<crate::mcp::watcher::WatcherStats>,
) {
    use std::sync::atomic::Ordering;

    let mut fields: Vec<(&str, String)> = Vec::with_capacity(20);

    // Memory (Windows only — log_memory body, repeated here so values land
    // in the same phase line for easy correlation).
    let mem = crate::index::get_process_memory_info();
    if let Some(ws) = mem.get("workingSetMB").and_then(|v| v.as_f64()) {
        fields.push(("wsMB", format!("{:.1}", ws)));
    }
    if let Some(p) = mem.get("peakWorkingSetMB").and_then(|v| v.as_f64()) {
        fields.push(("peakWsMB", format!("{:.1}", p)));
    }
    if let Some(c) = mem.get("commitMB").and_then(|v| v.as_f64()) {
        fields.push(("commitMB", format!("{:.1}", c)));
    }

    // Distinguish contention (`<locked>`) from poisoning (`<poisoned>`) — a
    // poisoned lock means some earlier writer panicked and the partial state
    // is questionable; we don't want that signal hidden behind normal
    // writer-contention output.
    use std::sync::TryLockError;
    fn lock_marker<T>(e: TryLockError<T>) -> &'static str {
        match e {
            TryLockError::WouldBlock => "<locked>",
            TryLockError::Poisoned(_) => "<poisoned>",
        }
    }

    // ContentIndex — try_read so a stuck write-lock surfaces clearly.
    match index.try_read() {
        Ok(idx) => {
            fields.push(("contentTokens", idx.index.len().to_string()));
            fields.push(("contentFiles", idx.files.len().to_string()));
            fields.push(("trigramKeys", idx.trigram.trigram_map.len().to_string()));
            fields.push(("trigramTokens", idx.trigram.tokens.len().to_string()));
            fields.push(("trigramDirty", idx.trigram_dirty.to_string()));
        }
        Err(e) => {
            fields.push(("contentIndex", lock_marker(e).to_string()));
        }
    }

    // DefinitionIndex.
    if let Some(def) = def_index.as_ref() {
        match def.try_read() {
            Ok(d) => {
                fields.push(("defCount", d.definitions.len().to_string()));
                fields.push(("defFiles", d.files.len().to_string()));
            }
            Err(e) => {
                fields.push(("defIndex", lock_marker(e).to_string()));
            }
        }
    }

    // GitHistoryCache.
    match git_cache.try_read() {
        Ok(g) => match g.as_ref() {
            Some(c) => {
                fields.push(("gitCommits", c.commits.len().to_string()));
                fields.push(("gitFiles", c.file_commits.len().to_string()));
                fields.push(("gitAuthors", c.authors.len().to_string()));
                fields.push(("gitSubjectsBytes", c.subjects.len().to_string()));
            }
            None => {
                fields.push(("gitCache", "absent".to_string()));
            }
        },
        Err(e) => {
            fields.push(("gitCache", lock_marker(e).to_string()));
        }
    }

    // FileIndex.
    match file_index.try_read() {
        Ok(f) => match f.as_ref() {
            Some(fi) => {
                fields.push(("fileIndexEntries", fi.entries.len().to_string()));
            }
            None => {
                fields.push(("fileIndex", "absent".to_string()));
            }
        },
        Err(e) => {
            fields.push(("fileIndex", lock_marker(e).to_string()));
        }
    }

    // Watcher counters — monotonic, snapshot raw values.
    fields.push((
        "watcherEvents",
        watcher_stats.events_total.load(Ordering::Relaxed).to_string(),
    ));
    fields.push((
        "watcherEmptyPaths",
        watcher_stats
            .events_empty_paths
            .load(Ordering::Relaxed)
            .to_string(),
    ));
    fields.push((
        "watcherErrors",
        watcher_stats.events_errors.load(Ordering::Relaxed).to_string(),
    ));
    fields.push((
        "rescanTotal",
        watcher_stats
            .periodic_rescan_total
            .load(Ordering::Relaxed)
            .to_string(),
    ));
    fields.push((
        "rescanDrift",
        watcher_stats
            .periodic_rescan_drift_events
            .load(Ordering::Relaxed)
            .to_string(),
    ));

    crate::index::log_phase("memorySnapshot", &fields);
}

fn init_logging(args: &ServeArgs, dir_str: &str, exts_for_load: &str, idx_base: &Path) {
    let log_level = match args.log_level.as_str() {
        "error" => tracing::Level::ERROR,
        "warn" => tracing::Level::WARN,
        "debug" => tracing::Level::DEBUG,
        "trace" => tracing::Level::TRACE,
        _ => tracing::Level::INFO,
    };
    tracing_subscriber::fmt()
        .with_max_level(log_level)
        .with_target(true)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    info!(dir = %dir_str, ext = %exts_for_load, "Starting MCP server");

    // Enable debug logging if --debug-log was passed
    if args.debug_log {
        crate::index::enable_debug_log(idx_base, dir_str);
    }
    crate::index::log_memory("serve: startup");

    // Log CWD and canonical dir for debugging dir-agnostic mode
    let cwd = std::env::current_dir().map(|p| crate::clean_path(&p.to_string_lossy())).unwrap_or_else(|_| "<unknown>".to_string());
    let canonical_dir = std::fs::canonicalize(dir_str).map(|p| crate::clean_path(&p.to_string_lossy())).unwrap_or_else(|_| dir_str.to_string());
    info!(target: "xray::startup", dir = ?dir_str, cwd = %cwd, canonical = %canonical_dir, "server starting");
}

const PRIMARY_BUILD_LOCK_POLL_INTERVAL: Duration = Duration::from_millis(250);
const PRIMARY_BUILD_LOCK_STALE_AFTER: Duration = Duration::from_secs(60 * 60);
const PRIMARY_BUILD_LOCK_OWNER_RECHECK_INTERVAL: Duration = Duration::from_secs(5);

struct PrimaryBuildLock {
    path: PathBuf,
    acquired_at: Instant,
}

impl Drop for PrimaryBuildLock {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            warn!(path = %self.path.display(), error = %e, "Failed to remove primary build lock");
        }
    }
}

struct BackgroundBuildStateGuard {
    building: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    terminal: Arc<AtomicBool>,
    completed: bool,
}

impl BackgroundBuildStateGuard {
    fn start(
        building: Arc<AtomicBool>,
        ready: Arc<AtomicBool>,
        terminal: Arc<AtomicBool>,
    ) -> Self {
        building.store(true, Ordering::Release);
        Self {
            building,
            ready,
            terminal,
            completed: false,
        }
    }

    fn mark_not_building(&self) {
        self.building.store(false, Ordering::Release);
    }

    fn complete_ready(&mut self) {
        self.mark_not_building();
        self.ready.store(true, Ordering::Release);
        self.terminal.store(true, Ordering::Release);
        self.completed = true;
    }

    fn complete_failed(&mut self) {
        self.mark_not_building();
        self.terminal.store(true, Ordering::Release);
        self.completed = true;
    }
}

impl Drop for BackgroundBuildStateGuard {
    fn drop(&mut self) {
        if !self.completed {
            self.complete_failed();
        }
    }
}

fn spawn_background_build<F>(
    panic_phase_name: &'static str,
    building: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    terminal: Arc<AtomicBool>,
    build: F,
) where
    F: FnOnce(&mut BackgroundBuildStateGuard) + Send + 'static,
{
    std::thread::spawn(move || {
        let panic_start = Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut build_state = BackgroundBuildStateGuard::start(building, ready, terminal);
            build(&mut build_state);
        }));

        if let Err(payload) = result {
            log_background_build_panic(panic_phase_name, payload.as_ref(), panic_start.elapsed());
        }
    });
}

fn log_background_build_panic(
    phase_name: &'static str,
    payload: &(dyn std::any::Any + Send),
    elapsed: Duration,
) {
    let panic_message = if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_string()
    };

    warn!(phase = phase_name, panic = %panic_message, "Background index build panicked");
    crate::index::log_phase(phase_name, &[
        ("panic", "true".to_string()),
        ("panicMessage", panic_message),
        ("elapsedMs", crate::index::format_duration_ms(elapsed)),
    ]);
}

// The gate is root-scoped rather than extension-scoped: duplicate MCP clients
// cold-starting the same workspace contend for the same disk and CPU budget.
fn primary_build_lock_path(dir_str: &str, idx_base: &Path) -> PathBuf {
    let mut path = crate::index::index_path_for(dir_str, idx_base);
    path.set_extension("primary-build.lock");
    path
}

fn try_create_primary_build_lock(path: &Path) -> std::io::Result<Option<PrimaryBuildLock>> {
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut file) => {
            use std::io::Write;
            let _ = writeln!(file, "pid={}", std::process::id());
            let _ = writeln!(file, "createdAt={:?}", std::time::SystemTime::now());
            Ok(Some(PrimaryBuildLock { path: path.to_path_buf(), acquired_at: Instant::now() }))
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
        Err(e) => Err(e),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrimaryBuildLockRemovalReason {
    AbandonedOwner { owner_pid: u32 },
    StaleAge,
}

impl PrimaryBuildLockRemovalReason {
    fn owner_pid(self) -> Option<u32> {
        match self {
            PrimaryBuildLockRemovalReason::AbandonedOwner { owner_pid } => Some(owner_pid),
            PrimaryBuildLockRemovalReason::StaleAge => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            PrimaryBuildLockRemovalReason::AbandonedOwner { .. } => "abandonedOwner",
            PrimaryBuildLockRemovalReason::StaleAge => "staleAge",
        }
    }
}

#[derive(Default)]
struct PrimaryBuildLockStaleChecker {
    last_owner_probe: Option<PrimaryBuildLockOwnerProbe>,
}

#[derive(Clone, Copy)]
struct PrimaryBuildLockOwnerProbe {
    owner_pid: u32,
    lock_generation: PrimaryBuildLockGeneration,
    checked_at: Instant,
    result: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PrimaryBuildLockGeneration {
    modified: Option<std::time::SystemTime>,
    len: u64,
    contents_hash: u64,
}

impl PrimaryBuildLockStaleChecker {
    fn remove_if_stale_with_liveness(
        &mut self,
        path: &Path,
        mut owner_is_alive: impl FnMut(u32) -> Option<bool>,
    ) -> bool {
        let removed = remove_stale_primary_build_lock_with_liveness(path, |owner_pid, lock_generation| {
            self.cached_owner_liveness(owner_pid, lock_generation, &mut owner_is_alive)
        });
        if removed {
            self.clear_owner_probe();
        }
        removed
    }

    fn clear_owner_probe(&mut self) {
        self.last_owner_probe = None;
    }

    fn cached_owner_liveness(
        &mut self,
        owner_pid: u32,
        lock_generation: PrimaryBuildLockGeneration,
        owner_is_alive: &mut impl FnMut(u32) -> Option<bool>,
    ) -> Option<bool> {
        if let Some(probe) = self.last_owner_probe
            && probe.owner_pid == owner_pid
            && probe.lock_generation == lock_generation
            && probe.checked_at.elapsed() < PRIMARY_BUILD_LOCK_OWNER_RECHECK_INTERVAL
        {
            return probe.result;
        }

        let result = owner_is_alive(owner_pid);
        self.last_owner_probe = Some(PrimaryBuildLockOwnerProbe {
            owner_pid,
            lock_generation,
            checked_at: Instant::now(),
            result,
        });
        result
    }
}

fn primary_build_lock_generation(
    metadata: &std::fs::Metadata,
    contents: Option<&str>,
) -> PrimaryBuildLockGeneration {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    contents.hash(&mut hasher);
    PrimaryBuildLockGeneration {
        modified: metadata.modified().ok(),
        len: metadata.len(),
        contents_hash: hasher.finish(),
    }
}

fn parse_primary_build_lock_owner_pid(contents: &str) -> Option<u32> {
    contents.lines().find_map(|line| {
        let value = line.strip_prefix("pid=")?.trim();
        value.parse::<u32>().ok()
    })
}

fn primary_build_lock_removal_reason(
    contents: Option<&str>,
    age: Option<Duration>,
    mut owner_is_alive: impl FnMut(u32) -> Option<bool>,
) -> Option<PrimaryBuildLockRemovalReason> {
    if let Some(owner_pid) = contents.and_then(parse_primary_build_lock_owner_pid)
        && owner_is_alive(owner_pid) == Some(false)
    {
        return Some(PrimaryBuildLockRemovalReason::AbandonedOwner { owner_pid });
    }

    // Keep the age fallback as a conservative last resort for pre-PID, corrupt,
    // or otherwise unverifiable lock files.
    match age {
        Some(age) if age >= PRIMARY_BUILD_LOCK_STALE_AFTER => {
            Some(PrimaryBuildLockRemovalReason::StaleAge)
        }
        _ => None,
    }
}

fn primary_build_lock_owner_is_alive(pid: u32) -> Option<bool> {
    if pid == std::process::id() {
        return Some(true);
    }

    platform_process_is_alive(pid)
}

#[cfg(windows)]
fn platform_process_is_alive(pid: u32) -> Option<bool> {
    let filter = format!("PID eq {}", pid);
    let output = crate::background_command("tasklist")
        .args(["/FI", filter.as_str(), "/FO", "CSV", "/NH"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Some(stdout.lines().any(|line| tasklist_csv_line_has_pid(line, pid)))
}

#[cfg(windows)]
fn tasklist_csv_line_has_pid(line: &str, pid: u32) -> bool {
    let Some(pid_field) = line.split("\",\"").nth(1) else {
        return false;
    };
    pid_field.trim_matches('"').trim() == pid.to_string()
}

#[cfg(unix)]
fn platform_process_is_alive(pid: u32) -> Option<bool> {
    if pid == 0 {
        return None;
    }

    let proc_dir = Path::new("/proc");
    if proc_dir.exists() {
        return Some(proc_dir.join(pid.to_string()).exists());
    }

    let pid_arg = pid.to_string();
    let status = crate::background_command("kill")
        .args(["-0", pid_arg.as_str()])
        .status()
        .ok()?;
    Some(status.success())
}

#[cfg(not(any(unix, windows)))]
fn platform_process_is_alive(_pid: u32) -> Option<bool> {
    None
}

fn remove_stale_primary_build_lock_with_liveness(
    path: &Path,
    mut owner_is_alive: impl FnMut(u32, PrimaryBuildLockGeneration) -> Option<bool>,
) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    let age = metadata.modified().ok().and_then(|modified| modified.elapsed().ok());
    let contents = std::fs::read_to_string(path).ok();
    let lock_generation = primary_build_lock_generation(&metadata, contents.as_deref());
    let Some(reason) = primary_build_lock_removal_reason(contents.as_deref(), age, |owner_pid| {
        owner_is_alive(owner_pid, lock_generation)
    })
    else {
        return false;
    };

    match std::fs::remove_file(path) {
        Ok(()) => {
            warn!(
                path = %path.display(),
                age_secs = ?age.map(|age| age.as_secs()),
                owner_pid = ?reason.owner_pid(),
                reason = reason.as_str(),
                "Removed primary build lock"
            );
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => {
            warn!(path = %path.display(), error = %e, "Failed to remove primary build lock");
            false
        }
    }
}


fn wait_for_peer_primary_build_lock_release(
    lock_path: &Path,
    stale_lock_checker: &mut PrimaryBuildLockStaleChecker,
) {
    wait_for_peer_primary_build_lock_release_with_liveness(
        lock_path,
        stale_lock_checker,
        primary_build_lock_owner_is_alive,
    )
}

fn wait_for_peer_primary_build_lock_release_with_liveness(
    lock_path: &Path,
    stale_lock_checker: &mut PrimaryBuildLockStaleChecker,
    mut owner_is_alive: impl FnMut(u32) -> Option<bool>,
) {
    while lock_path.exists() {
        if stale_lock_checker.remove_if_stale_with_liveness(lock_path, &mut owner_is_alive) {
            break;
        }
        std::thread::sleep(PRIMARY_BUILD_LOCK_POLL_INTERVAL);
    }
    stale_lock_checker.clear_owner_probe();
}

fn acquire_or_wait_primary_build_lock(
    dir_str: &str,
    idx_base: &Path,
    is_unresolved: bool,
) -> Option<PrimaryBuildLock> {
    if is_unresolved {
        return None;
    }

    let lock_path = primary_build_lock_path(dir_str, idx_base);
    let wait_start = Instant::now();
    let mut waited_on_peer = false;
    let mut stale_lock_checker = PrimaryBuildLockStaleChecker::default();
    loop {
        match try_create_primary_build_lock(&lock_path) {
            Ok(Some(lock)) => {
                crate::index::log_memory("serve: primary build lock acquired");
                crate::index::log_phase("primaryBuildLockAcquired", &[
                    ("primaryBuildLockWaitMs", crate::index::format_duration_ms(wait_start.elapsed())),
                    ("waitedOnPeer", waited_on_peer.to_string()),
                    ("path", crate::index::format_debug_path(&lock_path)),
                ]);
                return Some(lock);
            }
            Ok(None) => {
                waited_on_peer = true;
                crate::index::log_memory("serve: waiting for peer primary build lock");
                wait_for_peer_primary_build_lock_release(&lock_path, &mut stale_lock_checker);
                crate::index::log_memory("serve: peer primary build lock released");
            }
            Err(e) => {
                warn!(path = %lock_path.display(), error = %e, "Failed to create primary build lock; continuing without interprocess build gate");
                return None;
            }
        }
    }
}

fn release_primary_build_lock_when_terminal(
    lock: Option<PrimaryBuildLock>,
    content_terminal: Arc<AtomicBool>,
    def_terminal: Arc<AtomicBool>,
    content_ready: Arc<AtomicBool>,
    def_ready: Arc<AtomicBool>,
    wait_for_def_terminal: bool,
) {
    let Some(lock) = lock else {
        return;
    };

    std::thread::spawn(move || {
        while !primary_indexes_terminal_for_git_cache_rebuild(
            &content_terminal,
            &def_terminal,
            wait_for_def_terminal,
        ) {
            std::thread::sleep(PRIMARY_BUILD_LOCK_POLL_INTERVAL);
        }
        let held_elapsed = lock.acquired_at.elapsed();
        let primary_terminal_at = crate::index::debug_elapsed_ms().unwrap_or(0.0);
        crate::index::log_phase("primaryIndexesTerminal", &[
            ("primaryTerminalAtMs", format!("{:.1}", primary_terminal_at)),
            ("primaryBuildLockHeldMs", crate::index::format_duration_ms(held_elapsed)),
            ("contentReady", content_ready.load(Ordering::Acquire).to_string()),
            ("definitionsReady", def_ready.load(Ordering::Acquire).to_string()),
            ("contentTerminal", content_terminal.load(Ordering::Acquire).to_string()),
            ("definitionsTerminal", def_terminal.load(Ordering::Acquire).to_string()),
        ]);
        drop(lock);
        crate::index::log_memory("serve: primary build lock released");
    });
}


#[allow(clippy::too_many_arguments)]
fn load_or_build_content_index(
    dir_str: &str,
    exts_for_load: &str,
    extensions: &[String],
    idx_base: &Path,
    is_unresolved: bool,
    watch: bool,
    respect_git_exclude: bool,
    content_ready: &Arc<AtomicBool>,
    content_build_terminal: &Arc<AtomicBool>,
    index_epoch: &Arc<AtomicU64>,
    trigram_build_gate: &Arc<crate::mcp::handlers::utils::TrigramRebuildGate>,
) -> (Arc<RwLock<ContentIndex>>, bool) {
    // ─── Async startup: create empty indexes, start event loop immediately ───
    let empty_index = ContentIndex {
        root: dir_str.to_string(),
        format_version: 0,
        created_at: 0,
        max_age_secs: 86400,
        files: Vec::new(),
        index: HashMap::new(),
        file_tokens: Vec::new(),
        file_tokens_authoritative: false,
        total_tokens: 0,
        extensions: extensions.to_vec(),
        file_token_counts: Vec::new(),
        trigram: TrigramIndex::default(),
        trigram_dirty: false,
        trigram_generation: 0,
        publication_generation: 0,
        path_to_id: if watch { Some(HashMap::new()) } else { None },
        read_errors: 0,
        lossy_file_count: 0,
        worker_panics: 0,
        respect_git_exclude,
        hidden: false,
        no_ignore: false,
    };
    let index = Arc::new(RwLock::new(empty_index));

    // Default to the CLI flag; if a persisted index is loaded below, this is
    // upgraded to the persisted value via `resolve_respect_git_exclude` so the
    // caller (cmd_serve) threads the user's original opt-in into the watcher,
    // periodic rescan, and HandlerContext rather than silently dropping it.
    let mut effective_respect_git_exclude = respect_git_exclude;

    // Try fast load from disk (typically < 3s)
    // Skip if workspace is Unresolved — no point loading/building indexes for wrong directory.
    let start = Instant::now();
    let direct_load = if is_unresolved { None } else {
        match load_content_index(dir_str, exts_for_load, idx_base) {
            Ok(idx) => Some(idx),
            Err(e) => {
                crate::index::log_memory(&format!(
                    "serve: content direct load miss; trying fallback ({})",
                    e
                ));
                None
            }
        }
    };
    let load_method;
    let loaded = if direct_load.is_some() {
        load_method = "direct";
        direct_load
    } else {
        load_method = "fallback";
        let fallback = if is_unresolved { None } else {
            find_content_index_for_dir(dir_str, idx_base, extensions).unwrap_or_else(|err| {
                warn!(error = %err, "serve: existing content cache unusable; rebuilding with explicit server options");
                None
            })
        };
        if fallback.is_none() && !is_unresolved {
            crate::index::log_memory("serve: content fallback load miss; building");
        }
        fallback
    };

    if let Some(idx) = loaded {
        let load_elapsed = start.elapsed();
        let cache_age = format_cache_age(idx.created_at);
        let loaded_file_count = idx.live_file_count();
        let loaded_token_count = idx.index.len();
        let loaded_trigram_count = idx.trigram.trigram_map.len();
        // Resolve effective `respect_git_exclude` against persisted value:
        // prefer persisted (warn on mismatch) so long-running paths (watcher,
        // periodic rescan, MCP reindex) cannot silently flip the policy.
        effective_respect_git_exclude = super::resolve_respect_git_exclude(
            "serve/content",
            Some(idx.respect_git_exclude),
            respect_git_exclude,
        );
        info!(
            elapsed_ms = format_args!("{:.1}", load_elapsed.as_secs_f64() * 1000.0),
            files = idx.live_file_count(),
            tokens = idx.index.len(),
            cache_age = %cache_age,
            "Content index loaded from disk"
        );
        crate::index::log_memory(&format!(
            "serve: content loaded [{}] (files={}, tokens={}, trigrams={}, age={})",
            load_method, idx.live_file_count(), idx.index.len(),
            idx.trigram.trigram_map.len(), cache_age
        ));
        let post_load_start = Instant::now();
        let (mut idx, watch_index_elapsed) = if watch {
            let watch_index_start = Instant::now();
            let idx = mcp::watcher::build_watch_index_from(idx);
            (idx, watch_index_start.elapsed())
        } else {
            (idx, Duration::ZERO)
        };
        let shrink_start = Instant::now();
        idx.shrink_maps();
        let shrink_elapsed = shrink_start.elapsed();
        let publish_start = Instant::now();
        *index.write().unwrap_or_else(|e| e.into_inner()) = idx;
        crate::mcp::handlers::utils::record_content_index_publish(index_epoch);
        let publish_elapsed = publish_start.elapsed();
        // ── Trigram warm-up: phase-1 SYNCHRONOUS on this thread. ──
        // `start_warm_trigram_index` snapshots tokens under a brief read lock
        // BEFORE returning, then spawns the
        // long offline build in the background. This must happen before
        // `schedule_rebuild_file_tokens` below, because file_tokens rebuild
        // holds the `ContentIndex` write lock for ~3 s on a 76K-file
        // workspace; serializing the trigram phase-1 grab behind it added
        // ~3 s to `trigramWarmupReady` (measured 2026-05-02 on Shared).
        // After phase-1, the offline trigram build runs in parallel with
        // the file_tokens rebuild and the swap waits at most one write-lock
        // queue position behind file_tokens.
        crate::mcp::handlers::start_warm_trigram_index(&index, trigram_build_gate);
        // Warm `file_tokens` in background so the first user edit doesn't pay
        // the ~2.6 s rebuild cost under the watcher's exclusive write lock.
        // No-op when not in watch mode (`file_tokens_authoritative=false`).
        if watch {
            mcp::watcher::schedule_rebuild_file_tokens(Arc::clone(&index));
        }
        let post_load_elapsed = post_load_start.elapsed();
        crate::index::log_phase("contentReady", &[
            ("cacheHitContent", "true".to_string()),
            ("contentLoadMs", crate::index::format_duration_ms(load_elapsed)),
            ("contentPostLoadMs", crate::index::format_duration_ms(post_load_elapsed)),
            ("contentWatchIndexMs", crate::index::format_duration_ms(watch_index_elapsed)),
            ("contentShrinkMapsMs", crate::index::format_duration_ms(shrink_elapsed)),
            ("contentPublishMs", crate::index::format_duration_ms(publish_elapsed)),
            ("contentReadyAtMs", format!("{:.1}", crate::index::debug_elapsed_ms().unwrap_or(0.0))),
            ("contentFilesRead", loaded_file_count.to_string()),
            ("contentTokenCount", loaded_token_count.to_string()),
            ("contentTrigrams", loaded_trigram_count.to_string()),
            ("loadMethod", load_method.to_string()),
            ("cacheAge", cache_age),
        ]);
        content_ready.store(true, Ordering::Release);
        content_build_terminal.store(true, Ordering::Release);
        crate::index::log_memory("serve: content ready");

    } else if is_unresolved {
        content_build_terminal.store(true, Ordering::Release);
    }

    (index, effective_respect_git_exclude)
}

type LoadOrBuildDefinitionIndexResult = (
    Option<Arc<RwLock<definitions::DefinitionIndex>>>,
    Vec<String>,
    Vec<String>,
    bool,
);

fn publish_definition_index(
    target: &Arc<RwLock<definitions::DefinitionIndex>>,
    replacement: definitions::DefinitionIndex,
) {
    definitions::replace_live_definition_index(
        &mut target.write().unwrap_or_else(|error| error.into_inner()),
        replacement,
    );
}

fn start_definition_index_build(
    target: Arc<RwLock<definitions::DefinitionIndex>>,
    mut args: definitions::DefIndexArgs,
    index_base: PathBuf,
    workspace: Arc<RwLock<mcp::handlers::WorkspaceBinding>>,
    building: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    terminal: Arc<AtomicBool>,
) {
    let ws = workspace.read().unwrap_or_else(|e| e.into_inner());
    args.dir = ws.dir.clone();
    let mut build_generation = ws.generation;
    // Reserve before spawning: a switch must not start a competing worker.
    building.store(true, Ordering::Release);
    drop(ws);
    let mut retry_cache: Option<definitions::DefinitionIndex> = None;
    spawn_background_build("definitionsBuildPanicked", building, ready, terminal, move |build_state| loop {
        info!(dir = %args.dir, "Building definition index in background...");
        crate::index::log_memory("def-build: starting");
        let build_start = Instant::now();
        let index_build_start = Instant::now();
        let cache_hit = retry_cache.is_some();
        let new_idx = retry_cache.take().unwrap_or_else(|| definitions::build_definition_index(&args));
        let index_build_elapsed = index_build_start.elapsed();
        crate::index::log_memory("def-build: finished");
        let save_start = Instant::now();
        let incomplete = new_idx.freshness_reason().is_some();
        let save_result = if cache_hit || incomplete { Ok(()) } else { definitions::save_definition_index(&new_idx, &index_base) };
        let save_elapsed = save_start.elapsed();
        let save_failed = if incomplete {
            // The cache format does not carry runtime coverage gaps.
            true
        } else if let Err(e) = save_result {
            warn!(error = %e, "Failed to save definition index to disk; keeping in-memory index");
            true
        } else {
            let exts_str = new_idx.extensions.join(",");
            let saved_path = definitions::definition_index_path_for(&new_idx.root, &exts_str, &index_base);
            crate::index::cleanup_stale_same_root_indexes(&index_base, &saved_path, &new_idx.root, "code-structure");
            false
        };

        // A failed save can leave a stale shard, so retain the fresh in-memory index.
        let def_count = new_idx.definitions.len();
        let file_count = new_idx.files.len();
        let call_count: usize = new_idx.method_calls.values().map(Vec::len).sum();
        let drop_reload_start = Instant::now();
        let mut new_idx = if save_failed || cache_hit {
            new_idx
        } else {
            drop(new_idx);
            crate::index::log_memory("serve: after drop(def build)");
            crate::index::force_mimalloc_collect();
            crate::index::log_memory("serve: after mi_collect (def)");
            definitions::load_definition_index(&args.dir, &args.ext, &index_base)
                .unwrap_or_else(|e| {
                    warn!(error = %e, "Failed to reload definition index from disk, rebuilding");
                    definitions::build_definition_index(&args)
                })
        };
        let drop_reload_elapsed = drop_reload_start.elapsed();
        if !save_failed {
            crate::index::log_memory("serve: after reload def from disk");
        }
        new_idx.shrink_maps();
        let mut current = target.write().unwrap_or_else(|e| e.into_inner());
        let ws = workspace.read().unwrap_or_else(|e| e.into_inner());
        if build_state.ready.load(Ordering::Acquire) {
            // A cache loaded by a later switch wins without changing its readiness.
            build_state.mark_not_building();
            build_state.terminal.store(true, Ordering::Release);
            build_state.completed = true;
            return;
        }
        if ws.generation != build_generation || !code_xray::path_eq(&ws.dir, &args.dir) {
            warn!(dir = %args.dir, generation = build_generation,
                "Discarding stale startup definition build; rebuilding current workspace");
            let directory_changed = !code_xray::path_eq(&args.dir, &ws.dir);
            args.dir = ws.dir.clone();
            build_generation = ws.generation;
            drop(ws);
            drop(current);
            if directory_changed {
                let extensions: Vec<String> = args.ext.split(',').map(str::to_string).collect();
                retry_cache = definitions::load_definition_index(&args.dir, &args.ext, &index_base).ok()
                    .or_else(|| definitions::find_definition_index_for_dir(&args.dir, &index_base, &extensions));
            }
            continue;
        }
        definitions::replace_live_definition_index(&mut current, new_idx);
        build_state.complete_ready();
        drop(ws);
        drop(current);
        let elapsed = build_start.elapsed();
        info!(
            elapsed_ms = format_args!("{:.1}", elapsed.as_secs_f64() * 1000.0),
            definitions = def_count, files = file_count,
            "Definition index ready (background build complete)"
        );
        crate::index::log_phase("definitionsReady", &[
            ("cacheHitDefinitions", cache_hit.to_string()),
            ("definitionsBuildMs", crate::index::format_duration_ms(index_build_elapsed)),
            ("definitionsSaveMs", crate::index::format_duration_ms(save_elapsed)),
            ("definitionsDropReloadMs", crate::index::format_duration_ms(drop_reload_elapsed)),
            ("definitionsTotalBuildMs", crate::index::format_duration_ms(elapsed)),
            ("definitionsReadyAtMs", format!("{:.1}", crate::index::debug_elapsed_ms().unwrap_or(0.0))),
            ("definitionsFilesParsed", file_count.to_string()),
            ("definitionsExtracted", def_count.to_string()),
            ("definitionsCallSites", call_count.to_string()),
        ]);
        crate::index::log_memory("serve: def ready");
        return;
    });
}

#[allow(clippy::too_many_arguments)]
fn load_or_build_definition_index(
    dir_str: &str,
    extensions: &[String],
    idx_base: &Path,
    exts_for_load: &str,
    is_unresolved: bool,
    definitions_enabled: bool,
    def_ready: &Arc<AtomicBool>,
    def_build_terminal: &Arc<AtomicBool>,
    def_building: &Arc<AtomicBool>,
    respect_git_exclude: bool,
    build_threads: usize,
    workspace: &Arc<RwLock<mcp::handlers::WorkspaceBinding>>,
) -> LoadOrBuildDefinitionIndexResult {
    // Use compile-time definition extensions based on enabled Cargo features
    let supported_def_langs = definitions::definition_extensions();
    let def_exts = supported_def_langs.iter()
        .filter(|lang| extensions.iter().any(|e| e.eq_ignore_ascii_case(lang)))
        .copied()
        .collect::<Vec<&str>>()
        .join(",");

    // Warn about unsupported extensions requested via --ext
    for ext in extensions {
        let has_parser = supported_def_langs.iter().any(|lang| lang.eq_ignore_ascii_case(ext));
        if !has_parser && ["cs", "ts", "tsx", "sql"].iter().any(|known| known.eq_ignore_ascii_case(ext)) {
            warn!(
                ext = %ext,
                compiled_parsers = ?supported_def_langs,
                "Extension '{}' requested via --ext but its parser is not compiled in this build. \
                 Rebuild with the appropriate feature flag (e.g., --features lang-csharp) to enable it.",
                ext
            );
        }
    }

    let def_exts = if def_exts.is_empty() {
        // No overlap between --ext and compiled parsers — fall back to first compiled parser
        // or "cs" if none are compiled (will produce empty index)
        if let Some(first) = supported_def_langs.first() {
            first.to_string()
        } else {
            "cs".to_string()
        }
    } else {
        def_exts
    };

    let definition_reconcile_extensions: Vec<String> = if definitions_enabled {
        def_exts.split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        Vec::new()
    };


    // Compute def_extensions for dynamic tool descriptions.
    // IMPORTANT: use the RAW intersection of --ext and definition_extensions(),
    // NOT the post-fallback def_exts. The fallback ("cs" when no overlap) is
    // for index building, but tool descriptions must reflect actual languages.
    // This matches what server.rs does for render_instructions in initialize.
    let server_exts_for_desc: Vec<&str> = exts_for_load.split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let def_extensions_vec: Vec<String> = if definitions_enabled {
        supported_def_langs.iter()
            .filter(|lang| server_exts_for_desc.iter().any(|e| e.eq_ignore_ascii_case(lang)))
            .map(|s| s.to_string())
            .collect()
    } else {
        Vec::new()
    };

    // Default to the CLI flag; persisted value (when an index loads) wins via
    // `resolve_respect_git_exclude` so reindex / watcher reconcile do not lose
    // the user's original opt-in.
    let mut effective_respect_git_exclude = respect_git_exclude;

    let def_index = if definitions_enabled {
        // Create an empty DefinitionIndex placeholder
        let empty_def = definitions::DefinitionIndex {
            root: dir_str.to_string(),
            format_version: 0,
            created_at: 0,
            extensions: def_exts.split(',').map(|s| s.to_string()).collect(),
            files: Vec::new(),
            definitions: Vec::new(),
            name_index: HashMap::new(),
            kind_index: HashMap::new(),
            attribute_index: HashMap::new(),
            base_type_index: HashMap::new(),
            file_index: HashMap::new(),
            path_to_id: HashMap::new(),
            method_calls: HashMap::new(),
            csharp_semantics: Default::default(),
            code_stats: HashMap::new(),
            parse_errors: 0,
            lossy_file_count: 0,
            worker_panics: 0,
            empty_file_ids: Vec::new(),
            extension_methods: HashMap::new(),
            selector_index: HashMap::new(),
            template_owners: HashMap::new(),
            template_parents: HashMap::new(),
            angular_components: HashMap::new(),
            typescript_inputs: HashMap::new(),
            typescript_graph: Default::default(),
            template_children: HashMap::new(),
            respect_git_exclude,
            definition_generation: 0,
            input_fingerprints: HashMap::new(),
            pending_definition_inputs: HashMap::new(),
            freshness: Default::default(),
        };
        let def_arc = Arc::new(RwLock::new(empty_def));

        // Try fast load from disk
        let def_start = Instant::now();
        let def_ext_vec = definition_reconcile_extensions.clone();
        let def_direct = if is_unresolved { None } else {
            match definitions::load_definition_index(dir_str, &def_exts, idx_base) {
                Ok(idx) => Some(idx),
                Err(e) => {
                    crate::index::log_memory(&format!(
                        "serve: def direct load miss; trying fallback ({})",
                        e
                    ));
                    None
                }
            }
        };
        let def_load_method;
        let def_loaded = if def_direct.is_some() {
            def_load_method = "direct";
            def_direct
        } else {
            def_load_method = "fallback";
            let fallback = if is_unresolved { None } else { definitions::find_definition_index_for_dir(dir_str, idx_base, &def_ext_vec) };
            if fallback.is_none() && !is_unresolved {
                crate::index::log_memory("serve: def fallback load miss; building");
            }
            fallback
        };

        if let Some(idx) = def_loaded {
            let def_elapsed = def_start.elapsed();
            let cache_age = format_cache_age(idx.created_at);
            let def_file_count = idx.live_file_count();
            let def_count = idx.definitions.len();
            let def_call_count: usize = idx.method_calls.values().map(Vec::len).sum();
            effective_respect_git_exclude = super::resolve_respect_git_exclude(
                "serve/definitions",
                Some(idx.respect_git_exclude),
                respect_git_exclude,
            );
            info!(
                elapsed_ms = format_args!("{:.1}", def_elapsed.as_secs_f64() * 1000.0),
                definitions = def_count,
                files = def_file_count,
                cache_age = %cache_age,
                "Definition index loaded from disk"
            );
            crate::index::log_memory(&format!(
                "serve: def loaded [{}] (files={}, defs={}, calls={}, age={})",
                def_load_method, def_file_count, def_count,
                def_call_count, cache_age
            ));
            let post_load_start = Instant::now();
            let mut idx = idx;
            let shrink_start = Instant::now();
            idx.shrink_maps();
            let shrink_elapsed = shrink_start.elapsed();
            let publish_start = Instant::now();
            publish_definition_index(&def_arc, idx);
            let publish_elapsed = publish_start.elapsed();
            let post_load_elapsed = post_load_start.elapsed();
            crate::index::log_phase("definitionsReady", &[
                ("cacheHitDefinitions", "true".to_string()),
                ("definitionsLoadMs", crate::index::format_duration_ms(def_elapsed)),
                ("definitionsPostLoadMs", crate::index::format_duration_ms(post_load_elapsed)),
                ("definitionsShrinkMapsMs", crate::index::format_duration_ms(shrink_elapsed)),
                ("definitionsPublishMs", crate::index::format_duration_ms(publish_elapsed)),
                ("definitionsReadyAtMs", format!("{:.1}", crate::index::debug_elapsed_ms().unwrap_or(0.0))),
                ("definitionsFilesParsed", def_file_count.to_string()),
                ("definitionsExtracted", def_count.to_string()),
                ("definitionsCallSites", def_call_count.to_string()),
                ("loadMethod", def_load_method.to_string()),
                ("cacheAge", cache_age),
            ]);
            def_ready.store(true, Ordering::Release);
            def_build_terminal.store(true, Ordering::Release);
        } else if !is_unresolved {
            crate::index::log_phase("definitionsBuildQueued", &[
                ("cacheHitDefinitions", "false".to_string()),
            ]);
            start_definition_index_build(
                Arc::clone(&def_arc),
                definitions::DefIndexArgs {
                    dir: dir_str.to_string(), ext: def_exts.clone(), threads: build_threads,
                    respect_git_exclude,
                },
                idx_base.to_path_buf(), Arc::clone(workspace),
                Arc::clone(def_building), Arc::clone(def_ready), Arc::clone(def_build_terminal),
            );
        } else {
            def_build_terminal.store(true, Ordering::Release);
        }

        Some(def_arc)
    } else {
        // No --definitions flag: mark as ready (N/A)
        def_ready.store(true, Ordering::Release);
        def_build_terminal.store(true, Ordering::Release);
        None
    };

    (def_index, def_extensions_vec, definition_reconcile_extensions, effective_respect_git_exclude)
}

struct GitCacheReadiness {
    content_terminal: Arc<AtomicBool>,
    def_terminal: Arc<AtomicBool>,
    content_ready: Arc<AtomicBool>,
    def_ready: Arc<AtomicBool>,
    wait_for_def_terminal: bool,
}

fn build_git_cache_background(
    dir_str: &str,
    idx_base: &Path,
    is_unresolved: bool,
    workspace: &Arc<RwLock<mcp::handlers::WorkspaceBinding>>,
    readiness: GitCacheReadiness,
) -> (Arc<RwLock<Option<GitHistoryCache>>>, Arc<AtomicBool>) {
    let git_cache: Arc<RwLock<Option<GitHistoryCache>>> = Arc::new(RwLock::new(None));
    let git_cache_ready = Arc::new(AtomicBool::new(false));

    if !is_unresolved {
        let bg_git_cache = Arc::clone(&git_cache);
        let bg_git_ready = Arc::clone(&git_cache_ready);
        let bg_dir = dir_str.to_string();
        let bg_idx_base = idx_base.to_path_buf();
        let bg_workspace = Arc::clone(workspace);
        let (workspace_dir, generation) = {
            let ws = workspace.read().unwrap_or_else(|e| e.into_inner());
            (ws.dir.clone(), ws.generation)
        };

        std::thread::spawn(move || {
            let finish = |cache| {
                mcp::handlers::publish_workspace_git_cache(
                    &bg_git_cache, &bg_git_ready, &bg_workspace, &workspace_dir, generation, cache,
                );
            };
            let start = Instant::now();
            crate::index::log_memory("git-cache: starting");
            crate::index::log_phase("gitCacheStarted", &[
                ("gitCacheStartedAtMs", format!("{:.1}", crate::index::debug_elapsed_ms().unwrap_or(0.0))),
            ]);
            // Determine repo path — check if it's a git repository
            let repo_path = PathBuf::from(&bg_dir);
            let git_dir = repo_path.join(".git");
            if !git_dir.exists() {
                finish(None);
                crate::index::log_phase("gitCacheReady", &[
                    ("cacheHitGit", "false".to_string()),
                    ("gitCacheSkipped", "true".to_string()),
                    ("gitCacheReadyAtMs", format!("{:.1}", crate::index::debug_elapsed_ms().unwrap_or(0.0))),
                    ("gitCacheTotalMs", crate::index::format_duration_ms(start.elapsed())),
                    ("reason", "noGitDirectory".to_string()),
                ]);
                return;
            }

            // Detect default branch
            let branch = match GitHistoryCache::detect_default_branch(&repo_path) {
                Ok(b) => b,
                Err(e) => {
                    warn!(error = %e, "Failed to detect default branch, skipping git cache");
                    finish(None);
                    crate::index::log_phase("gitCacheReady", &[
                        ("cacheHitGit", "false".to_string()),
                        ("gitCacheSkipped", "true".to_string()),
                        ("gitCacheReadyAtMs", format!("{:.1}", crate::index::debug_elapsed_ms().unwrap_or(0.0))),
                        ("gitCacheTotalMs", crate::index::format_duration_ms(start.elapsed())),
                        ("reason", "defaultBranchDetectionFailed".to_string()),
                    ]);
                    return;
                }
            };

            let cache_path = GitHistoryCache::cache_path_for(&bg_dir, &bg_idx_base);
            let mut cache_hit = false;

            // Try to load cache from disk
            let cache = if cache_path.exists() {
                match GitHistoryCache::load_from_disk(&cache_path) {
                    Ok(disk_cache) => {
                        // Check if cached HEAD object still exists (re-clone detection)
                        if !GitHistoryCache::object_exists(&repo_path, &disk_cache.head_hash) {
                            info!("Cached HEAD object not found (repo re-cloned?), full rebuild");
                            None
                        } else {
                            // Check current HEAD
                            match GitHistoryCache::get_branch_head(&repo_path, &branch) {
                                Ok(current_head) => {
                                    if disk_cache.is_valid_for_with_shallow(
                                        &current_head,
                                        crate::git::shallow_fingerprint(&bg_dir).as_deref(),
                                    ) {
                                        // Cache is up to date (HEAD + shallow boundaries match)
                                        disk_cache.backfill_owner_metadata(&cache_path, &repo_path);
                                        cache_hit = true;
                                        let elapsed = start.elapsed();
                                        info!(
                                            elapsed_ms = format_args!("{:.1}", elapsed.as_secs_f64() * 1000.0),
                                            commits = disk_cache.commits.len(),
                                            files = disk_cache.file_commits.len(),
                                            "Git cache loaded from disk (HEAD matches)"
                                        );
                                        Some(disk_cache)
                                    } else if GitHistoryCache::is_ancestor(&repo_path, &disk_cache.head_hash, &current_head) {
                                        // Fast-forward: full rebuild for MVP simplicity
                                        // (incremental update would be faster but adds complexity)
                                        info!(
                                            old_head = %&disk_cache.head_hash[..8],
                                            new_head = %&current_head[..current_head.len().min(8)],
                                            "HEAD changed (fast-forward), rebuilding git cache"
                                        );
                                        None
                                    } else {
                                        // Force push / rebase — full rebuild
                                        info!(
                                            old_head = %&disk_cache.head_hash[..8],
                                            new_head = %&current_head[..current_head.len().min(8)],
                                            "HEAD changed (not ancestor), full rebuild"
                                        );
                                        None
                                    }
                                }
                                Err(e) => {
                                    warn!(error = %e, "Failed to get current HEAD, full rebuild");
                                    None
                                }
                            }
                        }
                    }
                    Err(e) => {
                        info!(error = %e, "Failed to load git cache from disk, full rebuild");
                        None
                    }
                }
            } else {
                None
            };

            // If we got a valid cache from disk, publish it immediately; otherwise
            // defer the expensive cold rebuild until primary indexes are ready.
            let cache = match cache {
                Some(c) => c,
                None => {
                    if !wait_for_primary_indexes_before_git_cache_rebuild(
                        &readiness.content_terminal,
                        &readiness.def_terminal,
                        &readiness.content_ready,
                        &readiness.def_ready,
                        readiness.wait_for_def_terminal,
                    ) {
                        finish(None);
                        crate::index::log_phase("gitCacheReady", &[
                            ("cacheHitGit", "false".to_string()),
                            ("gitCacheSkipped", "true".to_string()),
                            ("gitCacheReadyAtMs", format!("{:.1}", crate::index::debug_elapsed_ms().unwrap_or(0.0))),
                            ("gitCacheTotalMs", crate::index::format_duration_ms(start.elapsed())),
                            ("reason", "primaryIndexesWaitTimeout".to_string()),
                        ]);
                        return;
                    }
                    crate::index::log_phase("gitCacheColdBuildStarted", &[
                        ("branch", branch.clone()),
                    ]);
                    let git_build_start = Instant::now();
                    match GitHistoryCache::build(&repo_path, &branch) {
                        Ok(new_cache) => {
                            crate::index::log_phase("gitCacheColdBuild", &[
                                ("gitCacheColdBuildMs", crate::index::format_duration_ms(git_build_start.elapsed())),
                                ("commits", new_cache.commits.len().to_string()),
                                ("files", new_cache.file_commits.len().to_string()),
                            ]);
                            // Save to disk
                            if let Err(e) = new_cache.save_to_disk(&cache_path, &repo_path) {
                                warn!(error = %e, "Failed to save git cache to disk");
                            }
                            new_cache
                        }
                        Err(e) => {
                            warn!(error = %e, "Failed to build git cache");
                            finish(None);
                            crate::index::log_phase("gitCacheReady", &[
                                ("cacheHitGit", "false".to_string()),
                                ("gitCacheSkipped", "true".to_string()),
                                ("gitCacheReadyAtMs", format!("{:.1}", crate::index::debug_elapsed_ms().unwrap_or(0.0))),
                                ("gitCacheTotalMs", crate::index::format_duration_ms(start.elapsed())),
                                ("gitCacheColdBuildMs", crate::index::format_duration_ms(git_build_start.elapsed())),
                                ("reason", "buildFailed".to_string()),
                            ]);
                            return;
                        }
                    }
                }
            };

            let commit_count = cache.commits.len();
            let file_count = cache.file_commits.len();

            finish(Some(cache));

            let elapsed = start.elapsed();
            crate::index::log_phase("gitCacheReady", &[
                ("cacheHitGit", cache_hit.to_string()),
                ("gitCacheReadyAtMs", format!("{:.1}", crate::index::debug_elapsed_ms().unwrap_or(0.0))),
                ("gitCacheTotalMs", crate::index::format_duration_ms(elapsed)),
                ("commits", commit_count.to_string()),
                ("files", file_count.to_string()),
            ]);
            crate::index::log_memory("git-cache: ready");
        });
    }

    (git_cache, git_cache_ready)
}

fn primary_indexes_terminal_for_git_cache_rebuild(
    content_terminal: &AtomicBool,
    def_terminal: &AtomicBool,
    wait_for_def_terminal: bool,
) -> bool {
    content_terminal.load(Ordering::Acquire)
        && (!wait_for_def_terminal || def_terminal.load(Ordering::Acquire))
}

fn wait_for_primary_indexes_before_git_cache_rebuild(
    content_terminal: &AtomicBool,
    def_terminal: &AtomicBool,
    content_ready: &AtomicBool,
    def_ready: &AtomicBool,
    wait_for_def_terminal: bool,
) -> bool {
    let wait_start = Instant::now();
    let max_wait = Duration::from_secs(300);
    if primary_indexes_terminal_for_git_cache_rebuild(content_terminal, def_terminal, wait_for_def_terminal) {
        crate::index::log_phase("gitCachePrimaryWait", &[
            ("gitCachePrimaryWaitMs", "0.0".to_string()),
            ("contentReady", content_ready.load(Ordering::Acquire).to_string()),
            ("definitionsReady", def_ready.load(Ordering::Acquire).to_string()),
            ("contentTerminal", content_terminal.load(Ordering::Acquire).to_string()),
            ("definitionsTerminal", def_terminal.load(Ordering::Acquire).to_string()),
            ("timedOut", "false".to_string()),
        ]);
        return true;
    }

    info!("Git cache cold rebuild deferred until primary index builds finish");
    crate::index::log_phase("gitCachePrimaryWaitStart", &[
        ("contentReady", content_ready.load(Ordering::Acquire).to_string()),
        ("definitionsReady", def_ready.load(Ordering::Acquire).to_string()),
        ("contentTerminal", content_terminal.load(Ordering::Acquire).to_string()),
        ("definitionsTerminal", def_terminal.load(Ordering::Acquire).to_string()),
        ("waitForDefinitions", wait_for_def_terminal.to_string()),
    ]);
    // Only cold rebuilds wait here. A valid persisted git cache is loaded earlier,
    // so this removes cold-start contention without delaying cache hits.
    while !primary_indexes_terminal_for_git_cache_rebuild(content_terminal, def_terminal, wait_for_def_terminal) {
        if wait_start.elapsed() >= max_wait {
            warn!("Git cache cold rebuild wait timed out; skipping cold rebuild");
            crate::index::log_phase("gitCachePrimaryWait", &[
                ("gitCachePrimaryWaitMs", crate::index::format_duration_ms(wait_start.elapsed())),
                ("contentReady", content_ready.load(Ordering::Acquire).to_string()),
                ("definitionsReady", def_ready.load(Ordering::Acquire).to_string()),
                ("contentTerminal", content_terminal.load(Ordering::Acquire).to_string()),
                ("definitionsTerminal", def_terminal.load(Ordering::Acquire).to_string()),
                ("timedOut", "true".to_string()),
                ("waitTimeoutSec", max_wait.as_secs().to_string()),
            ]);
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    crate::index::log_phase("gitCachePrimaryWait", &[
        ("gitCachePrimaryWaitMs", crate::index::format_duration_ms(wait_start.elapsed())),
        ("contentReady", content_ready.load(Ordering::Acquire).to_string()),
        ("definitionsReady", def_ready.load(Ordering::Acquire).to_string()),
        ("contentTerminal", content_terminal.load(Ordering::Acquire).to_string()),
        ("definitionsTerminal", def_terminal.load(Ordering::Acquire).to_string()),
        ("timedOut", "false".to_string()),
    ]);
    info!("Primary index builds reached terminal state; starting deferred git cache cold rebuild");
    true
}


/// Format a cache age as a human-readable string (e.g., "2h 15m", "5m", "3d 1h").
/// `created_at` is seconds since UNIX epoch.
fn format_cache_age(created_at: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let age_secs = now.saturating_sub(created_at);

    if age_secs < 60 {
        format!("{}s", age_secs)
    } else if age_secs < 3600 {
        format!("{}m", age_secs / 60)
    } else if age_secs < 86400 {
        let hours = age_secs / 3600;
        let mins = (age_secs % 3600) / 60;
        if mins > 0 {
            format!("{}h {}m", hours, mins)
        } else {
            format!("{}h", hours)
        }
    } else {
        let days = age_secs / 86400;
        let hours = (age_secs % 86400) / 3600;
        if hours > 0 {
            format!("{}d {}h", days, hours)
        } else {
            format!("{}d", days)
        }
    }
}


#[cfg(test)]
mod serve_format_cache_age_tests {
    use super::format_cache_age;

    /// Helper: convert a desired age (seconds) into a fake `created_at`
    /// timestamp such that `format_cache_age(ts)` will report exactly that age.
    fn ts_for_age(age_secs: u64) -> u64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        now.saturating_sub(age_secs)
    }

    /// E1 — `format_cache_age` must produce the expected human-readable string
    /// at every boundary of the seconds → minutes → hours → days transitions.
    /// Regression: refactoring the if/else ladder into separate fns risks
    /// off-by-one at boundaries (e.g., `<=` vs `<`, or returning "60s" instead
    /// of "1m" at exactly 60 seconds).
    #[test]
    fn test_format_cache_age_boundaries() {
        // Sub-minute: returns Ns
        assert_eq!(format_cache_age(ts_for_age(0)),  "0s",  "0 seconds → '0s'");
        assert_eq!(format_cache_age(ts_for_age(1)),  "1s",  "1 second → '1s'");
        assert_eq!(format_cache_age(ts_for_age(59)), "59s", "59 seconds → '59s' (just under minute boundary)");

        // Minute boundary: 60s → '1m', NOT '60s'
        assert_eq!(format_cache_age(ts_for_age(60)),   "1m",  "60 seconds → '1m' (minute boundary)");
        assert_eq!(format_cache_age(ts_for_age(61)),   "1m",  "61 seconds → '1m' (truncates seconds)");
        assert_eq!(format_cache_age(ts_for_age(120)),  "2m",  "120 seconds → '2m'");
        assert_eq!(format_cache_age(ts_for_age(3599)), "59m", "3599 seconds → '59m' (just under hour boundary)");

        // Hour boundary: 3600s → '1h', NOT '60m'
        assert_eq!(format_cache_age(ts_for_age(3600)), "1h",      "3600 seconds → '1h' (hour boundary, no minutes)");
        assert_eq!(format_cache_age(ts_for_age(3660)), "1h 1m",   "3660 seconds → '1h 1m' (hour + remainder minutes)");
        assert_eq!(format_cache_age(ts_for_age(7320)), "2h 2m",   "7320 seconds → '2h 2m'");
        assert_eq!(format_cache_age(ts_for_age(86_399)), "23h 59m", "86399 seconds → '23h 59m' (just under day boundary)");

        // Day boundary: 86400s → '1d', NOT '24h'
        assert_eq!(format_cache_age(ts_for_age(86_400)),  "1d",     "86400 seconds → '1d' (day boundary, no hours)");
        assert_eq!(format_cache_age(ts_for_age(90_000)),  "1d 1h",  "90000 seconds → '1d 1h' (day + remainder hours)");
        assert_eq!(format_cache_age(ts_for_age(176_400)), "2d 1h",  "176400 seconds → '2d 1h'");

        // Far future: created_at in the future yields age=0 via saturating_sub
        let future_ts = ts_for_age(0).saturating_add(10_000);
        assert_eq!(format_cache_age(future_ts), "0s",
            "Future timestamps must clamp to '0s' (regression: integer underflow on now - future)");
    }
}


#[cfg(test)]
mod serve_git_cache_startup_tests {
    use super::{
        parse_primary_build_lock_owner_pid, primary_build_lock_path,
        primary_build_lock_removal_reason, primary_indexes_terminal_for_git_cache_rebuild,
        remove_stale_primary_build_lock_with_liveness, try_create_primary_build_lock,
        BackgroundBuildStateGuard, PrimaryBuildLockRemovalReason, PrimaryBuildLockStaleChecker,
        PRIMARY_BUILD_LOCK_STALE_AFTER, wait_for_peer_primary_build_lock_release_with_liveness,
    };
    use std::cell::{Cell, RefCell};
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;


    #[test]
    fn primary_build_lock_is_exclusive_until_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("workspace.primary-build.lock");

        let first_lock = try_create_primary_build_lock(&lock_path)
            .expect("first lock create should succeed")
            .expect("first caller should acquire lock");
        assert!(lock_path.exists(), "lock file should exist while guard is alive");

        let second_lock = try_create_primary_build_lock(&lock_path)
            .expect("second lock attempt should not fail");
        assert!(second_lock.is_none(), "second caller must not acquire existing lock");

        drop(first_lock);
        assert!(!lock_path.exists(), "dropping guard should remove lock file");

        let third_lock = try_create_primary_build_lock(&lock_path)
            .expect("third lock create should succeed")
            .expect("lock should be acquirable after guard drop");
        drop(third_lock);
    }


    #[test]
    fn primary_build_lock_owner_pid_is_parsed_from_lock_file() {
        assert_eq!(parse_primary_build_lock_owner_pid("pid=42240\ncreatedAt=now\n"), Some(42_240));
        assert_eq!(parse_primary_build_lock_owner_pid("createdAt=now\n"), None);
        assert_eq!(parse_primary_build_lock_owner_pid("pid=not-a-pid\n"), None);
    }

    #[test]
    fn primary_build_lock_with_dead_owner_is_removed_immediately() {
        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("workspace.primary-build.lock");
        std::fs::write(&lock_path, "pid=42240\ncreatedAt=now\n").unwrap();

        let removed = remove_stale_primary_build_lock_with_liveness(&lock_path, |pid, _| {
            assert_eq!(pid, 42_240);
            Some(false)
        });

        assert!(removed, "dead owner lock should be removed without waiting for age fallback");
        assert!(!lock_path.exists(), "dead owner lock file should be gone");
    }

    #[test]
    fn primary_build_lock_with_live_or_unknown_owner_is_kept_below_age_fallback() {
        for (suffix, owner_state) in [("live", Some(true)), ("unknown", None)] {
            let tmp = tempfile::tempdir().unwrap();
            let lock_path = tmp.path().join(format!("workspace-{suffix}.primary-build.lock"));
            std::fs::write(&lock_path, "pid=42240\ncreatedAt=now\n").unwrap();

            let removed = remove_stale_primary_build_lock_with_liveness(&lock_path, |pid, _| {
                assert_eq!(pid, 42_240);
                owner_state
            });

            assert!(!removed, "{suffix} owner lock should wait for age fallback");
            assert!(lock_path.exists(), "{suffix} owner lock should remain below age fallback");
        }
    }

    #[test]
    fn primary_build_lock_live_owner_probe_is_cached_between_wait_polls() {
        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("workspace.primary-build.lock");
        std::fs::write(&lock_path, "pid=42240\ncreatedAt=now\n").unwrap();
        let mut checker = PrimaryBuildLockStaleChecker::default();
        let probe_calls = Cell::new(0);

        for _ in 0..2 {
            let removed = checker.remove_if_stale_with_liveness(&lock_path, |pid| {
                assert_eq!(pid, 42_240);
                probe_calls.set(probe_calls.get() + 1);
                Some(true)
            });
            assert!(!removed, "live owner lock should stay in place");
            assert!(lock_path.exists(), "live owner lock should remain below age fallback");
        }

        assert_eq!(probe_calls.get(), 1, "live owner liveness should not be rechecked every poll");
    }

    #[test]
    fn primary_build_lock_probe_cache_is_keyed_by_lock_generation() {
        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("workspace.primary-build.lock");
        let mut checker = PrimaryBuildLockStaleChecker::default();
        let probe_calls = Cell::new(0);

        std::fs::write(&lock_path, "pid=42240\ncreatedAt=old\n").unwrap();
        let removed = checker.remove_if_stale_with_liveness(&lock_path, |pid| {
            assert_eq!(pid, 42_240);
            probe_calls.set(probe_calls.get() + 1);
            Some(true)
        });
        assert!(!removed, "first live owner lock should remain");

        std::fs::write(&lock_path, "pid=42240\ncreatedAt=new\n").unwrap();
        let removed = checker.remove_if_stale_with_liveness(&lock_path, |pid| {
            assert_eq!(pid, 42_240);
            probe_calls.set(probe_calls.get() + 1);
            Some(true)
        });

        assert!(!removed, "same-pid lock with new generation should remain");
        assert!(lock_path.exists(), "new live lock should remain");
        assert_eq!(probe_calls.get(), 2, "new lock generation must force a fresh liveness probe");
    }

    #[test]
    fn primary_build_lock_probe_cache_clears_after_lock_removal() {
        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("workspace.primary-build.lock");
        let mut checker = PrimaryBuildLockStaleChecker::default();
        let probe_calls = Cell::new(0);

        std::fs::write(&lock_path, "pid=42240\ncreatedAt=old\n").unwrap();
        let removed = checker.remove_if_stale_with_liveness(&lock_path, |pid| {
            assert_eq!(pid, 42_240);
            probe_calls.set(probe_calls.get() + 1);
            Some(false)
        });
        assert!(removed, "dead owner lock should be removed");
        assert!(!lock_path.exists(), "removed lock should be gone before turnover");

        std::fs::write(&lock_path, "pid=42240\ncreatedAt=new\n").unwrap();
        let removed = checker.remove_if_stale_with_liveness(&lock_path, |pid| {
            assert_eq!(pid, 42_240);
            probe_calls.set(probe_calls.get() + 1);
            Some(true)
        });

        assert!(!removed, "new live lock with reused pid must not inherit dead-owner cache");
        assert!(lock_path.exists(), "new live lock should remain");
        assert_eq!(probe_calls.get(), 2, "lock turnover must force a fresh liveness probe");
    }

    #[test]
    fn primary_build_lock_peer_release_clears_probe_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let lock_path = tmp.path().join("workspace.primary-build.lock");
        std::fs::write(&lock_path, "pid=42240\ncreatedAt=old\n").unwrap();
        let mut checker = PrimaryBuildLockStaleChecker::default();
        let probe_calls = Cell::new(0);
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_tx = RefCell::new(Some(release_tx));
        let lock_path_for_releaser = lock_path.clone();
        let releaser = std::thread::spawn(move || {
            release_rx.recv().unwrap();
            std::fs::remove_file(lock_path_for_releaser).unwrap();
        });

        wait_for_peer_primary_build_lock_release_with_liveness(&lock_path, &mut checker, |pid| {
            assert_eq!(pid, 42_240);
            probe_calls.set(probe_calls.get() + 1);
            if let Some(tx) = release_tx.borrow_mut().take() {
                tx.send(()).unwrap();
            }
            Some(true)
        });
        releaser.join().unwrap();
        assert!(!lock_path.exists(), "peer should release the first lock normally");

        std::fs::write(&lock_path, "pid=42240\ncreatedAt=new\n").unwrap();
        let removed = checker.remove_if_stale_with_liveness(&lock_path, |pid| {
            assert_eq!(pid, 42_240);
            probe_calls.set(probe_calls.get() + 1);
            Some(true)
        });

        assert!(!removed, "new live lock with reused pid must not inherit peer-release cache");
        assert!(lock_path.exists(), "new live lock should remain after peer-release turnover");
        assert_eq!(probe_calls.get(), 2, "peer-release turnover must force a fresh liveness probe");
    }

    #[test]
    fn primary_build_lock_age_fallback_handles_ambiguous_locks() {
        assert_eq!(
            primary_build_lock_removal_reason(
                Some("createdAt=before-pid-format\n"),
                Some(PRIMARY_BUILD_LOCK_STALE_AFTER),
                |_| panic!("missing pid should not query owner liveness"),
            ),
            Some(PrimaryBuildLockRemovalReason::StaleAge)
        );
        assert_eq!(
            primary_build_lock_removal_reason(
                Some("pid=42240\ncreatedAt=now\n"),
                Some(Duration::from_secs(1)),
                |_| None,
            ),
            None
        );
    }

    #[test]
    fn primary_build_lock_path_is_root_scoped() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        std::fs::create_dir_all(&root).unwrap();

        let first = primary_build_lock_path(&root.to_string_lossy(), tmp.path());
        let second = primary_build_lock_path(&root.to_string_lossy(), tmp.path());

        assert_eq!(first, second, "same root must map to one primary build lock");
        assert_eq!(first.extension().and_then(|e| e.to_str()), Some("lock"));
        assert!(
            first.file_name().and_then(|n| n.to_str()).unwrap().ends_with(".primary-build.lock"),
            "lock name should be recognizable for diagnostics: {}",
            first.display()
        );
    }


    #[test]
    fn background_build_state_guard_marks_terminal_not_ready_on_drop() {
        let building = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let terminal = Arc::new(AtomicBool::new(false));

        {
            let _guard = BackgroundBuildStateGuard::start(
                Arc::clone(&building),
                Arc::clone(&ready),
                Arc::clone(&terminal),
            );
            assert!(building.load(Ordering::Acquire));
            assert!(!ready.load(Ordering::Acquire));
            assert!(!terminal.load(Ordering::Acquire));
        }

        assert!(!building.load(Ordering::Acquire));
        assert!(!ready.load(Ordering::Acquire));
        assert!(terminal.load(Ordering::Acquire));
    }

    #[test]
    fn background_build_state_guard_complete_ready_marks_ready_and_terminal() {
        let building = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let terminal = Arc::new(AtomicBool::new(false));

        let mut guard = BackgroundBuildStateGuard::start(
            Arc::clone(&building),
            Arc::clone(&ready),
            Arc::clone(&terminal),
        );
        guard.complete_ready();

        assert!(!building.load(Ordering::Acquire));
        assert!(ready.load(Ordering::Acquire));
        assert!(terminal.load(Ordering::Acquire));
    }

    #[test]
    fn background_build_state_guard_unwind_unblocks_primary_waits_without_ready() {
        let content_building = Arc::new(AtomicBool::new(false));
        let content_ready = Arc::new(AtomicBool::new(false));
        let content_terminal = Arc::new(AtomicBool::new(false));
        let def_building = Arc::new(AtomicBool::new(false));
        let def_ready = Arc::new(AtomicBool::new(false));
        let def_terminal = Arc::new(AtomicBool::new(false));

        let content_result = catch_unwind(AssertUnwindSafe(|| {
            let _guard = BackgroundBuildStateGuard::start(
                Arc::clone(&content_building),
                Arc::clone(&content_ready),
                Arc::clone(&content_terminal),
            );
            panic!("simulated content build panic");
        }));
        assert!(content_result.is_err());
        assert!(!content_building.load(Ordering::Acquire));
        assert!(!content_ready.load(Ordering::Acquire));
        assert!(content_terminal.load(Ordering::Acquire));
        assert!(!primary_indexes_terminal_for_git_cache_rebuild(
            content_terminal.as_ref(),
            def_terminal.as_ref(),
            true,
        ));

        let def_result = catch_unwind(AssertUnwindSafe(|| {
            let _guard = BackgroundBuildStateGuard::start(
                Arc::clone(&def_building),
                Arc::clone(&def_ready),
                Arc::clone(&def_terminal),
            );
            panic!("simulated definition build panic");
        }));
        assert!(def_result.is_err());
        assert!(!def_building.load(Ordering::Acquire));
        assert!(!def_ready.load(Ordering::Acquire));
        assert!(def_terminal.load(Ordering::Acquire));
        assert!(primary_indexes_terminal_for_git_cache_rebuild(
            content_terminal.as_ref(),
            def_terminal.as_ref(),
            true,
        ));
    }


    #[test]
    fn git_cache_startup_tracks_fast_forward_unchanged_and_diverged_history() {
        use super::{GitCacheReadiness, GitHistoryCache, build_git_cache_background};
        use crate::git::git_in;
        use crate::mcp::handlers::WorkspaceBinding;
        use std::sync::RwLock;

        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let indexes = tempfile::tempdir().unwrap();
        let dir = crate::clean_path(&crate::canonicalize_test_root(repo).to_string_lossy());
        let cache_path = GitHistoryCache::cache_path_for(&dir, indexes.path());
        git_in(repo, &["init", "-b", "main"]);
        let commit = |text: &str| {
            std::fs::write(repo.join("shared.txt"), text).unwrap();
            git_in(repo, &["add", "shared.txt"]);
            git_in(repo, &["commit", "--no-gpg-sign", "-m", text]);
            git_in(repo, &["rev-parse", "HEAD"])
        };
        let check = |cache: &GitHistoryCache, expected: &[&str]| {
            let (history, total) = cache.query_file_history("shared.txt", None, None, None, None, None);
            assert_eq!(total, expected.len());
            let hashes: Vec<_> = history.iter().map(|c| c.hash.as_str()).collect();
            assert_eq!(hashes, expected);
            assert_eq!(cache.head_hash, expected[0]);
        };
        let restart = |expected: &[&str]| {
            let workspace = Arc::new(RwLock::new(WorkspaceBinding::pinned(dir.clone())));
            let (published, ready) = build_git_cache_background(&dir, indexes.path(), false, &workspace, GitCacheReadiness {
                content_terminal: Arc::new(AtomicBool::new(true)),
                def_terminal: Arc::new(AtomicBool::new(true)),
                content_ready: Arc::new(AtomicBool::new(true)),
                def_ready: Arc::new(AtomicBool::new(true)),
                wait_for_def_terminal: true,
            });
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while !ready.load(Ordering::Acquire) {
                assert!(std::time::Instant::now() < deadline, "Git cache startup timed out");
                std::thread::sleep(Duration::from_millis(10));
            }
            check(published.read().unwrap().as_ref().expect("missing Git cache"), expected);
            check(&GitHistoryCache::load_from_disk(&cache_path).unwrap(), expected);
        };

        let a = commit("root");
        restart(&[&a]);
        let meta_path = cache_path.with_extension("git-history.meta");
        let assert_owner = || {
            let meta = crate::index::load_index_meta(&cache_path).expect("missing Git cache metadata");
            assert!(crate::path_eq(&meta.root, &dir), "{} != {dir}", meta.root);
            meta
        };
        let mut legacy_meta = assert_owner();
        let binary_before = std::fs::read(&cache_path).unwrap();
        let modified_before = std::fs::metadata(&cache_path).unwrap().modified().unwrap();
        legacy_meta.root.clear();
        for legacy in ["empty-root", "missing", "malformed"] {
            match legacy {
                "empty-root" => crate::index::save_index_meta(&cache_path, &legacy_meta),
                "missing" => std::fs::remove_file(&meta_path).unwrap(),
                _ => std::fs::write(&meta_path, b"{").unwrap(),
            }
            restart(&[&a]);
            assert_owner();
            assert_eq!(std::fs::read(&cache_path).unwrap(), binary_before);
            assert_eq!(std::fs::metadata(&cache_path).unwrap().modified().unwrap(), modified_before);
        }
        let b = commit("only B");
        assert!(GitHistoryCache::is_ancestor(repo, &a, &b));
        restart(&[&b, &a]);
        restart(&[&b, &a]);

        git_in(repo, &["branch", "-m", "saved-b"]);
        git_in(repo, &["checkout", "-b", "main", &a]);
        let c = commit("only C");
        assert!(GitHistoryCache::object_exists(repo, &b));
        assert!(GitHistoryCache::is_ancestor(repo, &a, &c));
        assert!(!GitHistoryCache::is_ancestor(repo, &b, &c));
        restart(&[&c, &a]);
    }

    #[test]
    fn git_cache_cold_rebuild_waits_for_content_and_def_terminal_when_definitions_enabled() {
        let content_terminal = AtomicBool::new(false);
        let def_terminal = AtomicBool::new(false);

        assert!(!primary_indexes_terminal_for_git_cache_rebuild(&content_terminal, &def_terminal, true));

        content_terminal.store(true, Ordering::Release);
        assert!(!primary_indexes_terminal_for_git_cache_rebuild(&content_terminal, &def_terminal, true));

        def_terminal.store(true, Ordering::Release);
        assert!(primary_indexes_terminal_for_git_cache_rebuild(&content_terminal, &def_terminal, true));
    }

    #[test]
    fn git_cache_cold_rebuild_waits_only_for_content_terminal_when_definitions_disabled() {
        let content_terminal = AtomicBool::new(false);
        let def_terminal = AtomicBool::new(false);

        assert!(!primary_indexes_terminal_for_git_cache_rebuild(&content_terminal, &def_terminal, false));

        content_terminal.store(true, Ordering::Release);
        assert!(primary_indexes_terminal_for_git_cache_rebuild(&content_terminal, &def_terminal, false));
    }
}



#[cfg(test)]
mod serve_respect_git_exclude_tests {
    //! Regression tests for the serve-path Bug 4 follow-up
    //! (`docs/user-stories/todo_approved_2026-04-24_respect-git-exclude-serve-persisted-semantics.md`).
    //!
    //! Pin down that `load_or_build_content_index` and
    //! `load_or_build_definition_index` resolve the effective
    //! `respect_git_exclude` against the **persisted** index value, not the
    //! raw CLI flag. Without this, a `xray serve` invocation without the
    //! flag would silently drop the user's original opt-in once the
    //! watcher / periodic rescan / MCP reindex paths re-walked the tree.

    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use crate::{build_content_index, save_content_index};
    use super::ContentIndexArgs;

    #[test]
    fn serve_startup_fallback_content_scope() {
        use std::io::{BufRead, Write};
        use std::process::{Command, Stdio};
        use serde_json::{Value, json};

        if let Ok(extensions) = std::env::var("XRAY_TEST_STARTUP_CONTENT_SCOPE") {
            cmd_serve_with_index_dir(ServeArgs {
                dir: std::env::var("XRAY_TEST_STARTUP_CONTENT_ROOT").unwrap(),
                ext: vec![extensions],
                watch: true,
                debounce_ms: 20,
                debug_log: true,
                rescan_interval_sec: 10,
                ..Default::default()
            }, PathBuf::from(std::env::var_os("XRAY_TEST_STARTUP_CONTENT_CACHE").unwrap()));
            return;
        }

        for (cached, requested) in [("rs,cs", "cs,rs"), ("cs,rs", "rs")] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("workspace");
            std::fs::create_dir(&root).unwrap();
            let root = crate::canonicalize_test_root(&root);
            std::fs::write(root.join("probe.rs"), "old_rust_marker\n").unwrap();
            std::fs::write(root.join("probe.cs"), "old_csharp_marker\n").unwrap();
            let index_base = tmp.path().join("indexes");
            let original = build_content_index(&ContentIndexArgs {
                dir: root.to_string_lossy().into_owned(), ext: cached.into(),
                threads: 1, ..Default::default()
            }).unwrap();
            save_content_index(&original, &index_base).unwrap();
            assert!(load_content_index(&root.to_string_lossy(), requested, &index_base).is_err(),
                "the test must take the startup cache fallback");

            let test_name = std::thread::current().name().unwrap().to_owned();
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test_name, "--nocapture"])
                .env("XRAY_TEST_STARTUP_CONTENT_SCOPE", requested)
                .env("XRAY_TEST_STARTUP_CONTENT_ROOT", &root)
                .env("XRAY_TEST_STARTUP_CONTENT_CACHE", &index_base)
                .current_dir(tmp.path())
                .stdin(Stdio::piped()).stdout(Stdio::piped())
                .stderr(std::fs::File::create(tmp.path().join("stderr.log")).unwrap())
                .spawn().unwrap();
            let stdout = child.stdout.take().unwrap();
            let (send, receive) = std::sync::mpsc::channel();
            let reader = std::thread::spawn(move || {
                for line in std::io::BufReader::new(stdout).lines() {
                    let line = line.unwrap();
                    if let Some(start) = line.find('{')
                        && let Ok(response) = serde_json::from_str::<Value>(&line[start..])
                    {
                        send.send(response).unwrap();
                    }
                }
            });
            let mut input = child.stdin.take().unwrap();
            let mut call = |id: u64, name: &str, arguments: Value| {
                writeln!(input, "{}", json!({
                    "jsonrpc":"2.0", "id":id, "method":"tools/call",
                    "params":{"name":name, "arguments":arguments}
                })).unwrap();
                input.flush().unwrap();
                let response = receive.recv_timeout(Duration::from_secs(5)).unwrap();
                assert_eq!(response["id"], id);
                assert_ne!(response["result"]["isError"], true, "{response}");
                serde_json::from_str::<Value>(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
            };
            let _ = call(1, "xray_info", json!({}));
            std::fs::write(root.join("probe.rs"), "fresh_rust_marker\n").unwrap();
            std::fs::write(root.join("probe.cs"), "fresh_csharp_marker\n").unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let updated = loop {
                let result = call(2, "xray_grep", json!({"terms":["fresh_rust_marker", "fresh_csharp_marker"]}));
                if result["summary"]["totalFiles"].as_u64() == Some(2) {
                    break true;
                }
                if Instant::now() >= deadline {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            drop(input);
            assert!(child.wait().unwrap().success());
            reader.join().unwrap();
            assert!(updated, "startup watcher stayed stale for cache={cached}, requested={requested}");
            let persisted = load_content_index(&root.to_string_lossy(), cached, &index_base).unwrap();
            assert!(persisted.index.contains_key("fresh_rust_marker"));
            assert!(persisted.index.contains_key("fresh_csharp_marker"));
            let log = std::fs::read_to_string(crate::index::debug_log_path_for(&index_base, &root.to_string_lossy())).unwrap();
            assert!(log.lines().any(|line| line.contains("| contentReady |") && line.contains("cacheHitContent=true")),
                "startup must use the cached index rather than rebuilding: {log}");
        }
    }

    fn init_repo_with_exclude(dir: &std::path::Path, pattern: &str) {
        crate::background_command("git")
            .args(["init", "--quiet"])
            .current_dir(dir)
            .output()
            .expect("git init");
        let info = dir.join(".git").join("info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("exclude"), format!("{}\n", pattern)).unwrap();
    }

    /// Regression: `xray serve` without `--respect-git-exclude` must NOT
    /// silently downgrade a persisted content index that was originally
    /// built with the flag. The effective value returned from
    /// `load_or_build_content_index` is what cmd_serve threads into the
    /// watcher, periodic rescan, and HandlerContext — if it dropped to
    /// `false` here, every reconcile path would re-add `.git/info/exclude`
    /// files to the index.
    #[test]
    fn serve_load_preserves_persisted_respect_git_exclude_for_content_index() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        init_repo_with_exclude(dir, "secret.cs");
        std::fs::write(dir.join("public.cs"), "fn marker_public() {}").unwrap();
        std::fs::write(dir.join("secret.cs"), "fn marker_secret() {}").unwrap();

        let idx_base = dir.join("idx");
        std::fs::create_dir_all(&idx_base).unwrap();

        // One-time CLI build with the flag honoured.
        let original = build_content_index(&ContentIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            ext: "cs".to_string(),
            respect_git_exclude: true,
            threads: 1,
            ..Default::default()
        }).unwrap();
        save_content_index(&original, &idx_base).unwrap();
        assert!(original.respect_git_exclude, "sanity: built index has flag=true");

        // Now simulate `xray serve` WITHOUT --respect-git-exclude (CLI = false).
        let extensions = vec!["cs".to_string()];
        let content_ready = Arc::new(AtomicBool::new(false));
        let content_build_terminal = Arc::new(AtomicBool::new(false));
        let trigram_build_gate = Arc::new(crate::mcp::handlers::utils::TrigramRebuildGate::new());
        let (_index, effective) = load_or_build_content_index(
            &dir.to_string_lossy(),
            "cs",
            &extensions,
            &idx_base,
            false, // is_unresolved
            false, // watch
            false, // CLI flag — was true at build time, now false
            &content_ready,
            &content_build_terminal,
            &Arc::new(AtomicU64::new(1)),
            &trigram_build_gate,
        );

        assert!(
            effective,
            "effective respect_git_exclude must be true (persisted wins over CLI false)"
        );
        assert!(
            content_ready.load(Ordering::Acquire),
            "content_ready must be set after a synchronous load"
        );
        assert!(
            content_build_terminal.load(Ordering::Acquire),
            "content terminal state must be set after a synchronous load"
        );
    }

    /// Symmetric test for the definition index. Gated on `lang-csharp` because
    /// the existing test fixture relies on a C# parser; the persistence /
    /// resolve logic is identical for any language.
    #[test]
    #[cfg(feature = "lang-csharp")]
    fn serve_load_preserves_persisted_respect_git_exclude_for_definition_index() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        init_repo_with_exclude(dir, "secret.cs");
        std::fs::write(dir.join("public.cs"), "public class PublicService {}").unwrap();
        std::fs::write(dir.join("secret.cs"), "public class SecretService {}").unwrap();

        let idx_base = dir.join("idx");
        std::fs::create_dir_all(&idx_base).unwrap();

        let original = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
            dir: dir.to_string_lossy().to_string(),
            ext: "cs".to_string(),
            threads: 1,
            respect_git_exclude: true,
        });
        crate::definitions::save_definition_index(&original, &idx_base).unwrap();
        assert!(original.respect_git_exclude, "sanity: built def index has flag=true");

        let extensions = vec!["cs".to_string()];
        let def_ready = Arc::new(AtomicBool::new(false));
        let def_build_terminal = Arc::new(AtomicBool::new(false));
        let def_building = Arc::new(AtomicBool::new(false));

        let (def_index, _def_extensions, _definition_reconcile_extensions, effective) = load_or_build_definition_index(
            &dir.to_string_lossy(),
            &extensions,
            &idx_base,
            "cs",
            false, // is_unresolved
            true,  // definitions_enabled
            &def_ready,
            &def_build_terminal,
            &def_building,
            false, // CLI flag — was true at build time, now false
            1,     // build_threads (unused — cache hit path)
            &Arc::new(RwLock::new(mcp::handlers::determine_initial_binding(
                &dir.to_string_lossy(), &extensions, false,
            ))),
        );

        let def_index = def_index.expect("definitions_enabled=true must yield Some(arc)");
        assert_eq!(
            def_index.read().unwrap().definition_generation,
            original.definition_generation + 1,
            "cache publication must advance beyond the persisted generation"
        );
        assert!(
            effective,
            "effective respect_git_exclude must be true for definition index (persisted wins)"
        );
        assert!(
            def_ready.load(Ordering::Acquire),
            "def_ready must be set after a synchronous load"
        );
        assert!(
            def_build_terminal.load(Ordering::Acquire),
            "definition terminal state must be set after a synchronous load"
        );
    }

    /// Sanity check: when no persisted index exists yet (cold start without
    /// `--respect-git-exclude`), the effective value falls through to the CLI
    /// flag. This guards against regressions where `resolve_respect_git_exclude`
    /// is mistakenly called with `Some(false)` instead of `None` on cache-miss.
    #[test]
    fn serve_cold_start_uses_cli_flag_when_no_persisted_index() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // No git repo, no pre-existing index.
        std::fs::write(dir.join("a.cs"), "public class A {}").unwrap();

        let idx_base = dir.join("idx");
        std::fs::create_dir_all(&idx_base).unwrap();

        let extensions = vec!["cs".to_string()];
        let content_ready = Arc::new(AtomicBool::new(false));
        let content_build_terminal = Arc::new(AtomicBool::new(false));
        let trigram_build_gate = Arc::new(crate::mcp::handlers::utils::TrigramRebuildGate::new());
        let (_index, effective) = load_or_build_content_index(
            &dir.to_string_lossy(),
            "cs",
            &extensions,
            &idx_base,
            false, // is_unresolved
            false, // watch
            true,  // CLI flag
            &content_ready,
            &content_build_terminal,
            &Arc::new(AtomicU64::new(1)),
            &trigram_build_gate,
        );

        assert!(effective, "cold start: CLI flag passes through unchanged");
    }
}


    /// Save-failure smoke test (2026-05-05) for `load_or_build_content_index`'s
    /// background-build path. Forces `save_content_index` to fail by pointing
    /// `idx_base` at a regular file (so `create_dir_all(idx_base)` inside the
    /// save layer errors), then waits for the BG build to publish and asserts
    /// the in-memory index has the freshly-built marker.
    ///
    /// **Documentary, NOT mutation-killing.** This test cannot distinguish
    /// the FIXED path (`if save_failed { new_idx } else { drop+reload }`)
    /// from the inverted-conditional mutation: when `idx_base` is a regular
    /// file the drop+reload's `load_content_index` ALSO fails and the
    /// rebuild-fallback rescues correctness with fresh data either way. A
    /// stale-shard mutation-killer (pre-seed shard → read-only → force save
    /// fail → expect drop+reload to read stale) cannot work here either,
    /// because the cache check and the drop+reload use the SAME
    /// `load_content_index` — if a pre-seeded shard is readable the cache
    /// check short-circuits before the BG build runs, so we never reach the
    /// save-failed branch under test. The mutation-killing variant lives in
    /// `test_handle_xray_reindex_definitions_inner_save_failure_does_not_publish_stale_shard`,
    /// which exercises a sibling path (`xray_reindex_definitions`) that
    /// always rebuilds and therefore can be tested with a stale-shard
    /// fixture. This test catches grosser regressions only: removed save
    /// call, missing fallback, or BG build never publishing on save failure.
    #[test]
    fn serve_load_or_build_content_index_save_failure_keeps_fresh_in_memory_index() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ws_content_save_fail");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("seed.cs"),
            "public class ContentSaveFailUniqZzqqMarker {}",
        ).unwrap();

        // Force save_content_index to fail by pointing idx_base at a regular
        // file: the `create_dir_all(idx_base)` inside the save layer will error
        // because the path component already exists as a non-directory.
        let idx_base = tmp.path().join("not_a_dir.dat");
        std::fs::write(&idx_base, b"placeholder").unwrap();

        let extensions = vec!["cs".to_string()];
        let content_ready = Arc::new(AtomicBool::new(false));
        let content_build_terminal = Arc::new(AtomicBool::new(false));
        let index_epoch = Arc::new(AtomicU64::new(1));
        let trigram_build_gate = Arc::new(crate::mcp::handlers::utils::TrigramRebuildGate::new());

        let (index, _effective) = load_or_build_content_index(
            &dir.to_string_lossy(),
            "cs",
            &extensions,
            &idx_base,
            false, // is_unresolved
            false, // watch
            false, // CLI flag (irrelevant for save-failure semantics)
            &content_ready,
            &content_build_terminal,
            &index_epoch,
            &trigram_build_gate,
        );
        let ctx = crate::mcp::handlers::HandlerContext {
            index: Arc::clone(&index),
            server_ext: "cs".into(),
            index_base: idx_base,
            content_ready: Arc::clone(&content_ready),
            index_epoch: Arc::clone(&index_epoch),
            ..Default::default()
        };
        ctx.workspace.write().unwrap().set_dir(dir.to_string_lossy().to_string());
        crate::mcp::handlers::start_content_index_build(&ctx, 1, Arc::clone(&content_build_terminal));

        // Wait for background build to publish to the index Arc.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline
            && !content_build_terminal.load(Ordering::Acquire)
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            content_build_terminal.load(Ordering::Acquire),
            "background build did not signal content_build_terminal within timeout"
        );
        assert!(
            index_epoch.load(Ordering::Acquire) > 1,
            "background content publication must invalidate continuation tokens"
        );

        // Verify the in-memory content index has fresh tokens despite save failure.
        let idx_guard = index.read().unwrap();
        let tokens: Vec<&String> = idx_guard.index.keys().collect();
        assert!(
            tokens.iter().any(|t| t.contains("contentsavefailuniqzzqqmarker")),
            "in-memory content index must contain freshly-built tokens despite save failure; matching={:?}; total tokens={}",
            tokens.iter().filter(|t| t.contains("contentsavefail") || t.contains("ContentSaveFail")).collect::<Vec<_>>(),
            tokens.len()
        );
    }

    #[test]
    #[cfg(feature = "lang-rust")]
    fn serve_definition_startup_dot_bootstrap_no_switch() {
        if std::env::var_os("XRAY_TEST_DOT_STARTUP").is_none() {
            let tmp = tempfile::tempdir().unwrap();
            std::fs::write(tmp.path().join("fixture.rs"), "pub fn dot_startup_marker() {}\n").unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "cli::serve::serve_definition_startup_dot_bootstrap_no_switch", "--nocapture"])
                .env("XRAY_TEST_DOT_STARTUP", "1")
                .current_dir(tmp.path())
                .output().unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), stderr);
            assert_eq!(stderr.matches("Found 1 files to parse").count(), 1, "{stderr}");
            return;
        }
        let extensions = vec!["rs".to_string()];
        let workspace = Arc::new(RwLock::new(mcp::handlers::determine_initial_binding(".", &extensions, false)));
        assert_eq!(workspace.read().unwrap().mode, mcp::handlers::WorkspaceBindingMode::DotBootstrap);
        let index_base = std::env::current_dir().unwrap().join("indexes");
        crate::index::enable_debug_log(&index_base, ".");
        let ready = Arc::new(AtomicBool::new(false));
        let terminal = Arc::new(AtomicBool::new(false));
        let building = Arc::new(AtomicBool::new(false));
        let (index, _, _, _) = load_or_build_definition_index(
            ".", &extensions, &index_base, "rs", false, true,
            &ready, &terminal, &building, false, 1, &workspace,
        );
        let log_path = crate::index::debug_log_path_for(&index_base, ".");
        let deadline = Instant::now() + Duration::from_secs(5);
        let log = loop {
            let log = std::fs::read_to_string(&log_path).unwrap();
            if terminal.load(Ordering::Acquire) && log.contains("| definitionsReady |") {
                break log;
            }
            assert!(Instant::now() < deadline, "startup did not complete: {log}");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(ready.load(Ordering::Acquire));
        assert!(!building.load(Ordering::Acquire));
        let phases: Vec<_> = log.lines().filter(|line| line.contains("| definitionsReady |")).collect();
        assert_eq!(phases.len(), 1, "{log}");
        assert!(phases[0].contains("cacheHitDefinitions=false"), "{log}");
        let index = index.unwrap();
        let index = index.read().unwrap();
        assert!(code_xray::path_eq(&index.root, &workspace.read().unwrap().dir));
        assert!(index.definitions.iter().any(|d| d.name == "dot_startup_marker"));
    }

    #[test]
    #[cfg(feature = "lang-csharp")]
    fn serve_recovers_v18_csharp_extension_map() {
        use serde_json::{Value, json};

        let fixture = tempfile::tempdir().unwrap();
        let source = fixture.path().join("source");
        std::fs::create_dir(&source).unwrap();
        let root = crate::canonicalize_test_root(&source).to_string_lossy().into_owned();
        let path = source.join("Extensions.cs");
        std::fs::write(&path, r#"
static class Ext {
    public static void Target(
        [System.Diagnostics.CodeAnalysis.NotNull] this string value) {}
}
class Binder {
    public void Caller(string text) => text.Target();
}
"#).unwrap();
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        let base = fixture.path().join("indexes");
        let extensions = vec!["cs".to_string()];
        let mut stale = definitions::build_definition_index(&definitions::DefIndexArgs {
            dir: root.clone(), ext: "cs".to_string(), threads: 1, respect_git_exclude: false,
        });
        stale.format_version = 18;
        stale.extension_methods.clear();
        definitions::save_definition_index(&stale, &base).unwrap();
        let error = definitions::load_definition_index(&root, "cs", &base).unwrap_err();
        assert!(error.to_string().contains("format version mismatch"), "{error}");
        assert!(definitions::find_definition_index_for_dir(&root, &base, &extensions).is_none());

        let workspace = Arc::new(RwLock::new(mcp::handlers::WorkspaceBinding::pinned(root.clone())));
        let content = Arc::new(RwLock::new(crate::build_content_index(&ContentIndexArgs {
            dir: root.clone(), ext: "cs".to_string(), threads: 1, ..Default::default()
        }).unwrap()));
        let assert_caller = |index| {
            let ctx = mcp::handlers::HandlerContext {
                index: Arc::clone(&content),
                def_index: Some(index),
                workspace: Arc::clone(&workspace),
                server_ext: "cs".into(),
                ..Default::default()
            };
            let result = mcp::handlers::dispatch_tool(&ctx, "xray_callers",
                &json!({ "method": ["Target"], "class": "Ext", "direction": "up", "depth": 1 }));
            assert!(!result.is_error, "{}", result.content[0].text);
            let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
            let tree = output["callTree"].as_array().unwrap();
            assert_eq!(tree.len(), 1, "{output}");
            assert_eq!(tree[0]["method"], "Caller", "{output}");
            assert_eq!(tree[0]["class"], "Binder", "{output}");
        };
        let start = || {
            let ready = Arc::new(AtomicBool::new(false));
            let terminal = Arc::new(AtomicBool::new(false));
            let building = Arc::new(AtomicBool::new(false));
            let (index, _, _, _) = load_or_build_definition_index(
                &root, &extensions, &base, "cs", false, true,
                &ready, &terminal, &building, false, 1, &workspace,
            );
            (index.unwrap(), ready, terminal, building)
        };
        let (rebuilt, ready, terminal, building) = start();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !(terminal.load(Ordering::Acquire) && !building.load(Ordering::Acquire)) {
            assert!(Instant::now() < deadline, "C# definition cache rebuild did not finish");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready.load(Ordering::Acquire), "C# definition cache rebuild failed");
        assert_caller(rebuilt);

        let (reloaded, ready, terminal, building) = start();
        assert!(ready.load(Ordering::Acquire) && terminal.load(Ordering::Acquire));
        assert!(!building.load(Ordering::Acquire), "reload should use the rebuilt cache");
        assert_caller(reloaded);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), mtime);
    }

    #[cfg(all(test, feature = "lang-rust"))]
    fn parser_reuse_automatic_v12_recovery(panics: usize) {
        let fixture = tempfile::tempdir().unwrap();
        let source = fixture.path().join("source");
        std::fs::create_dir_all(&source).unwrap();
        let root = crate::clean_path(&std::fs::canonicalize(&source).unwrap().to_string_lossy());
        let path = source.join("recovery.rs");
        let empty = source.join("empty.rs");
        std::fs::write(&path, "pub fn recovery_target() {}\npub fn recovery_caller() { recovery_target(); }\n").unwrap();
        std::fs::write(&empty, "").unwrap();
        let mtimes = [std::fs::metadata(&path).unwrap().modified().unwrap(), std::fs::metadata(&empty).unwrap().modified().unwrap()];
        let base = fixture.path().join("indexes");
        let old = definitions::DefinitionIndex {
            root: root.clone(), format_version: 12, extensions: vec!["rs".into()],
            files: vec![path.to_string_lossy().into_owned(), empty.to_string_lossy().into_owned()],
            path_to_id: [(code_xray::path_identity_key(&path), 0), (code_xray::path_identity_key(&empty), 1)].into(),
            worker_panics: panics, ..Default::default()
        };
        definitions::save_definition_index(&old, &base).unwrap();
        let extensions = vec!["rs".into()];
        let workspace = Arc::new(RwLock::new(mcp::handlers::determine_initial_binding(&root, &extensions, false)));
        let ready = Arc::new(AtomicBool::new(false));
        let terminal = Arc::new(AtomicBool::new(false));
        let building = Arc::new(AtomicBool::new(false));
        let (index, _, _, _) = load_or_build_definition_index(
            &root, &extensions, &base, "rs", false, true,
            &ready, &terminal, &building, false, 1, &workspace,
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !(ready.load(Ordering::Acquire) && terminal.load(Ordering::Acquire) && !building.load(Ordering::Acquire)) {
            assert!(Instant::now() < deadline, "automatic definition recovery did not become ready");
            std::thread::sleep(Duration::from_millis(10));
        }
        let assert_recovered = |index: &definitions::DefinitionIndex| {
            assert_eq!(
                index.format_version, crate::definitions::DEFINITION_INDEX_VERSION,
                "old cache must be rebuilt, not relabelled"
            );
            assert_eq!(index.worker_panics, 0);
            assert_eq!(index.parse_errors, 0);
            assert_eq!(index.empty_file_ids.len(), 1, "the genuinely empty fixture is the only skip");
            let target = index.definitions.iter().find(|entry| entry.name == "recovery_target").unwrap();
            assert_eq!(target.line_start, 1);
            let caller = index.definitions.iter().position(|entry| entry.name == "recovery_caller").unwrap();
            assert_eq!(index.definitions[caller].line_start, 2);
            assert!(index.method_calls[&(caller as u32)].iter().any(|call|
                call.method_name == "recovery_target" && call.line == 2));
            assert!(!index.input_fingerprints.is_empty());
        };
        let index = index.unwrap();
        assert_recovered(&index.read().unwrap());
        let persisted = definitions::load_definition_index(&root, "rs", &base).unwrap();
        assert_recovered(&persisted);
        assert_eq!([std::fs::metadata(&path).unwrap().modified().unwrap(), std::fs::metadata(&empty).unwrap().modified().unwrap()], mtimes);
        let ready = Arc::new(AtomicBool::new(false));
        let terminal = Arc::new(AtomicBool::new(false));
        let building = Arc::new(AtomicBool::new(false));
        let (reloaded, _, _, _) = load_or_build_definition_index(
            &root, &extensions, &base, "rs", false, true,
            &ready, &terminal, &building, false, 1, &workspace,
        );
        assert!(ready.load(Ordering::Acquire) && terminal.load(Ordering::Acquire));
        assert!(!building.load(Ordering::Acquire), "persisted reload must not start another build");
        assert_recovered(&reloaded.unwrap().read().unwrap());
    }

    #[test]
    #[cfg(feature = "lang-rust")]
    fn parser_reuse_automatic_v12_zero_panic_recovery() {
        parser_reuse_automatic_v12_recovery(0);
    }

    #[test]
    #[cfg(feature = "lang-rust")]
    fn parser_reuse_automatic_v12_panicked_recovery() {
        parser_reuse_automatic_v12_recovery(11);
    }

    #[cfg(all(test, feature = "lang-rust"))]
    fn definition_startup_switch(cached: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let roots: Vec<String> = ["a", "b"].iter().map(|name| {
            let path = tmp.path().join(name);
            std::fs::create_dir_all(&path).unwrap();
            crate::clean_path(&std::fs::canonicalize(path).unwrap().to_string_lossy())
        }).collect();
        std::fs::write(Path::new(&roots[0]).join("a.rs"), "pub fn from_a() {}\n").unwrap();
        std::fs::write(Path::new(&roots[1]).join("b.rs"), "pub fn from_b() {}\n").unwrap();
        let mut ctx = mcp::handlers::HandlerContext {
            index_base: tmp.path().join("indexes"), server_ext: "rs".into(),
            def_extensions: vec!["rs".into()], ..Default::default()
        };
        {
            let mut ws = ctx.workspace.write().unwrap();
            ws.set_dir(roots[0].clone());
            ws.mode = mcp::handlers::WorkspaceBindingMode::DotBootstrap;
        }
        *ctx.index.write().unwrap() = ContentIndex { root: roots[0].clone(), ..Default::default() };
        ctx.content_ready.store(true, Ordering::Release);
        if cached {
            let index = definitions::build_definition_index(&definitions::DefIndexArgs {
                dir: roots[1].clone(), ext: "rs".into(), threads: 1, respect_git_exclude: false,
            });
            definitions::save_definition_index(&index, &ctx.index_base).unwrap();
            std::fs::write(Path::new(&roots[1]).join("b.rs"), "pub fn uncached_b() {}\n").unwrap();
        }
        let defs = Arc::new(RwLock::new(definitions::DefinitionIndex::default()));
        ctx.def_index = Some(Arc::clone(&defs));
        let barrier = defs.read().unwrap();
        let terminal = Arc::new(AtomicBool::new(false));
        start_definition_index_build(
            Arc::clone(&defs), definitions::DefIndexArgs {
                dir: roots[0].clone(), ext: "rs".into(), threads: 1, respect_git_exclude: false,
            }, ctx.index_base.clone(), Arc::clone(&ctx.workspace),
            Arc::clone(&ctx.def_building), Arc::clone(&ctx.def_ready), Arc::clone(&terminal),
        );
        let wait = |predicate: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !predicate() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(predicate(), "background definition switch timed out");
        };
        wait(&|| definitions::load_definition_index(&roots[0], "rs", &ctx.index_base).is_ok());
        let ctx = Arc::new(ctx);
        let next_ctx = Arc::clone(&ctx);
        let next_dir = roots[1].clone();
        let switch = std::thread::spawn(move || mcp::handlers::dispatch_tool(
            &next_ctx, "xray_reindex", &serde_json::json!({"dir":next_dir,"ext":["rs"]}),
        ));
        wait(&|| code_xray::path_eq(&ctx.server_dir(), &roots[1]));
        drop(barrier);
        let response = switch.join().unwrap();
        assert!(!response.is_error, "{}", response.content[0].text);
        wait(&|| terminal.load(Ordering::Acquire) && !ctx.def_building.load(Ordering::Acquire));
        assert!(ctx.def_ready.load(Ordering::Acquire));
        let defs = defs.read().unwrap();
        assert!(code_xray::path_eq(&defs.root, &roots[1]));
        assert!(defs.definitions.iter().any(|d| d.name == "from_b"));
        assert!(!defs.definitions.iter().any(|d| d.name == "from_a" || d.name == "uncached_b"));
    }

    #[test]
    #[cfg(feature = "lang-rust")]
    fn serve_definition_startup_switch_builds_latest_workspace() {
        definition_startup_switch(false);
    }

    #[test]
    #[cfg(feature = "lang-rust")]
    fn serve_definition_startup_switch_preserves_loaded_cache() {
        definition_startup_switch(true);
    }

    /// Save-failure smoke test (2026-05-05) for `load_or_build_definition_index`'s
    /// background-build path. Same shape and same documentary-only caveat as
    /// `serve_load_or_build_content_index_save_failure_keeps_fresh_in_memory_index`
    /// (see that test's doc-comment for the mutation-killing-impossibility
    /// analysis). Catches grosser regressions: removed save call, missing
    /// fallback, or BG build never publishing on save failure.
    #[test]
    #[cfg(feature = "lang-csharp")]
    fn serve_load_or_build_definition_index_save_failure_keeps_fresh_in_memory_index() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ws_def_save_fail");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("seed.cs"),
            "public class DefSaveFailUniqZzqqMarker {}",
        ).unwrap();

        // Force save_definition_index to fail by pointing idx_base at a regular file.
        let idx_base = tmp.path().join("not_a_dir.dat");
        std::fs::write(&idx_base, b"placeholder").unwrap();

        let extensions = vec!["cs".to_string()];
        let def_ready = Arc::new(AtomicBool::new(false));
        let def_build_terminal = Arc::new(AtomicBool::new(false));
        let def_building = Arc::new(AtomicBool::new(false));

        let (def_index_opt, _exts, _reconcile_exts, _effective) = load_or_build_definition_index(
            &dir.to_string_lossy(),
            &extensions,
            &idx_base,
            "cs",
            false, // is_unresolved
            true,  // definitions_enabled
            &def_ready,
            &def_build_terminal,
            &def_building,
            false, // CLI flag (irrelevant for save-failure semantics)
            1,     // build_threads
            &Arc::new(RwLock::new(mcp::handlers::determine_initial_binding(
                &dir.to_string_lossy(), &extensions, false,
            ))),
        );

        let def_index = def_index_opt.expect("definitions_enabled=true must yield Some(arc)");

        // Wait for background build to publish to the def_index Arc.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline
            && !def_build_terminal.load(Ordering::Acquire)
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            def_build_terminal.load(Ordering::Acquire),
            "background build did not signal def_build_terminal within timeout"
        );

        // Verify the in-memory def index has the fresh symbol despite save failure.
        let def_idx = def_index.read().unwrap();
        assert_eq!(
            def_idx.definition_generation, 2,
            "background publication must advance beyond the completed build generation"
        );
        assert!(
            def_idx.definitions.iter().any(|d| d.name.contains("DefSaveFailUniqZzqqMarker")),
            "in-memory def index must contain freshly-built symbol despite save failure; got {} definitions",
            def_idx.definitions.len()
        );
    }

#[cfg(test)]
mod serve_thread_budget_tests {
    use super::compute_budget_split;

    #[test]
    fn neither_needs_build() {
        let (c, d) = compute_budget_split(24, None, None, false, false);
        assert_eq!(c, 0);
        assert_eq!(d, 0);
    }

    #[test]
    fn only_content_needs_build() {
        let (c, d) = compute_budget_split(24, None, None, true, false);
        assert_eq!(c, 24, "content gets full budget when def doesn't need build");
        assert_eq!(d, 0);
    }

    #[test]
    fn only_def_needs_build() {
        let (c, d) = compute_budget_split(24, None, None, false, true);
        assert_eq!(c, 0);
        assert_eq!(d, 24, "def gets full budget when content doesn't need build");
    }

    #[test]
    fn both_need_build_splits_budget() {
        let (c, d) = compute_budget_split(24, None, None, true, true);
        assert_eq!(c, 12, "content gets half");
        assert_eq!(d, 12, "def gets the remainder");
        assert_eq!(c + d, 24, "sum equals total");
    }

    #[test]
    fn both_need_build_odd_total() {
        let (c, d) = compute_budget_split(7, None, None, true, true);
        assert_eq!(c, 3, "content gets floor(7/2)");
        assert_eq!(d, 4, "def gets ceiling");
        assert_eq!(c + d, 7);
    }

    #[test]
    fn both_need_build_small_total() {
        let (c, d) = compute_budget_split(2, None, None, true, true);
        assert!(c >= 1);
        assert!(d >= 1);
        assert!(c + d <= 3, "no oversubscription on 2-core machine");
    }

    #[test]
    fn both_need_build_single_core() {
        // On a 1-core machine both get 1 thread (sum=2). This is intentional:
        // serializing would double wall time. Content walk is mostly I/O-bound
        // and does not compete heavily with CPU-bound def parsing.
        let (c, d) = compute_budget_split(1, None, None, true, true);
        assert!(c >= 1, "content gets at least 1");
        assert!(d >= 1, "def gets at least 1");
    }

    #[test]
    fn env_override_content_threads() {
        let (c, d) = compute_budget_split(24, Some(6), None, true, true);
        assert_eq!(c, 6, "env override sets content threads");
        assert_eq!(d, 24, "def gets full budget when content has explicit override");
    }

    #[test]
    fn env_override_def_threads() {
        let (c, d) = compute_budget_split(24, None, Some(4), true, true);
        assert_eq!(c, 24, "content gets full budget when def has explicit override");
        assert_eq!(d, 4, "env override sets def threads");
    }

    #[test]
    fn env_override_both() {
        let (c, d) = compute_budget_split(24, Some(3), Some(5), true, true);
        assert_eq!(c, 3);
        assert_eq!(d, 5);
    }

    #[test]
    fn env_override_not_needed_ignored() {
        // Even if env says 6, if content doesn't need build, result is 0.
        let (c, d) = compute_budget_split(24, Some(6), Some(4), false, false);
        assert_eq!(c, 0);
        assert_eq!(d, 0);
    }

    #[test]
    fn env_override_content_only_build() {
        let (c, d) = compute_budget_split(24, Some(8), None, true, false);
        assert_eq!(c, 8);
        assert_eq!(d, 0);
    }
}
