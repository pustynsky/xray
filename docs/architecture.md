# Architecture

> A code search engine built on inverted indexing, AST-based definition extraction, and an MCP server for AI agent integration.

## System overview

```mermaid
graph TB
    subgraph CLI["CLI Layer (clap)"]
        INDEX[xray index]
        FAST[xray fast]
        CIDX[xray content-index]
        GREP[xray grep]
        DIDX[xray def-index]
        SERVE[xray serve]
        INFO[xray info]
        DAUD[xray def-audit]
        CLEAN[xray cleanup]
        TIPS[xray tips]
    end

    subgraph Core["Core Engine"]
        WALK[Parallel Walker<br/>ignore crate]
        TOK[Tokenizer]
        TFIDF[TF-IDF Scorer]
        TSP[tree-sitter Parser]
        XMLOD[XML On-Demand<br/>Parser]
        CSTATS[Code Stats<br/>Analyzer]
    end

    subgraph Indexes["Index Layer"]
        FI[FileIndex<br/>.file-list]
        CI[ContentIndex<br/>.word-search]
        TRI[TrigramIndex<br/>in .word-search]
        DI[DefinitionIndex<br/>.code-structure]
        GC[GitHistoryCache<br/>.git-history]
    end

    subgraph MCP["MCP Server Layer"]
        PROTO[JSON-RPC 2.0<br/>Protocol]
        HAND[Tool Handlers]
        WATCH[File Watcher<br/>notify crate]
    end

    subgraph Storage["Persistent Storage"]
        DISK["%LOCALAPPDATA%/xray/"]
    end

    INDEX --> WALK --> FI
    CIDX --> WALK --> TOK --> CI --> TRI
    DIDX --> WALK --> TSP --> DI
    TSP --> CSTATS --> DI
    HAND --> XMLOD
    FAST --> FI
    GREP --> CI --> TFIDF
    SERVE --> PROTO --> HAND
    HAND --> CI
    HAND --> DI
    HAND --> GC
    WATCH --> CI
    WATCH --> DI
    FI --> DISK
    CI --> DISK
    DI --> DISK
    GC --> DISK
```

## Component architecture

### 1. Index layer

Three independent index types plus a git history cache. Each is tuned for a different query pattern:

| Index             | File    | Data Structure                  | Lookup                  | Purpose                  |
| ----------------- | ------- | ------------------------------- | ----------------------- | ------------------------ |
| `FileIndex`       | `.file-list`  | `Vec<FileEntry>`                | O(n) in-memory scan (~35ms / 100K files) | File name search         |
| `ContentIndex`    | `.word-search` | `HashMap<String, Vec<Posting>>` + `TrigramIndex` | O(1) per token, O(1) substring via trigrams | Full-text content search + substring search |
| `DefinitionIndex` | `.code-structure` | Multi-index `HashMap` set       | O(1) per name/kind/attr | Structural code search   |
| `GitHistoryCache` | `.git-history` | `HashMap<String, Vec<u32>>` + commit/author pools | O(1) per file path | Git history queries (sub-millisecond) |

All indexes share these properties:

- **Serialized with bincode**: fast binary format, zero-copy deserialization.
- **LZ4 frame-compressed on disk**: all index files (`.file-list`, `.word-search`, `.code-structure`) are wrapped in LZ4 frame compression via the `lz4_flex` crate (`FrameEncoder` / `FrameDecoder`). Files start with a 4-byte `LZ4S` magic header for format identification. Compression streams (no full intermediate buffer in memory). Typical ratio is ~4–5× (697 MB → ~150 MB for content indexes). Legacy uncompressed files still load; the loader detects the format by checking the magic header.
- **Stored deterministically**: file path is `hash(canonical_dir [+ extensions])` as hex.
- **Self-describing**: each index embeds its root directory, creation timestamp, and staleness threshold.
- **Independent**: can be built, loaded, or deleted without affecting the others.

### 2. Content index (inverted index)

The core data structure. Maps every token to the files and line numbers where it appears. **Language-agnostic**. The tokenizer splits on non-alphanumeric boundaries and lowercases the result. It needs no language grammar and works on any text file.

```
Forward view (conceptual):
  file_0.cs → [using, system, class, httpclient, getasync]
  file_1.cs → [namespace, test, httpclient, postasync]

Inverted view (actual storage):
  "httpclient" → [Posting{file_id:0, lines:[5,12]}, Posting{file_id:1, lines:[3]}]
  "getasync"   → [Posting{file_id:0, lines:[15]}]
```

**Key properties:**

- Token lookup is a single `HashMap::get()`. O(1).
- Each `Posting` stores `file_id` and `lines`, so line-level results need no file I/O.
- File paths live in a separate `Vec<String>` indexed by `file_id` for deduplication.
- `file_token_counts[file_id]` stores per-file token count for TF normalization.

**Watch-mode fields:**

- `path_to_id: Option<HashMap<PathBuf, u32>>`: path-based file lookup for watcher events (populated only with `--watch`).

**Error tracking fields:**

- `read_errors: usize`: number of files that failed to read during indexing (IO errors).
- `lossy_file_count: usize`: number of files that required lossy UTF-8 conversion.

### 3. Definition index (AST index)

**Language-specific** structural code search. Tree-sitter AST parsing for C#, TypeScript/TSX, Rust; regex parsing for SQL. Ten cross-referencing indexes over the same `Vec<DefinitionEntry>`, plus pre-computed call graphs and code complexity metrics:

```mermaid
graph LR
    subgraph DefinitionIndex
        DEFS["definitions: Vec&lt;DefinitionEntry&gt;"]

        subgraph CatA["Category A: def_idx as values"]
            NI["name_index: HashMap&lt;String, Vec&lt;u32&gt;&gt;"]
            KI["kind_index: HashMap&lt;Kind, Vec&lt;u32&gt;&gt;"]
            AI["attribute_index: HashMap&lt;String, Vec&lt;u32&gt;&gt;"]
            BTI["base_type_index: HashMap&lt;String, Vec&lt;u32&gt;&gt;"]
            FII["file_index: HashMap&lt;u32, Vec&lt;u32&gt;&gt;"]
            SI["selector_index: HashMap&lt;String, Vec&lt;u32&gt;&gt;"]
            TO["template_owners: HashMap&lt;String, Vec&lt;u32&gt;&gt;"]
            TP["template_parents: HashMap&lt;String, Vec&lt;u32&gt;&gt;"]
        end

        subgraph CatB["Category B: def_idx as keys"]
            MC["method_calls: HashMap&lt;u32, Vec&lt;CallSite&gt;&gt;"]
            CS["code_stats: HashMap&lt;u32, CodeStats&gt;"]
            AC["angular_components: HashMap&lt;u32, AngularComponentRecord&gt;"]
            TC["template_children: HashMap&lt;u32, Vec&lt;String&gt;&gt;"]
        end

        subgraph CatC["Category C: non-def_idx fields"]
            EM["extension_methods: HashMap&lt;String, Vec&lt;String&gt;&gt;"]
            DG["definition_generation: u64"]
            IF["input_fingerprints: HashMap&lt;String, DefinitionInputFingerprint&gt;"]
        end
    end

    NI -->|"index into"| DEFS
    KI -->|"index into"| DEFS
    AI -->|"index into"| DEFS
    BTI -->|"index into"| DEFS
    FII -->|"index into"| DEFS
    SI -->|"index into"| DEFS
    MC -->|"def_idx →"| DEFS
    CS -->|"def_idx →"| DEFS
    TC -->|"def_idx →"| DEFS
```

Each `DefinitionEntry` contains: `name`, `kind`, `file_id`, `line_start..line_end`, `parent` (containing class), `signature`, `modifiers`, `attributes`, `base_types`.

Each `CallSite` contains: `method_name`, `receiver_type` (resolved via field/constructor type declarations, DI-aware), `line`.

**Secondary indexes (Category A)** store `Vec<u32>` where each `u32` is a def_idx into `definitions`:

| Index | Key | Purpose |
|-------|-----|---------|
| `name_index` | lowercased name | Name-based lookup |
| `kind_index` | `DefinitionKind` enum | Filter by class/method/interface/etc. |
| `attribute_index` | lowercased attribute | C# attribute lookup (e.g., `[Test]`, `[ServiceProvider]`) |
| `base_type_index` | lowercased base type | Find implementations of an interface or base class |
| `file_index` | file_id | All definitions in a file; source of truth for active definitions |
| `selector_index` | Angular component selector | Map `<app-user-list>` to all matching `@Component` classes |
| `template_owners` | normalized template path | External template → owning component definitions |
| `template_parents` | child selector | Direct parent components using that selector |

**Data indexes (Category B)** store data keyed by def_idx:

| Index | Value | Purpose |
|-------|-------|---------|
| `method_calls` | `Vec<CallSite>` | Pre-computed call sites for instant callee lookups (direction "down") |
| `code_stats` | `CodeStats` | Cyclomatic/cognitive complexity, nesting, params, returns, calls, lambdas |
| `angular_components` | `AngularComponentRecord` | AST-derived selector and explicit inline/external/unavailable/dynamic/missing template state |
| `template_children` | `Vec<String>` | Angular template → child component selectors |

**Auxiliary fields (Category C):**

| Field | Purpose |
|-------|---------|
| `path_to_id` | Path → file_id lookup for watcher incremental updates |
| `extension_methods` | C# extension method name → static class names containing the extension |
| `parse_errors` | Files that failed to read during indexing |
| `lossy_file_count` | Files read with lossy UTF-8 conversion |
| `empty_file_ids` | Files parsed but producing 0 definitions |
| `definition_generation` | Monotonic generation bumped after a complete definition delta is applied |
| `input_fingerprints` | Normalized definition-source/external-template path → `(size, mtime_ns, SHA-256)` snapshot used by the current graph |
| `pending_definition_inputs` | Runtime-only path → retry state for transient reads or optimistic snapshot conflicts, plus observed `(size, mtime_ns)` revision; not persisted |

The `method_calls` map stores pre-computed call sites for each method/constructor, extracted during `def-index` build by walking AST `invocation_expression` and `member_access_expression` nodes. Callee lookups (direction "down") need no runtime file I/O.

The multi-index design supports compound queries: "find all public async methods in classes that implement `IQueryHandler` and have `[ServiceProvider]` attribute" resolves through set intersection of index lookups.

### 4. Code stats (complexity metrics)

Each method, constructor, or function gets complexity metrics computed during AST parsing via `walk_code_stats()` in `tree_sitter_utils.rs`. Metrics are stored in `DefinitionIndex.code_stats` keyed by def_idx.

```rust
pub struct CodeStats {
    pub cyclomatic_complexity: u16,  // linearly independent paths (base=1)
    pub cognitive_complexity: u16,   // SonarSource cognitive complexity (penalizes nesting)
    pub max_nesting_depth: u8,       // deepest control flow nesting
    pub param_count: u8,             // parameters in signature
    pub return_count: u8,            // return + throw statements
    pub call_count: u16,             // method/function calls (fan-out)
    pub lambda_count: u8,            // lambda/arrow function expressions
}
```

**Language-agnostic walker.** `CodeStatsConfig` declares which AST node names correspond to branching, case, return, etc. for each language. Currently configured for C#, TypeScript/TSX, and Rust.

**Query API** (via `xray_definitions`):

- `sortBy`: sort results by any metric, descending (e.g., `sortBy='cognitiveComplexity'` for worst methods first).
- `minComplexity`, `minCognitive`, `minNesting`, `minParams`, `minReturns`, `minCalls`: filter thresholds, combined with AND.
- `includeCodeStats`: include metrics in the response (auto-enabled by `sortBy` or any `min*`).

### 5. Trigram index (substring search)

The trigram index supports fast substring matching inside indexed tokens. It solves the compound-identifier problem: when the tokenizer produces a single token like `databaseconnectionfactory`, a search for `DatabaseConnection` would fail with exact token lookup. The trigram index makes it work in ~0.07ms.

#### Data structure

```rust
pub struct TrigramIndex {
    /// All unique tokens from the inverted index, sorted alphabetically.
    pub tokens: Vec<String>,
    /// Trigram → sorted vec of token indices (into `tokens` vec).
    pub trigram_map: HashMap<String, Vec<u32>>,
    pub delta: TrigramDelta, // in memory only
}
```

The `TrigramIndex` is a field of `ContentIndex`, not an `Option`. It is always built:

```rust
pub struct ContentIndex {
    // ... existing fields ...
    pub trigram: TrigramIndex,        // always populated
    pub trigram_dirty: bool,          // true until a matching rebuild commits
}
```

#### How it works

A **trigram** is a 3-character sliding window over a string:

```
Token:    "httpclient"
Trigrams: "htt", "ttp", "tpc", "pcl", "cli", "lie", "ien", "ent"
```

The trigram index maps each trigram to all tokens containing it:

```
"htt" → [httpclient, httphandler, httpcontext, ...]
"cli" → [httpclient, clickhandler, clientbase, ...]
```

**Searching for substring** `"httpcli"`:

1. Generate query trigrams: `"htt"`, `"ttp"`, `"tpc"`, `"pcl"`, `"cli"`.
2. Intersect posting lists (sorted merge). Only tokens in ALL lists survive.
3. Verify candidates with `token.contains("httpcli")`. This filters trigram false positives.
4. Look up verified tokens in the main inverted index to get file postings + TF-IDF scoring.

#### Index build

The trigram index is built automatically at the end of `build_content_index()` in [`index.rs`](../src/index.rs):

```mermaid
graph LR
    A[Inverted Index Keys] -->|collect + sort| B[tokens Vec]
    B -->|sliding windows of 3| C[trigram_map]
    C -->|sort + dedup token-idx lists| D[TrigramIndex]
```

The `dedup` step removes **duplicate token indices that come from sliding-window overlap inside a single token**. Token `"abcabc"` produces trigram `"abc"` twice through the sliding window, so its token-index would be pushed into the `"abc"` posting list twice without dedup. This is not dedup of underlying file-level work. Each surviving token-index still resolves to its full posting list of `(file_id, lines)` entries downstream. The benefit is a smaller, sorted posting list that supports cheap intersection during query.

Build time is ~200ms for 754K tokens. Negligible next to the main index build (~7–16s).

#### Memory overhead

| Component               | Size       |
| ----------------------- | ---------- |
| `tokens: Vec<String>`   | ~11 MB     |
| `trigram_map` values     | ~40 MB     |
| `trigram_map` keys       | ~0.1 MB    |
| HashMap overhead         | ~5 MB      |
| **Total trigram index**  | **~56 MB** |

That's ~23% overhead on top of the 242 MB content index.

#### Watcher integration (incremental updates and background rebuild)

Watcher batches, startup reconciliation, periodic rescans and `xray_edit` check
only touched keys after all removals and insertions under the content write lock.
Moving a token or changing its occurrence count leaves a ready index ready.
The sorted base keeps stable IDs. Queries skip removed IDs and check additions
before scoring, even when a query trigram is missing from the base.

More than 1,024 accumulated additions and removals or more than 64 KiB of added
text triggers a full rebuild. An inconsistent or already dirty index also uses
the rebuild path. These updates share one pending
request: run 1 s after the later of the last content update and the latest
matching filesystem notification, or 30 s from the first pending update,
whichever comes first. This bounds scheduling delay, not build time. `xray_info` reports
`lastBuildTrigger: "watcher"` after a successful watcher rebuild.

Startup, maintenance and wide queries use one single-flight gate. A builder
copies token keys and a process-local generation under a read lock, builds
without the lock and swaps under a write lock only if the dirty generation still
matches. Checkpoints taken before publication stay dirty. An overlapping update
queues one follow-up rather than extending the current gate hold. Full builds
still temporarily retain both old and new data; discarded attempts cost CPU too.

A wide search can beat the timer or wait for one attempt. If the acquired search
snapshot is dirty, substring search uses current tokens and lineRegex scans
files without a trigram prefilter.

This keeps the watcher fast (no O(n) index shifting) and keeps reader latency bounded even when a rebuild is in flight.

### 6. Git history cache

Background-built compact in-memory cache for sub-millisecond git history queries. Replaces 2–6 sec CLI calls with HashMap lookups when the cache is ready.

```
Arc<RwLock<Option<GitHistoryCache>>>
├── None → cache not ready, fallback to CLI (git log)
└── Some(cache) → sub-millisecond queries
```

**Key properties:**

- **Background build:** spawned on server startup in a separate thread (same pattern as the content and definition index). Does not block the event loop.
- **Build-then-swap:** the new cache is built in a separate allocation (~59 sec for 50K commits), then swapped in under a write lock in microseconds (pointer swap).
- **CLI fallback:** while the cache is building, all git history queries transparently fall back to CLI `git log` commands (Phase 1 behavior, zero regression).
- **Disk persistence:** saved to a `.git-history` file (bincode + LZ4, same format as `.word-search` and `.code-structure`). ~100 ms load on subsequent starts vs ~59 sec rebuild.
- **HEAD validation:** on startup, the loader checks if cached HEAD matches current HEAD. If HEAD changed (fast-forward) → rebuild. Force push or rebase → rebuild. Repo re-cloned → rebuild.
- **Compact representation:** ~7.6 MB RAM for 50K commits × 65K files.
  - `CommitMeta`: 40 bytes per commit (`[u8;20]` hash, `i64` timestamp, `u16` author index, `u32` subject offset/length).
  - Author pool: deduplicated `(name, email)` pairs.
  - Subject pool: concatenated commit subjects.
  - `file_commits: HashMap<String, Vec<u32>>`: normalized file path → commit IDs.

**Query API:**

| Method | Input | Output | Time |
|---|---|---|---|
| `query_file_history()` | file path, date range, maxResults | Vec of commits | <1 ms |
| `query_authors()` | file/dir path, date range | Vec of authors with commit counts | <1 ms |
| `query_activity()` | dir prefix, date range | Vec of changed files with commits | 1–3 ms |

**What uses the cache:**

| Tool | Cache | CLI fallback | Notes |
|---|---|---|---|
| `xray_git_history` | ✅ | git log -- file | Cache response includes `"(from cache)"` hint |
| `xray_git_authors` | ✅ | git log -- file | Aggregation by author |
| `xray_git_activity` | ✅ | git log --name-only | Path prefix matching |
| `xray_git_diff` | ❌ Always CLI | git diff | Diff data too large to cache |
| `xray_git_blame` | ❌ Always CLI | git blame | Blame data not cached |
| `xray_branch_status` | ❌ Always CLI | git status / rev-list | Branch metadata, not file-specific |

**Module:** [`src/git/cache.rs`](../src/git/cache.rs). Self-contained, zero imports from `index.rs`, `definitions/`, or `mcp/`. Depends only on `std`, `serde`, `bincode`, `lz4_flex`.

### 7. MCP server

JSON-RPC 2.0 event loop over stdio. For AI agent integration (VS Code Copilot, Roo, Claude).

```mermaid
sequenceDiagram
    participant Agent as AI Agent
    participant Server as MCP Server
    participant Index as In-Memory Index
    participant Watcher as File Watcher
    participant FS as Filesystem

    Agent->>Server: initialize
    Server->>Agent: capabilities + tools
    Agent->>Server: tools/list
    Server->>Agent: 15 tool definitions

    Agent->>Server: tools/call xray_grep
    Server->>Index: HashMap lookup + TF-IDF (~0.6ms measured)
    Index->>Server: Postings + TF-IDF scores
    Server->>Agent: JSON results

    FS->>Watcher: file changed event
    Watcher->>Index: incremental update (~5ms from logs)
```

**MCP Tools (15 total):**

| # | Tool | Index/Source | Purpose |
|---|------|-------------|---------|
| 1 | `xray_grep` | ContentIndex | Full-text relevance search with TF-IDF, exact-token file-stem signal, substring, phrase, regex |
| 2 | `xray_fast` | FileIndex | Pre-built file name search (~35ms) |
| 3 | `xray_definitions` | DefinitionIndex | Structural code search (classes, methods, etc.) |
| 4 | `xray_callers` | DefinitionIndex + ContentIndex | Call tree analysis (up/down), DI-aware |
| 5 | `xray_edit` | Filesystem | Best-effort multi-file edits (line-range or text-match), auto-creates files |
| 6 | `xray_info` | All | Index status, sizes, age |
| 7 | `xray_help` | — | Best practices guide for LLM agents |
| 8 | `xray_reindex` | ContentIndex | Force rebuild content index |
| 9 | `xray_reindex_definitions` | DefinitionIndex | Force rebuild definition index |
| 10 | `xray_git_history` | GitHistoryCache / CLI | Commit history for a file |
| 11 | `xray_git_diff` | CLI only | Commit history with full diff/patch |
| 12 | `xray_git_authors` | GitHistoryCache / CLI | Top contributors for file/directory |
| 13 | `xray_git_activity` | GitHistoryCache / CLI | All changed files in a date range |
| 14 | `xray_git_blame` | CLI only | Per-line author/date/commit |
| 15 | `xray_branch_status` | CLI only | Current branch, ahead/behind, dirty files, fetch age |

**Design decisions:**

- **Stdio transport:** no HTTP overhead, direct pipe from the VS Code process manager.
- **Async startup:** the event loop starts immediately with empty indexes. Pre-built indexes load synchronously from disk (< 3s); otherwise they build in background threads. `AtomicBool` flags (`content_ready`, `def_ready`) gate the search tools, which return "index is building" until ready. `initialize`, `tools/list`, `xray_help`, and `xray_info` work right away.
- **Single-threaded event loop:** JSON-RPC is sequential. Index reads use `RwLock` for watcher concurrency.
- **Indexes held in `Arc<RwLock<T>>`:** watcher thread writes, server thread reads. Background build thread writes once at completion.
- **All logging to stderr:** stdout is exclusively for JSON-RPC protocol messages.
- **Response size truncation:** all tool responses are capped at **~16KB (~4K tokens)** so they don't fill LLM context windows. Progressive truncation: cap line arrays → remove lineContent → cap matchedTokens → remove lines → reduce file count. Truncation metadata (`responseTruncated`, `truncationReason`, `hint`) is injected into the summary so the LLM knows to narrow its query.

### 8. File watcher

OS-level filesystem notifications (via the `notify` crate / `ReadDirectoryChangesW` on Windows) with debounced batch processing, backed by a periodic rescan fail-safe.

```mermaid
stateDiagram-v2
    [*] --> Watching
    Watching --> Collecting: file event
    Collecting --> Collecting: more events (within debounce window)
    Collecting --> Processing: debounce timeout
    Processing --> IncrementalUpdate: changes ≤ threshold
    Processing --> FullReindex: changes > threshold
    IncrementalUpdate --> Watching
    FullReindex --> Watching
```

**Periodic rescan fail-safe.** A separate background thread (`start_periodic_rescan`) ticks every `--rescan-interval-sec` (default 5 min, min 10 s) and walks the workspace to detect drift between disk state and the in-memory `ContentIndex` / `FileIndex`. Drift triggers reconciliation through the same code paths as the live event loop. This bounds worst-case index staleness when the OS drops events under load, for example `git checkout && git pull` overflowing the `ReadDirectoryChangesW` buffer. Counters are surfaced in `xray_info["watcher"]["periodicRescanDriftEvents"]`. See [`docs/concurrency.md`](concurrency.md#periodic-rescan-fail-safe-for-missed-events) for the full design.

**Incremental update path** (per file, ~50–100ms):

1. Read file content from disk.
2. Remove old postings from the inverted index (brute-force scan of all tokens for the file_id — no forward index needed, saves ~1.5 GB RAM).
3. Re-tokenize the file.
4. Add new tokens to the inverted index.
5. If the definition index is loaded: re-parse with tree-sitter, update definition entries.

**Full reindex path** (triggered by a large batch of changes):

- Full rebuild of the content index from scratch.
- Triggered by git checkout, branch switch, large merges.

## Data flow

### Index build pipeline

```mermaid
graph LR
    A[Directory] -->|parallel walk| B[File Paths]
    B -->|filter by extension| C[Matching Files]
    C -->|read content| D[File Contents]
    D -->|tokenize| E[Token Streams]
    E -->|build inverted index| F[ContentIndex]
    F -->|bincode serialize| G[.word-search file]

    C -->|tree-sitter parse| H[AST Trees]
    H -->|extract definitions| I[DefinitionEntries]
    H -->|walk_code_stats| J2[CodeStats]
    I -->|build multi-index| J[DefinitionIndex]
    J2 -->|attach to index| J
    J -->|bincode serialize| K[.code-structure file]
```

### Query pipeline

```mermaid
graph LR
    A[Search Terms] -->|split + lowercase| B[Tokens]
    B -->|HashMap lookup| C[Postings per token]
    C -->|merge by mode| D[File candidates]
    D -->|relevance score| E[Ranked results]
    E -->|apply filters| F[Filtered results]
    F -->|optional: read lines| G[Results with context]
```

**Token relevance scoring:**

```
score(term, file) = (TF(term, file) + file_stem_bonus) × IDF(term)

TF              = occurrences_in_file / total_tokens_in_file
IDF             = ln(total_files / files_containing_term)
file_stem_bonus = 0.02 when a single exact-token query matches the normalized file stem; otherwise 0
```

File-stem normalization case-folds identifiers and removes separators, so `OrderProcessor` matches `order_processor.rs`. The bonus is disabled for substring, phrase, regex, line-regex, and multi-term searches. Multi-term scores are the sum of ordinary TF-IDF contributions across matching terms.

### Relevance ranking

Results from `xray_definitions`, `xray_fast`, and `xray_grep` (phrase mode) are sorted by relevance using a multi-key tiered sort. Exact matches come first, then prefix matches, then substring/contains matches. This matters because AI agents rely on the first 5–10 results.

#### Algorithm: `best_match_tier()`

Shared function in `utils.rs` that classifies a name against search terms (case-insensitive):

| Tier | Match Type | Example (query: `UserService`) |
|------|-----------|-------------------------------|
| 0    | **Exact:** name equals a search term | `UserService` |
| 1    | **Prefix:** name starts with a search term | `UserServiceFactory`, `UserServiceHelper` |
| 2    | **Contains:** name contains a search term | `IUserService`, `BaseUserService` |

For comma-separated multi-term queries, the **best** (lowest) tier across all terms is used.

#### Sort keys by tool

**`xray_definitions`** (when `name` filter is active, non-regex):

```
1. Match tier:   exact(0) > prefix(1) > contains(2)
2. Kind:         class/interface/enum/struct/record(0) > method/property/field(1)
3. Name length:  shorter > longer
4. Alphabetical: deterministic tiebreaker
```

**`xray_fast`** (file name search):

```
1. Match tier:   exact(0) > prefix(1) > contains(2)  — by filename stem (no extension)
2. Stem length:  shorter > longer
3. Full path:    alphabetical tiebreaker
```

**`xray_grep` phrase mode:** sorted by occurrence count (descending).

**Not ranked by symbol-name tiers:** `xray_grep` token/substring mode uses content relevance scoring; regex mode in `xray_definitions` has no "exact match" semantics.

#### Design decisions

- **No numeric score in JSON.** LLM agents use result **order**, not absolute score values. No `relevanceScore` field is emitted.
- **Kind is a tiebreaker, not a primary key.** A method `GetUser` (exact, tier 0) always outranks a class `GetUserService` (prefix, tier 1). Kind only matters within the same tier.
- **Case-insensitive comparison.** `best_match_tier()` lowercases both the name and terms internally, so ranking works regardless of input casing.

Design rationale lives inline in `src/mcp/handlers/utils.rs::best_match_tier` doc-comments and the surrounding ranking helpers.

### Call tree pipeline (xray_callers)

**Direction "up" (find callers):**
```mermaid
graph TB
    A[Method Name] -->|grep index lookup| B[Files containing token]
    B -->|for each file/line| C[Definition index lookup]
    C -->|find_containing_method| D[Which method contains this call site?]
    D -->|recurse| A
    D -->|collect| E[Hierarchical call tree]
```

**Direction "down" (find callees):**
```mermaid
graph TB
    A[Method Name] -->|definition index| B[Find method definition]
    B -->|method_calls lookup| C[Pre-computed CallSites]
    C -->|resolve_call_site| D[Match to method definitions]
    D -->|recurse| A
    D -->|collect| E[Hierarchical callee tree]
```

Direction "up" combines the content index (where does this token appear?) with the definition index (which method spans this line range?). Supports `class` for disambiguation and `resolveInterfaces` for DI-aware tracing. When a `class` filter is specified, file candidates are pre-computed via exact token lookup plus **trigram substring matching** (`collect_substring_file_ids`) to handle field naming patterns like `m_orderProcessor` and `_userService`, where the class name appears as a substring of a larger token.

Direction "down" uses the pre-computed call graph. Zero runtime file I/O. Call sites are extracted during `def-index` build with field type resolution (DI constructor parameter types → field types → receiver types).

TypeScript bare calls are resolved against lexical module/function/block/catch scopes. Local and same-file callable bindings carry exact file/line identities, including synthetic local functions whose parent remains the owning class for `this`/DI receiver resolution and direction-up attribution. Parameters, reassigned/non-callable locals, imports pending module resolution, and unknown globals produce typed unresolved reasons in `resultStatus` and never fall back to repository-wide name matching. Definition index format v10 stores this lexical and Angular component metadata, so older indexes are rebuilt.

Synthetic TypeScript callable definitions are part of the public definition index rather than a hidden side table. Nested and module-private entries use `DefinitionKind::Function` plus the `local` modifier; exported callable variables and class arrow properties retain `Variable`/`Field` plus a `callable` modifier. All retain AST-derived signatures, making the same identity available to `xray_definitions` and both call-graph directions. Upward exact root election considers exported or class-owned TypeScript roots only, is disabled when an in-scope non-TypeScript callable shares the name, and reports `ambiguous_typescript_root` for multiple candidates. `ambiguityPolicy="legacy"` bypasses TypeScript root election and traverses the historical name-based fan-out in single and batch UP/DOWN paths, with partial/unsafe result status. Private-name upward queries aggregate parser-resolved same-file edges without electing a global root; downward queries elect one private root or report ambiguity when several match.

Root election is shared by single/batch and upward/downward traversal. An elected definition id also owns `rootMethod`; ambiguous or private-aggregation queries omit `rootMethod` instead of attaching an arbitrary same-named body. Ambient globals remain typed `unknown_global`, so their presence intentionally makes downward semantic completeness partial.

**Advanced features:**

- **`includeBody`:** returns the source code of each method in the call tree inline, plus a `rootMethod` object with the searched method's own body. Removes the need for separate `xray_definitions` calls.
- **`includeDocComments`:** expands body upward to include doc-comments (`///` in C#/Rust, `/** */` JSDoc in TypeScript). Implies `includeBody=true`.
- **`impactAnalysis`:** when `direction='up'`, identifies test methods in the caller chain. Test methods (detected via `[Test]` / `[Fact]` / `[Theory]` / `[TestMethod]` / `#[test]` attributes, or `*.spec.ts` / `*.test.ts` file patterns) are marked `isTest=true` and collected in a `testsCovering` array with full file path, depth, and call chain. Recursion stops at test methods.

#### Caller tree verification

`xray_callers` builds call trees by tracing method invocations through AST-parsed call-site data. Key design points:

- **Call-site verification is mandatory.** Methods without parsed call-site data are filtered out (no false-positive fallback).
- **Expression body properties supported.** C# expression body properties (`public string Name => _service.GetName();`) have their call sites extracted and verified.
- **Lambda / arrow function calls captured.** Call sites inside lambdas (C#) and arrow functions (TypeScript) in argument lists are recursively parsed.
- **Pre-filter uses class name and method name only.** Base types and interfaces are not expanded during the pre-filter phase. Inheritance verification happens during call-site validation via receiver type matching.
- **`direction=down` cross-class scoping.** When building callee trees, unqualified calls without a receiver type resolve only to methods in the caller's own class. This prevents cross-class pollution at depth ≥ 2.
- **Generic arity mismatch filter.** `new Foo<T>()` call sites skip non-generic classes with the same name. `new List<CatalogEntry>()` won't resolve to a non-generic `List` class.
- **Built-in type blocklist.** 60+ built-in receiver types (Promise, Array, Map, String, Object, etc.) are excluded from `direction=down` resolution. This prevents false positives like `Promise.resolve()` matching `Deferred.resolve()`.
- **Fuzzy DI interface matching.** Finds callers through non-standard interface naming conventions (e.g., `IDataModelService` → `DataModelWebService`) using suffix-tolerant matching against the `base_type_index`.
- **Type inference for local variables.** Cast expressions (`(Type)expr`), `as` expressions (`expr as Type`), method return types (`var x = GetStream()`), `await` / `Task<T>` unwrap (`var x = await GetStreamAsync()`), pattern matching (`if (obj is Type name)`, `case Type name:`), and extension method detection. Cross-class method return types are NOT resolved (only same-class methods).
- **Local variable limitation.** Calls through local variables (e.g., `var x = service.GetFoo(); x.Bar()`) may go undetected when the return type cannot be inferred. DI-injected fields, C# and TypeScript typed parameters (including null/optional chaining), `this` / `base` calls, direct receivers, and ternary/nullish-coalescing receivers whose branches resolve to the same type are fully supported.

For the full canonical matrix of which DI patterns and which .NET DI containers are resolved automatically (and which aren't), see [DI Support](di-support.md).

#### Angular template metadata

Angular `@Component` class definitions produce structured AST records during TypeScript parsing:

- **Metadata source:** exact `selector`, `templateUrl`, and `template` object properties are read from the decorator AST. Static single/double-quoted strings and no-substitution template literals are accepted; dynamic metadata is retained as an explicit state rather than guessed.
- **Template parity:** static inline and in-workspace external templates pass through the same active-context tokenizer and produce the same lexicographically ordered `template_children` graph.
- **Persisted indexes:** `angular_components` is the source of truth. `selector_index`, normalized `template_owners`, `template_children`, and reverse `template_parents` are derived during full build, updated atomically during incremental reconciliation, and remapped during compaction.
- **Atomic lifecycle:** every definition-indexed source and each owned external HTML template is a fingerprinted definition input. Parsing, template reads, and tokenization occur outside the write lock; a prepared delta is validated once more, retried once on a raced snapshot, then applied under one lock and one `definition_generation` bump. Transient input failures retain the previous graph and requeue the affected paths; stable, unrelated paths from the same batch can still apply. A runtime pending registry forces retries independently of mtime while allowing the global watermark to advance; the third failed batch tombstones the stale path and leaves a runtime quarantine marker so periodic scans stop retrying it until a new filesystem/edit event reactivates the path; restart also clears the runtime-only marker. HTML dependencies participate even when `html` is absent from `--ext`; unrelated HTML remains outside the definition index and does not enter the definition write phase.

- **`xray_definitions` fields:** static selectors retain `selector`; all component records add `selectorState` and optional `selectorStateReason`, plus `templateSource`, `templateState`, optional `templatePath`, optional `templateStateReason`, and the backward-compatible `templateChildren`.
- **Component tree navigation via `xray_callers`:** for single-method queries, `direction='down'` accepts a component class or selector and shows child selectors; `direction='up'` accepts a selector or component class and uses `template_parents` without scanning every component. `productionOnly`, `excludeDir`, `excludeFile`, and `ext` filter roots and recursive nodes before ambiguity, totals, and pagination. Multiple in-scope class or downward-selector roots return `ambiguous_template_root`; `query.templateRootInterpretation` reports whether class or selector precedence was used. Explicit `ambiguityPolicy='legacy'` preserves root fan-out and sets `summary.legacyAmbiguousRootFanOut=true`. Dynamic or missing selector/template states, unavailable external templates, and unresolved child selectors make `resultStatus` partial and non-exhaustive.

  `summary.templateResolutionReasons` / `resultStatus.reasons` use: `ambiguous_template_root`, `template_root_out_of_scope`, `ambiguous_template_selector`, `unresolved_template_selector`, `stale_template_selector_index`, `stale_template_definition`, `dynamic_template_index_blind_spot`, `component_record_unavailable`, `dynamic_component_selector`, `missing_component_selector`, `dynamic_template`, `missing_template`, and `unavailable_external_template`.

#### Angular route, bootstrap and host roots

TypeScript sources persist typed `angular_roots` facts in their module facts: route `component` / `loadComponent` entries inside typed `Routes` / `Route[]` declarations, `provideRouter`, and `RouterModule.forRoot` / `forChild`, plus `bootstrapApplication` and `@NgModule` `bootstrap`. Each fact records its evidence kind, source line and a local, imported, lazy (`import('./x').then(m => m.X)`) or dynamic target. HTML pages (`html` / `htm`) persist the first custom-element start tag per selector as host facts when `--ext` selects them together with `ts` or `tsx`; serve, no-argument definition reindex and the watcher use one extension list for this (`definition_index_extensions`). Host pages count as definition input files but contain no definitions.

These facts are the only persisted state. `ImportGraph` derives `angular_roots_by_target`, `angular_root_gaps` and `hosts_by_selector` for the current `definition_generation`, resolving targets with the same module resolver and class-only export matching as TypeScript calls, so watcher, `xray_edit`, reindex and cold builds agree. Upward `xray_callers` adds them after template parents as nodes with `nodeKind` (`angular_route_root`, `angular_bootstrap_root`, `angular_host_element`), `evidenceKind`, `source { path, line }` and `target { modulePath, class }`; `template_parents` is unchanged. Hosts in component-owned templates stay template parents. Scope filters apply to fact sources before ambiguity. Dynamic and unresolved targets add `angular_dynamic_route_component`, `angular_route_component_unresolved`, `angular_dynamic_bootstrap_component` or `angular_bootstrap_component_unresolved`; a route's last `component`, `loadComponent` or `children` binding and an `@NgModule`'s last `bootstrap` binding become dynamic when a later object spread or a computed key, method or accessor name that is not a known string may replace them, and a route or `@NgModule` with such an override but no explicit component or `bootstrap` records a dynamic root. Host elements of a selector shared by several in-scope components add `angular_host_selector_ambiguous` instead of guessing a host owner, and a selector query matching several such components with roots adds `angular_selector_component_ambiguous`. Indexed host markup over the scanner size limit is persisted as `ModuleInput::HostUnavailable` and adds `angular_host_markup_unavailable` when its page is unowned and in scope. Untyped or spread route arrays, complex selectors and namespace-member components are not modeled. Without indexed host markup, `summary.angularHostMarkupIndexed=false` reports that pages were not scanned without making the result partial.
- **HTML content search:** add `html` to `--ext` / `ext` for `xray_grep` to search external template content.

**Limitations.** Only active-context custom tags with hyphens are indexed; comments, declarations, CDATA, quoted attributes, and `script`/`style` raw text are skipped, and `ng-*` tags are excluded. Templates larger than the shared 4 MiB parser limit are skipped.

## Indexing triggers — when does indexing happen?

A single consolidated reference for all indexing scenarios. For detailed internals, see [Storage Model](storage.md), [Concurrency](concurrency.md), and [CLI Reference](cli-reference.md).

### Full index build

| Trigger | What Happens | Indexes Affected | Time |
|---------|-------------|-----------------|------|
| `xray content-index -d DIR -e EXT` | Full parallel walk + tokenization | ContentIndex (`.word-search`) | ~7–16s |
| `xray def-index -d DIR -e EXT` | Full parallel walk + tree-sitter parse | DefinitionIndex (`.code-structure`) | ~16–32s |
| `xray index -d DIR` | Full parallel walk | FileIndex (`.file-list`) | ~2–4s |
| MCP server first start (no index on disk) | Background thread builds indexes; tools return "index is building" until ready | ContentIndex + DefinitionIndex (if `--definitions`) | Same as above |
| `xray_reindex` (MCP tool) | Full rebuild + reload in-memory | ContentIndex | ~7–16s |
| `xray_reindex_definitions` (MCP tool) | Full rebuild + reload in-memory | DefinitionIndex | ~16–32s |

### Incremental update (watcher)

| Trigger | What Happens | Indexes Affected | Time |
|---------|-------------|-----------------|------|
| File saved in IDE | Watcher detects change after debounce window (`--debounce-ms`, default 500ms), updates inverted index + re-parses AST | ContentIndex + DefinitionIndex | ~50–100ms per file |
| File created | Same as file save; added to both indexes | ContentIndex + DefinitionIndex | ~50–100ms |
| File deleted | Postings purged from inverted index (brute-force scan); definitions removed from def index | ContentIndex + DefinitionIndex | ~50–100ms |

### Lazy / on-demand rebuild

| Trigger | What Happens | Indexes Affected | Time |
|---------|-------------|-----------------|------|
| Substring search after file watcher update | Apply small deltas immediately; coalesce larger rebuilds with on-demand fallback. | TrigramIndex (part of ContentIndex) | No rebuild in a query after successful publication. |
| `xray fast` with stale FileIndex | Auto-rebuild if `--auto-reindex true` (default) | FileIndex | ~2–4s |
| `xray grep` with stale ContentIndex | Auto-rebuild if `--auto-reindex true` (default) | ContentIndex | ~7–16s |

### Load from disk (no rebuild)

| Trigger | What Happens | Time |
|---------|-------------|------|
| MCP server start (index exists on disk) | Synchronous load of LZ4-compressed bincode files | < 3s |
| `xray grep` / `xray fast` (index exists, not stale) | Load from disk | < 3s |

### What does NOT trigger re-indexing

| Scenario | Why |
|----------|-----|
| Upgrading `xray.exe` binary (runtime logic changes only) | Index format unchanged → existing `.word-search` / `.code-structure` files are fully compatible |
| Upgrading `xray.exe` binary (parser changes — new definition types, new call site patterns) | Old index loads fine but may have stale or incomplete data → **manual `xray_reindex_definitions`** recommended |
| Upgrading `xray.exe` binary (index format changes — e.g., new field added to struct) | Bincode deserialization fails → index is rebuilt automatically on next server start |
| Restarting VS Code / MCP server | Index loads from disk (if saved); no rebuild |
| Opening a different VS Code workspace | Each workspace has its own MCP server instance with its own index |

### Graceful shutdown — saving incremental changes

When the MCP server shuts down (stdin closes), it saves both in-memory indexes to disk. This preserves all incremental watcher updates that were only held in memory. On the next startup, the saved indexes load directly. No rebuild is needed for changes made during the previous session.

## Module structure

```
src/
├── lib.rs                    # Public types: FileEntry, FileIndex, ContentIndex, Posting
│                               tokenize(), clean_path() — shared by binary and benchmarks
├── lib_tests.rs              # Unit tests for tokenizer, clean_path, indexing
├── lib_property_tests.rs     # Property-based tests (proptest)
├── main.rs                   # Entry point (~45 lines): mod declarations, re-exports, fn main()
├── main_tests.rs             # Integration tests for CLI commands
├── index.rs                  # Index storage: save/load/build for FileIndex and ContentIndex
│                               index_dir(), *_path_for(), build_index(), build_content_index()
├── index_tests.rs            # Unit tests for index build/load/save
├── error.rs                  # SearchError enum (thiserror) — unified error type
├── error_tests.rs            # Error handling tests
├── tips.rs                   # Best-practices guide text for xray_help / CLI tips
├── tips_tests.rs             # Tests for tips content and tool definition token budget
│
├── git/                      # Git history: CLI tools + in-memory cache
│   ├── mod.rs                # Phase 1 CLI functions (file_history, top_authors, repo_activity)
│   ├── cache.rs              # GitHistoryCache: compact struct, streaming parser, query API,
│   │                           disk persistence (save_to_disk/load_from_disk), HEAD validation
│   ├── cache_tests.rs        # Unit tests (parser, queries, normalization, serialization)
│   └── git_tests.rs          # Git CLI integration tests
│
├── cli/                      # CLI layer: argument parsing + command implementations
│   ├── mod.rs                # Cli struct, Commands enum, cmd_fast/cmd_grep/cmd_index dispatch
│   ├── args.rs               # All Args structs (FastArgs, IndexArgs, ContentIndexArgs, etc.)
│   ├── info.rs               # cmd_info, cmd_info_json, cmd_cleanup, cmd_def_audit
│   ├── serve.rs              # cmd_serve — MCP server setup and launch
│   ├── cli_tests.rs          # CLI command tests
│   └── info_tests.rs         # Info/cleanup command tests
│
├── definitions/              # AST-based code definition index (tree-sitter + regex)
│   ├── mod.rs                # build_definition_index() + re-exports
│   ├── types.rs              # DefinitionKind, DefinitionEntry, DefinitionIndex, CallSite, CodeStats
│   ├── tree_sitter_utils.rs  # Shared tree-sitter helpers: node_text, find_child_by_kind,
│   │                           walk_code_stats (complexity metrics), CodeStatsConfig
│   ├── parser_csharp.rs      # C# AST parsing: walk/extract functions (~30 helpers)
│   ├── parser_typescript.rs  # TypeScript/TSX AST parsing (classes, functions, interfaces, etc.)
│   ├── parser_rust.rs        # Rust AST parsing (structs, enums, traits, impl blocks, functions)
│   ├── parser_sql.rs         # SQL DDL parsing (regex-based: stored procs, tables, views, etc.)
│   ├── parser_xml.rs         # XML AST parsing behind the MCP on-demand path
│   ├── csharp_semantics.rs   # C# symbol identity, overload and ambiguity resolution
│   ├── storage.rs            # save/load/find definition index + def_index_path_for()
│   ├── incremental.rs        # update_file_definitions, remove_file_definitions
│   ├── definitions_tests.rs  # General definition tests
│   ├── definitions_tests_csharp.rs     # C# parser tests
│   ├── definitions_tests_typescript.rs # TypeScript parser tests
│   ├── definitions_tests_rust.rs       # Rust parser tests
│   ├── definitions_tests_sql.rs        # SQL parser tests
│   ├── definitions_tests_xml.rs        # XML parser tests
│   ├── audit_tests.rs        # Definition index audit/coverage tests
│   ├── storage_tests.rs      # Storage serialization tests
│   └── tree_sitter_utils_tests.rs      # Tree-sitter utility + CodeStats tests
│
└── mcp/                      # MCP server layer
    ├── mod.rs                # Module exports
    ├── protocol.rs           # JSON-RPC 2.0 types (request, response, error)
    ├── protocol_tests.rs     # Protocol serialization tests
    ├── server.rs             # Stdio event loop, method dispatch, graceful shutdown
    ├── server_tests.rs       # Server lifecycle tests
    ├── watcher.rs            # File watcher, incremental index updates
    ├── watcher_tests.rs      # Watcher integration tests
    ├── lock_order.rs         # RAII guards that enforce the documented lock hierarchy
    └── handlers/             # Tool implementations (one file per tool group)
        ├── mod.rs            # tool_definitions() + dispatch_tool() + reindex handlers
        ├── grep.rs           # handle_xray_grep + phrase/substring helpers
        ├── fast.rs           # handle_xray_fast
        ├── definitions.rs    # handle_xray_definitions + body/doccomment injection + audit
        ├── callers.rs        # handle_xray_callers + caller/callee tree builders + impactAnalysis
        ├── csharp_receiver_types.rs # C# receiver types: extension method fit, inheritance
        ├── git.rs            # Git history MCP handlers (history/diff/authors/activity/blame/branch_status)
        ├── edit.rs           # handle_xray_edit — per-file replacement, dryRun preview, sync reindex
        ├── xml_on_demand.rs  # XML/.csproj/.config on-demand parser (no persisted index)
        ├── arg_validation.rs # Shared MCP-tool argument validation helpers
        ├── advisory_hints.rs # Hint generation for empty/ambiguous tool responses
        ├── grep_literal_extract.rs # Words that a regex requires, for the prefilter
        ├── token_regex.rs    # Token-regex expansion planner (global vs scoped strategy)
        ├── file_scope.rs     # Shared dir/file/ext scope resolution for grep and definitions
        ├── utils.rs          # validate_search_dir, sorted_intersect, metrics helpers,
        │                       response size truncation, body injection utilities
        ├── handlers_test_utils.rs    # Shared test infrastructure (mock contexts, helpers)
        ├── handlers_tests.rs         # General handler tests
        ├── handlers_tests_csharp.rs  # C# handler tests
        ├── handlers_tests_csharp_callers.rs # C# caller analysis tests
        ├── handlers_tests_typescript.rs     # TypeScript handler tests
        ├── handlers_tests_rust.rs    # Rust handler tests
        ├── handlers_tests_fast.rs    # File search handler tests
        ├── handlers_tests_grep.rs    # Grep handler tests
        ├── handlers_tests_git.rs     # Git handler tests
        ├── handlers_tests_line_regex.rs # lineRegex scan tests
        ├── handlers_tests_workspace.rs  # Workspace binding and roots tests
        ├── handlers_tests_misc.rs    # Miscellaneous handler tests
        ├── grep_tests.rs             # Grep-specific unit tests
        ├── grep_tests_additional.rs  # Additional grep tests
        ├── grep_literal_extract_tests.rs # Literal-extraction unit tests
        ├── callers_tests.rs          # Callers-specific unit tests
        ├── callers_tests_additional.rs # Additional callers tests
        ├── definitions_tests.rs      # Definitions handler unit tests
        ├── edit_tests.rs             # Edit handler unit tests
        ├── git_handler_tests.rs      # Git handler unit tests
        └── utils_tests.rs            # Utils/truncation unit tests
```

**Dependency direction.** `cli/*` → `index.rs` → `lib.rs` (types). `mcp/*` → `index.rs` + `definitions/*`. No circular dependencies. The MCP layer depends on core index types, but core has no knowledge of MCP. `main.rs` delegates to `cli::run()`.

## Language support

The engine has two layers with **different language coverage**:

| Layer | Tools | Language Support | How it works |
| ----- | ----- | ---------------- | ------------ |
| **Content search** | `xray grep`, `content-index`, `xray_grep` (MCP) | **Any text file**, language-agnostic | Splits text on non-alphanumeric boundaries, lowercases tokens, builds an inverted index. No language grammar needed. Works equally well with C#, Rust, Python, JS/TS, XML, JSON, Markdown, config files, and so on. |
| **AST / structural search (persisted index)** | `xray def-index`, `xray_definitions`, `xray_callers` (MCP) | **C#, TypeScript/TSX, Rust** (tree-sitter, optional features), **SQL** (regex, always-on) | Uses tree-sitter to parse source into an AST and extract classes, methods, interfaces, call sites. Tree-sitter parsers are optional via Cargo features (`lang-csharp`, `lang-typescript`, `lang-rust`). The SQL parser is regex-based and always compiled in (no feature flag). |
| **AST / structural search (on-demand, no persisted index)** | `xray_definitions` for `.xml` / `.csproj` / `.config` | **XML** (tree-sitter, optional `lang-xml` feature, on by default) | Parses XML on each request. No entries stored in the on-disk `.code-structure` index. Returns elements/attributes that match the requested name and supports `containsLine` to locate the element wrapping a given line. |

### AST parser status

| Language          | Parser                       | Definition Types                                                                                           | Status |
| ----------------- | ---------------------------- | ---------------------------------------------------------------------------------------------------------- | ------ |
| C# (.cs)          | tree-sitter-c-sharp          | class, interface, struct, enum, record, method, constructor, property, field, delegate, event, enum member | ✅ Active (default; optional: `--features lang-csharp`) |
| TypeScript (.ts)  | tree-sitter-typescript       | class, interface, enum, method, constructor, property, field, function, type alias, variable (exported), enum member | ✅ Active (default; optional: `--features lang-typescript`) |
| TSX (.tsx)         | tree-sitter-typescript (TSX) | *(same as TypeScript)*                                                                                     | ✅ Active (default; optional: `--features lang-typescript`) |
| SQL (.sql)        | regex-based (no tree-sitter) | stored procedure, table, view, function, user-defined type, column, index                                  | ✅ Active (always compiled in; no Cargo feature) |
| Rust (.rs)        | tree-sitter-rust             | struct, enum, trait (→Interface), method (impl block), constructor (new/default), function, field, enum variant, const/static (→Variable), type alias | ✅ Active (default; optional: `--features lang-rust`) |
| XML (.xml, .csproj, .config) | tree-sitter-xml | element, attribute (on-demand parse; not stored in `.code-structure`)                          | ✅ Active (default; optional: `--features lang-xml`) |

> **Key takeaway:** `content-index` / `xray_grep` work on **any** codebase regardless of language. Only `def-index` / `xray_definitions` / `xray_callers` need a supported parser (currently C#, TypeScript/TSX, Rust, XML via tree-sitter; SQL via regex). Tree-sitter parsers are optional Cargo features. Build with `--no-default-features --features lang-csharp` for C#-only, `--features lang-rust,lang-xml` for Rust + XML, and so on. SQL is always available (no feature flag).


## Shutdown semantics and Ctrl+C handling

The MCP server is a stdio-based daemon. It reads newline-framed JSON-RPC requests from `stdin` in a blocking `BufReader::read_line()` loop on the main thread. However the loop ends, the exit path is the same: `save_indexes_on_shutdown()` flushes both `ContentIndex` and `DefinitionIndex` to disk so incremental watcher updates survive the next launch.

The loop ends in one of three ways. Each is recorded as a `shutdown` protocol event with its reason:

| Reason | Trigger |
| --- | --- |
| `stdin` | EOF on stdin — the MCP client closed its write end of the pipe |
| `signal` | Ctrl+C / SIGINT / SIGTERM observed through the signal handler |
| `error` | Unrecoverable read error on stdin |

### Signal handling

`run_server_with_io` installs a `ctrlc::set_handler` callback at startup (skipped in tests via the `install_signal_handler` flag). The handler does not terminate the process. It sets an `AtomicBool`, prints `Received shutdown signal, saving indexes...` to stderr, and returns. The event loop checks that flag after every `read_line()` return and breaks with reason `signal`, which reaches the same save-and-exit path as EOF.

The handler is deliberately side-effect-free: saving indexes touches `RwLock`-protected state, which must not be entered from a signal context.

### Known limitation: the flag is only observed between reads

The main thread notices the flag when `read_line()` returns. If the process is parked inside a blocking read with no further client traffic, the signal is latched but the loop stays there until the next line or EOF arrives. In the supported deployment mode (MCP client → child process over pipes) the client closes the pipe on exit, so the loop exits right away. For a manually launched `xray serve` in an idle terminal, press Ctrl+C and then close stdin (`Ctrl+D` on Unix, `Ctrl+Z<Enter>` on Windows cmd) to unblock the read.

A fully preemptive shutdown would mean replacing the blocking read with `poll()` on Unix and `WaitForMultipleObjects` on Windows. That platform-specific complexity is not worth it for an operator-only edge case.

### Recommended operator workflow

- **From an MCP client:** closing the client (VS Code, Claude Desktop, etc.) closes the pipe automatically. No operator action needed.
- **Manual terminal session:** Ctrl+C, or close `stdin` directly (`Ctrl+D` on Unix, `Ctrl+Z<Enter>` on Windows cmd).
- **Inside a CI script:** close the child process's stdin pipe, or send `SIGTERM`. On Windows, `GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, 0)` is a last resort.
