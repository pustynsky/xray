# Concurrency Model

## Overview

The system uses four distinct concurrency strategies depending on the operation phase:

| Phase           | Strategy                                     | Primitives                                            | Why                                                |
| --------------- | -------------------------------------------- | ----------------------------------------------------- | -------------------------------------------------- |
| Index build     | Thread pool (parallel walk + parallel parse) | `WalkBuilder::build_parallel()`, `std::thread::scope` | CPU-bound, embarrassingly parallel                 |
| Async startup   | Background thread(s) + atomic flags          | `std::thread::spawn`, `Arc<AtomicBool>`               | Event loop starts immediately, no client timeout   |
| MCP server      | Single-threaded event loop                   | Sequential stdin line reads, bounded `.take()`        | JSON-RPC is inherently sequential                  |
| File watcher    | Dedicated OS thread + shared state           | `Arc<RwLock<T>>`, `mpsc::channel`                     | Must not block the event loop                      |

```mermaid
graph TB
    subgraph "Build Phase (multi-threaded)"
        W1[Walker Thread 1]
        W2[Walker Thread 2]
        WN[Walker Thread N]
        W1 --> M1["Mutex<Vec<FileEntry>>"]
        W2 --> M1
        WN --> M1
        M1 --> CHUNK[Chunk files across N threads]
        CHUNK --> T1[Tokenizer Thread 1<br/>local HashMap]
        CHUNK --> T2[Tokenizer Thread 2<br/>local HashMap]
        CHUNK --> TN[Tokenizer Thread N<br/>local HashMap]
        T1 --> MERGE[Sequential Merge]
        T2 --> MERGE
        TN --> MERGE
    end

    subgraph "Async Startup (up to 3 background threads)"
        BG1[Background Thread 1<br/>build_content_index] -->|write lock + AtomicBool| IDX2["Arc<RwLock<ContentIndex>>"]
        BG2[Background Thread 2<br/>build_definition_index] -->|write lock + AtomicBool| DIDX2["Arc<RwLock<DefinitionIndex>>"]
        BG3[Background Thread 3<br/>build git history cache] -->|write lock + AtomicBool| GIT2["Arc<RwLock<Option<GitHistoryCache>>>"]
        WARM[Trigram Pre-warm Thread] -->|read lock| IDX2
    end

    subgraph "Server Phase"
        STDIN[stdin reader<br/>single thread] -->|read lock| IDX["Arc<RwLock<ContentIndex>>"]
        STDIN -->|read lock| DIDX["Arc<RwLock<DefinitionIndex>>"]
        STDIN -->|read lock| GITC["Arc<RwLock<Option<GitHistoryCache>>>"]
        STDIN -->|check| FLAGS["AtomicBool: content_ready, def_ready, git_cache_ready"]

        WT[Watcher Thread] -->|write lock| IDX
        WT -->|write lock| DIDX
    end
```

## Phase 1: Parallel Index Build

### File Walk (ignore crate)

The `ignore` crate (from ripgrep) provides `WalkBuilder::build_parallel()` which spawns N threads, each walking a subtree of the directory. Results are collected via a `Mutex<Vec<T>>`:

```rust
let file_data: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

builder.build_parallel().run(|| {
    Box::new(move |result| {
        // Each thread pushes to shared vec
        file_data.lock().unwrap().push((path, content));
        ignore::WalkState::Continue
    })
});
```

**Lock contention:** Minimal. Each thread holds the mutex only for ~100ns (one `Vec::push`). With 24 threads and ~49K files, the mutex is acquired ~2K times per thread. The `ignore` crate's internal work distribution ensures threads process different directory subtrees, so lock acquisitions are spread over time.

### Content Index Build

Both file walk and tokenization are parallelized. After the parallel walk collects `Vec<(path, content)>`, the files are chunked and tokenized in parallel using `std::thread::scope`:

```
[Parallel Walk] → Vec<(path, content)> → [Parallel Tokenize: chunk files across N threads]
                                           → per-thread local HashMap
                                           → [Sequential Merge: combine local indexes]
```

```rust
let num_tok_threads = thread_count.max(1);
let tok_chunk_size = file_count.div_ceil(num_tok_threads).max(1);

let chunk_results: Vec<_> = std::thread::scope(|s| {
    let handles: Vec<_> = file_data.chunks(tok_chunk_size)
        .enumerate()
        .map(|(chunk_idx, chunk)| {
            let base_file_id = (chunk_idx * tok_chunk_size) as u32;
            s.spawn(move || {
                let mut local_index: HashMap<String, Vec<Posting>> = HashMap::new();
                // tokenize each file in chunk into local_index
            })
        }).collect();
    handles.into_iter().map(|h| h.join().unwrap()).collect()
});

// Sequential merge: ~50ms for 57M tokens
for (local_files, local_counts, local_index, local_total) in chunk_results {
    for (token, postings) in local_index {
        index.entry(token).or_default().extend(postings);
    }
}
```

**Design:** Each thread builds a completely independent local `HashMap<String, Vec<Posting>>` — no shared mutable state, no locks during tokenization. The merge step is sequential but fast (~50ms) because it only moves pre-built `Vec<Posting>` entries. Memory overhead is bounded: each thread's local index is a subset of the global index, and the merge transfers ownership rather than cloning.

**Benchmark (65K files, 57M tokens, 24-core CPU):** Parallel tokenization reduced content index build from 44s to 22s (2× speedup). The merge step is <1% of total time.

### Definition Index Build

Definition parsing IS parallelized because tree-sitter parsing is CPU-intensive (~16-32s for ~48K files depending on CPU):

```rust
let chunks: Vec<Vec<(u32, String)>> = files.chunks(chunk_size).collect();

std::thread::scope(|s| {
    for chunk in chunks {
        s.spawn(move || {
            let mut cs_parser = tree_sitter::Parser::new();
            // TS/TSX/Rust parsers are lazy-initialized only when needed
            let mut ts_parser: Option<Parser> = None;
            let mut tsx_parser: Option<Parser> = None;
            let mut rs_parser: Option<Parser> = None;

            for (file_id, path) in chunk {
                match extension {
                    "cs" => parse_csharp(&mut cs_parser, ...),
                    "ts" => {
                        let p = ts_parser.get_or_insert_with(|| make_ts_parser());
                        parse_typescript(p, ...);
                    }
                    "tsx" => {
                        let p = tsx_parser.get_or_insert_with(|| make_tsx_parser());
                        parse_typescript(p, ...);
                    }
                    "rs" => {
                        let p = rs_parser.get_or_insert_with(|| make_rs_parser());
                        parse_rust(p, ...);
                    }
                    "sql" => parse_sql_regex(...), // regex-based, no tree-sitter
                }
            }
        });
    }
});
// Merge: sequential, ~50ms for ~846K definitions + ~2.4M call sites
```

**Key details:**

- tree-sitter `Parser` is `!Send` (contains internal mutable state). Each thread creates its own parser instance. This is intentional — tree-sitter parsers reuse internal memory allocations across parse calls, making per-thread parsers more efficient than a shared pool.
- **Lazy parser initialization:** TS/TSX/Rust parsers are created via `Option<Parser>` + `get_or_insert_with()` only when a thread encounters a file with that extension. For C#-only projects (the common case), TypeScript/Rust grammars are never loaded, saving ~2s per parser per thread. The `def_exts` parameter in `serve.rs` filters to the intersection of `--ext` and supported languages (`cs`, `ts`, `tsx`, `sql`, `rs`), so unnecessary grammars are never even considered. SQL files use a regex-based parser (no tree-sitter grammar needed).
- **Feature-gated parsers:** Each tree-sitter language parser is behind a Cargo feature flag (`lang-csharp`, `lang-typescript`, `lang-rust`, `lang-xml`). The SQL parser is regex-based and always compiled (no Cargo feature gate). XML is on-demand only — it is parsed per `xray_definitions` request rather than persisted into the definition index. The `definition_extensions()` function returns only the languages enabled at compile time. Missing parsers emit a warning at startup.

## Phase 2: MCP Server Event Loop

The server uses a deliberately simple single-threaded model with bounded reads and graceful shutdown:

```rust
let shutdown_flag = Arc::new(AtomicBool::new(false));
ctrlc::set_handler(move || {
    shutdown_flag.store(true, Ordering::SeqCst);
});

let mut reader = stdin.lock();
let mut line = Vec::new();
loop {
    line.clear();
    let size = reader.by_ref().take(MAX_REQUEST_BYTES as u64 + 1).read_until(b'\n', &mut line)?;
    if size == 0 { break; }
    if shutdown_flag.load(Ordering::SeqCst) { break; }
    if size > MAX_REQUEST_BYTES {
        drain_oversized_request(&mut reader, &mut line)?;
        continue;
    }
    let request: JsonRpcRequest = serde_json::from_str(std::str::from_utf8(&line)?.trim())?;
    let response = handle_request(&ctx, &request.method, &request.params, id);
    writeln!(stdout, "{}", serde_json::to_string(&response)?);
}

// On exit (EOF or Ctrl+C): save indexes to disk
save_indexes_on_shutdown(&ctx);
```

**Why not async/tokio?**

- MCP over stdio is inherently sequential — one request at a time on stdin
- Each query takes ~0.6ms (HashMap lookup + TF-IDF scoring, measured) — async overhead would exceed query time
- No I/O multiplexing needed — single input source (stdin), single output (stdout)
- Adding tokio would increase binary size and compile time significantly

**Bounded reads:** The [request size limit](#request-size-limits) applies to each message, not the entire input stream.

**Graceful shutdown:** On EOF or Ctrl+C/SIGTERM, the server saves both content and definition indexes to disk via `save_indexes_on_shutdown()`. This preserves incremental watcher updates that were only held in memory.

**Read lock acquisition:** Each query acquires a read lock on the index. Multiple concurrent reads are allowed by `RwLock`, but since we're single-threaded, there's never actual read-read contention. The lock exists to synchronize with the watcher thread and the background build thread (during async startup).

## Phase 2.5: Async Startup (Background Index Build)

When no pre-built index exists on disk (first run), the server spawns background threads to build indexes without blocking the event loop:

```
cmd_serve()
  ├── empty ContentIndex in Arc<RwLock>
  ├── empty DefinitionIndex in Arc<RwLock>
  ├── content_ready = Arc<AtomicBool>(false)
  ├── def_ready = Arc<AtomicBool>(false)
  ├── git_cache_ready = Arc<AtomicBool>(false)
  │
  ├── try load content from disk → if found:
  │     swap + set ready flag (synchronous, < 3s)
  │     + spawn trigram pre-warm thread (read lock)
  │   else: std::thread::spawn → build + save + drop + reload + swap + set ready flag
  │
  ├── try load definitions from disk → if found:
  │     swap + set ready flag (synchronous)
  │   else: std::thread::spawn → build + save + drop + reload + swap + set ready flag
  │
  ├── std::thread::spawn → build/load git history cache + set git_cache_ready
  │
  └── run_server() ← starts immediately
        └── dispatch_tool checks AtomicBool before each search tool
```

**Synchronization:**

- `AtomicBool` with `Release`/`Acquire` ordering gates tool readiness — cheap (no lock contention)
- Background thread acquires a single write lock to swap the fully-built index into the `Arc<RwLock>`, then sets the `AtomicBool` flag
- Tools that bypass content readiness include `xray_help`, `xray_info`, `xray_definitions`, `xray_fast` and git tools.
- `xray_grep` requires content readiness. `xray_definitions` requires definition readiness.
- `xray_callers` requires both indexes. If both are building it reports the definition phase first.
- `xray_reindex` during background build returns "already building" error to prevent double-builds

**Drop-and-reload pattern (memory optimization):**

Background build threads use a build → save → drop → reload pattern to eliminate allocator fragmentation:

```
build_content_index() → save to disk → drop(build result)
  → mimalloc_collect() → load_content_index() from disk → swap into Arc<RwLock>
```

Building creates many temporary allocations that fragment the heap. Reloading from the serialized binary gives compact contiguous memory, saving ~1.5 GB of RAM. The same pattern is used for the definition index.

**Trigram pre-warm:** Cache startup snapshots dirty token keys synchronously
before reverse-map initialization, then builds offline. The same gate protects
startup, edits, watcher work and queries. Dirty stays set until publication;
failed spawn or panic releases the gate without marking stale tokens ready.

## Phase 3: File Watcher

The effective content extensions come from the live content index, including
startup caches loaded through the fallback with a wider or reordered set. Reindexing
restarts the watcher and periodic rescan when either the workspace or those
extensions change. Definition extensions retain their separate configured scope.
Generation checks stop outgoing loops, but cannot cancel work already in progress.
Content batches and reconciliation therefore compare their captured extension
scope with the live metadata under the content-index write lock before applying
changes. A stale scope is discarded without preventing independent definition
updates. Reconciliation also checks before preparing changes from its disk snapshot.

The watcher runs on a dedicated OS thread spawned at server startup:

```mermaid
sequenceDiagram
    participant OS as OS (ReadDirectoryChangesW)
    participant Watcher as Watcher Thread
    participant Channel as mpsc::channel
    participant Index as "Arc<RwLock<ContentIndex>>"

    OS->>Channel: FileCreate event
    OS->>Channel: FileModify event
    OS->>Channel: FileModify event

    Note over Watcher: recv_timeout(500ms)
    Note over Watcher: Debounce window expires

    Watcher->>Watcher: Batch: 3 dirty files
    Watcher->>Index: write lock acquired
    Note over Index: Server reads blocked (~5ms)
    Watcher->>Index: incremental update
    Watcher->>Index: write lock released
    Note over Index: Server reads resume
```

### Startup Reconciliation

Before entering the event loop, the watcher performs reconciliation to catch files added/modified/removed while the server was offline.

**Definition index** uses lock-free reconciliation (`reconcile_definition_index_nonblocking`):
- Phase 1: Walk filesystem (NO lock) ~3s
- Phase 2: Read lock to determine changed files (~instant)
- Phase 3: Parse all changed files in parallel via `thread::scope` (NO lock) — the slow part
- Phase 4: Write lock to apply results (<500ms)

During Phase 3, MCP queries work normally on old index data — users don't notice reconciliation.

**Content index** still uses synchronous reconciliation under a write lock.

Reconciliation details:

1. Walk the filesystem to collect all matching files with their mtime
2. Compare against the in-memory index (loaded from disk cache):
   - **Added** files: exist on disk but not in `path_to_id` → tokenize and add
   - **Modified** files: exist in both but `mtime > index.created_at - 2s` → re-tokenize
   - **Deleted** files: exist in `path_to_id` but not on disk → remove
3. Both content index and definition index are reconciled independently

Full builds record the start of the scan in `created_at`, so reconciliation can
catch an edit made after the builder read a file. A targeted edit or watcher
batch does not advance this scope-wide watermark. Content rebuilds use a
separate in-memory revision: a rebuild stages its cache off-lock and replaces
the cache and live index only if both the workspace and content revision still
match. If `xray_reindex` reports that the content index changed during rebuild,
retry the command; the newer live index remains available. A queued watcher
batch can cause this conflict even after a synchronous `xray_edit` is visible.

This runs synchronously on the watcher thread. File events arriving during reconciliation are buffered in the `mpsc::channel` and processed in the next debounce cycle.

### Debounce Strategy

File events are collected into a `HashSet<PathBuf>` (deduplicating rapid saves of the same file) and processed in batch after the debounce window:

```rust
loop {
    match rx.recv_timeout(Duration::from_millis(debounce_ms)) {
        Ok(event) => {
            if is_inside_git_dir(path) { continue; } // filter .git internals
            dirty_files.insert(path);
        }
        Err(Timeout) => {
            // Process batch via batch_purge + re-tokenize
            if !process_batch(&index, &def_index, &mut dirty_files, &mut removed_files) {
                break; // RwLock poisoned — exit thread
            }
        }
    }
}
```

**`.git` directory filtering:** Events inside `.git/` are silently skipped — git operations generate massive event floods and `.git/config` would match the "config" extension filter.

### Batch Purge (Efficient Multi-File Updates)

When multiple files change at once (git pull, branch switch), the watcher uses `batch_purge_files` to remove stale postings for ALL changed files in a single O(total_postings) pass, instead of N sequential scans:

| Scenario        | Old behavior (sequential)   | New behavior (batch_purge)   |
| --------------- | --------------------------- | ---------------------------- |
| 1 file saved    | ~50-100ms (single purge)    | ~50-100ms (single purge)     |
| 10 files (PR)   | ~500ms (10 scans)           | ~100ms (1 scan + re-tokenize)|
| 300 files (git pull) | ~30s (300 scans)       | ~500ms (1 scan)              |
| 10K files (checkout) | ~120s (10K scans)      | ~500ms (1 scan)              |

Applied content changes invalidate the trigram and signal a shared worker. It
waits for 1 s of quiet after both the last applied update and the latest
content-extension notification outside `.git`. The notify callback records
activity before enqueueing, even during autosave. Notifications alone cannot
start a rebuild. During continuous activity, the first pending update sets a
30 s deadline that later events cannot move. The gate is released after one
attempt, even when the snapshot lost a generation race. A pending
update schedules one more attempt; a clean index needs no work. The worker exits
when idle. Workspace changes cancel pending work and join outside index locks;
shutdown closes scheduling and joins before saving. Both transitions may wait
for one full build already in progress. Wide queries can rebuild on
demand or scan the current dictionary if an update raced their snapshot.

### Dual Index Updates

When `--definitions` is enabled, the watcher updates both indexes. Content and definition indexes are updated via separate functions with independent write locks:

```rust
// Content index update
fn update_content_index(index, removed_clean, dirty_clean) -> bool {
    match index.write() {
        Ok(mut idx) => { /* batch_purge + re-tokenize */ }
        Err(e) => { return false; } // poisoned — signal exit
    }
    true
}

// Definition index update
fn update_definition_index(def_index, removed_clean, dirty_clean) -> bool {
    if let Some(def_idx) = def_index {
        match def_idx.write() {
            Ok(mut idx) => { /* remove + re-parse */ }
            Err(e) => { return false; } // poisoned — signal exit
        }
    }
    true
}
```

**Important:** The two indexes are updated sequentially, not atomically. There's a brief window where the content index is updated but the definition index is stale. This is acceptable because:

1. The window is <5ms per file
2. Queries that use both indexes (xray_callers) will see slightly stale definition data, which at worst means a caller might be missing from the tree until the next update cycle
3. True atomicity would require either a single lock for both indexes (reducing read concurrency) or a transaction log (complexity not justified)

### Periodic Rescan (Fail-Safe for Missed Events)

The `notify` crate is **best-effort**: on every platform, the OS may drop file events under load. On Windows, `ReadDirectoryChangesW` has a finite buffer that overflows during event floods (e.g., immediately after `git checkout && git pull`). When this happens silently, the in-memory indexes drift from the on-disk state until the server is restarted or `xray_reindex` is called manually.

Both the event watcher and periodic rescan wait until the initial content and definition builds are terminal and neither build owner is active before reconciling. Terminal includes failed builds and disabled definitions; query readiness remains a separate signal. Active owner flags also protect watcher restarts while companion indexes rebuild after a workspace switch. The definition companion builder uses the existing building-flag guard to release its ownership even on panic. The event watcher subscribes before waiting, so notifications are buffered during the build. A slow build emits a warning every 300 seconds but never bypasses this barrier. Changing the watcher generation cancels the wait.

The isolated regression below holds build-completion signals pending while the real watcher and rescan workers cross the production 300-second threshold. It is ignored by default because it takes over five minutes; it does not require slowing a real repository or constructing a large parser workload.

```powershell
cargo test --bin xray initial_build_production_workers_hold_past_300_seconds -- --ignored --nocapture
```

To bound that drift, `start_periodic_rescan` (spawned from `cmd_serve` alongside `start_watcher`) runs a dedicated thread that ticks every `--rescan-interval-sec` seconds (default 300 s, minimum 10 s). Its first interval starts after the initial builds finish, rather than at process startup. This prevents a slow cold build from triggering concurrent whole-repository reconciliation against empty indexes. Each tick:

1. Walks the workspace once via `scan_dir_state` (the same walker the live event loop uses, so `.git/` and ignore-file rules match).
2. Checks content and file-list drift, Angular template drift, and pending definition work. If content and Angular templates are current, it also compares indexed source file mtimes from the walk with the definition scan watermark.
3. Reconciles content when it drifts, and reconciles definitions on content drift, definition drift, or pending definition work. Content or file-list drift also marks the file list dirty so the next `xray_fast` rebuilds.

```mermaid
sequenceDiagram
    participant FS as Filesystem
    participant Notify as notify backend
    participant Watcher as Watcher Thread
    participant Rescan as Rescan Thread
    participant Index as Indexes

    FS->>Notify: file created
    Notify-->>Watcher: event lost (buffer overflow)
    Note over Watcher: never reaches process_batch
    Note over Index: stale (file invisible to xray_fast/xray_grep)

    Note over Rescan: sleep N seconds (slice = 500ms)
    Rescan->>FS: scan_dir_state walk
    Rescan->>Index: read locks (compute drift)
    Rescan->>Index: write locks (reconcile)
    Note over Index: drift resolved within one interval
```

**Sleep granularity.** The thread sleeps in 500 ms slices (`RESCAN_SHUTDOWN_POLL`) and checks `watcher_generation` between slices. This keeps idle CPU at zero while still terminating the thread within ~500 ms of a workspace switch (rather than waiting up to a full interval).

**Observability.** Each tick that detects drift increments `WatcherStats::periodic_rescan_drift_events` (exposed via `xray_info["watcher"]["periodicRescanDriftEvents"]`). This is a signal to investigate, not proof of a missed notification: a successfully applied targeted update can still be newer than the last workspace scan watermark.

**Cost.** On the happy path (no drift or pending work), the source mtime check reuses the workspace walk and no index reconciliation runs.

**Disabling.** `--no-periodic-rescan` skips the thread entirely. The minimum interval (`MIN_RESCAN_INTERVAL_SEC = 10` s) prevents accidentally scheduling a self-DoS on a large workspace via `--rescan-interval-sec 1`.

## Lock Ordering Contract

The server holds four `RwLock`s that can appear on the same call stack.
To eliminate the AB/BA deadlock class once and for all, **all code paths
MUST acquire these locks in the following global order** and release
them in reverse:

```
1. ctx.index       (Arc<RwLock<ContentIndex>>)
2. ctx.def_index   (Arc<RwLock<DefinitionIndex>>)
3. ctx.file_index  (Arc<RwLock<Option<FileIndex>>>)
4. ctx.git_cache   (Arc<RwLock<Option<GitHistoryCache>>>)
```

Startup and cross-workspace definition publication also take a short `ctx.workspace` read lock **after** acquiring `ctx.def_index`. The generation and directory check, index replacement, and ready/building flag updates happen under that guard. A cross-workspace build request resets readiness and claims the building flag under a workspace **write** lock, preventing a lost handoff to a finishing worker. Workspace mutation must release its workspace lock before acquiring an index lock. The active worker follows the latest workspace when its result becomes stale; a cache loaded by a later switch takes precedence over that worker.

### Rationale

Rust's `std::sync::RwLock` gives pending writers priority over fresh
readers on both Linux (glibc) and Windows (SRWLOCK). That means any
inconsistent ordering between two read-heavy handlers can deadlock if a
watcher write lands between the two acquisitions:

1. Handler A holds `index.read()`, wants `def_index.read()`.
2. Watcher wants `index.write()` — blocked behind A.
3. Handler B holds `def_index.read()`, wants `index.read()` —
   blocks behind the pending writer.
4. A now wants `def_index.read()` — blocked behind B.
5. Deadlock: A → writer → B → A.

A fixed global order breaks cycle formation by construction.

### Invariants

- **Holding lock (N) without first acquiring lock (M < N) is
  FORBIDDEN when both locks are needed on the same call stack.**
  If a handler needs `def_index` and also reaches into `ContentIndex`
  (e.g. `handle_contains_line_mode` resolving a file path), it MUST
  acquire `ctx.index.read()` first and pass the guard down — not grab
  it in the middle of a def-index critical section.
- **Dropping out of order is fine.** The rule governs acquisition
  order only; compilers can drop guards in any order without
  reintroducing the cycle.
- **Single-lock paths are unconstrained.** A handler that only touches
  one of the four locks has no ordering obligation.
- **Locks not in this list (e.g. `Mutex<Vec<FileEntry>>` inside the
  parallel build) are local to one phase and do not interact with the
  four shared locks above.**

### Current conformance

| Call path                                         | Order observed           | Status                    |
| ------------------------------------------------- | ------------------------ | ------------------------- |
| `handle_xray_callers` (callers.rs)                | content → def            | ✅ conforms               |
| `handle_xray_definitions` + `containsLine` mode   | content → def            | ✅ conforms (MAJOR-9 fixed via `lock_order::content_read` → `lock_order::def_read`) |
| `unbind_workspace` (handlers/mod.rs)              | content → file_index     | ✅ conforms               |
| `xray_fast` handler                               | file_index only          | ✅ single-lock, unconstrained |
| `edit.rs` sync-reindex                            | content → def (+ file_index invalidate) | ✅ conforms |
| git handlers                                      | git_cache only           | ✅ single-lock, unconstrained |

### Enforcement

The contract is enforced in code by the dedicated `src/mcp/lock_order.rs`
module (lands as the MAJOR-8/MAJOR-9 follow-up). It provides both
guardrails the original plan called for:

- **Thin RAII guards** — `lock_order::content_read(&ctx.index)` and
  `lock_order::def_read(&ctx.def_index)` return `ContentReadGuard` /
  `DefReadGuard` types. The actual AB/BA check lives in
  `assert_can_acquire_content()`: in debug builds it `debug_assert!`s
  that the per-thread `DEF_READ_HELD` counter is zero (i.e. the caller
  is NOT already holding the def lock when it tries to take the content
  lock); in release builds it logs a `warn!` instead of panicking.
  `assert_can_acquire_def()` is intentionally a no-op — acquiring def
  AFTER content is the documented order, so it never needs to assert.
  Release happens automatically on `Drop`, so the lock-order counter
  cannot leak.
- **`// LOCK ORDER:` comment headers** at every multi-lock acquisition
  site (e.g. `handle_xray_definitions` in
  `src/mcp/handlers/definitions.rs`) cite this section explicitly so
  reviewers see the contract inline.

New handlers that touch two or more of the four shared locks MUST go
through the `lock_order::*` helpers; raw `RwLock::read()` / `write()`
acquisitions are reserved for single-lock paths and tests.

## Thread Safety Guarantees

| Data              | Owner                                       | Synchronization                             | Invariant                                                                                |
| ----------------- | ------------------------------------------- | ------------------------------------------- | ---------------------------------------------------------------------------------------- |
| `ContentIndex` | `Arc<RwLock<ContentIndex>>` | Readers include trigram snapshot and page-in. Writers include content publication, updates and trigram swap. | Dirty and token generation change together under the write lock. |
| `DefinitionIndex` | `Arc<RwLock<DefinitionIndex>>`              | Same as ContentIndex.                       | Multi-indexes (name, kind, attr, etc.) always consistent within a single write.          |
| `GitHistoryCache` | `Arc<RwLock<Option<GitHistoryCache>>>`      | Write: background build thread (once). Read: server thread (git tools). | `Option<T>` — `None` until cache is built; git tools fall back to CLI when unavailable. |
| `content_ready`   | `Arc<AtomicBool>`                           | Write: background build thread (once). Read: server thread (every dispatch). | `Ordering::Release` on write, `Ordering::Acquire` on read — guarantees index data is visible. |
| `def_ready`       | `Arc<AtomicBool>`                           | Same as `content_ready`.                    | Same guarantee.                                                                          |
| `git_cache_ready` | `Arc<AtomicBool>`                           | Same as `content_ready`.                    | Same guarantee. Git tools fall back to CLI when false.                                   |
| `current_branch`  | `Option<String>` (owned by `HandlerContext`)| No sharing — read-only after startup.       | Set once in `cmd_serve()`, immutable for the server lifetime.                            |
| stdin/stdout      | MCP server thread (exclusive)               | No sharing.                                 | All JSON-RPC I/O on single thread.                                                       |
| stderr            | Any thread                                  | OS-level line buffering.                    | Log lines may interleave but each `eprintln!` is atomic per line.                        |

## Potential Issues and Mitigations

### RwLock Poisoning

If the watcher thread panics while holding a write lock, the `RwLock` becomes poisoned. The watcher's `process_batch()` function detects poisoning and exits the watcher thread gracefully with an error message (`"RwLock poisoned, watcher thread exiting to avoid infinite error loop"`). The server continues operating with the last good index state but without live file watching. The only recovery is restarting the server.

### Watcher Thread Crash

If the watcher thread panics (e.g., out of memory during reindex), the `_watcher` handle is dropped, which stops the file notifications. The server continues operating with a stale index. Detection: no `[watcher]` log messages after a file change.

### Graceful Shutdown

On EOF (stdin closed) or Ctrl+C/SIGTERM, the server saves both content and definition indexes to disk via `save_indexes_on_shutdown()`. This preserves incremental watcher updates that were only held in memory, so the next server startup can load them without a full rebuild.

### Backpressure

If the server is processing a long query (e.g., `xray_callers` with depth=10), incoming file events queue up in the `mpsc::channel`. The channel is unbounded, so events are never lost. They'll be processed in the next debounce window after the query completes.

### Request Size Limits

The server and shared proxy accept up to 10 MiB per request, including a newline if the client sends one. At EOF, a final request can use all 10 MiB without a newline. The proxy then forwards the original bytes and signals EOF to the backend before waiting for the reply.

Both readers use at most one extra byte to detect overflow before decoding UTF-8. If that byte is the newline, the next read starts a new request. Otherwise they discard bytes through the newline or EOF in chunks of at most 8 KiB, so a split UTF-8 character cannot interrupt recovery. If another 64 MiB passes without a newline, the session ends rather than reading indefinitely.

The standalone server logs and skips the oversized request. The shared proxy reports `-32600` with a null ID. Neither requires reconnecting after a successful discard.
