# CLI Reference

Complete reference for all `xray` CLI commands.

## `xray index` — Build File Name Index

Pre-builds an index of all file paths for instant lookups.

```bash
# Index a directory
xray index -d C:\Projects

# Index with custom max age (hours)
xray index -d C:\ --max-age-hours 48

# Include hidden and gitignored files
xray index -d C:\Projects --hidden --no-ignore
```

**Options:**

| Flag                  | Description                                          |
| --------------------- | ---------------------------------------------------- |
| `-d, --dir <DIR>`     | Directory to index (default: `.`)                    |
| `--max-age-hours <N>` | Hours before index is considered stale (default: 24) |
| `--hidden`            | Include hidden files                                 |
| `--no-ignore`         | Include `.gitignore`d files                          |
| `--respect-git-exclude` | Respect `.git/info/exclude` (default: false; xray ignores it so locally-excluded files are still indexed) |
| `-t, --threads <N>`   | Thread count (0 = auto)                              |

---

## `xray fast` — Search File Name Index

Searches a pre-built file name index. Instant results. The pattern is a single substring, or a regex with `--regex`, matched against file names. The CLI does **not** split it on commas. Multi-pattern OR is available in the MCP `xray_fast` tool, which takes an array.

```bash
# Search by file name (substring match)
xray fast "notepad" -d C:\Windows

# With extension filter
xray fast "notepad" -d C:\Windows -e exe --files-only

# Regex search
xray fast "config\.\w+" -d C:\Projects --regex

# Find large files (> 100MB) — the pattern is required, so match everything with a regex
xray fast "." -d C:\ --regex --min-size 104857600

# Find directories only
xray fast "node_modules" -d C:\Projects --dirs-only

# Count only
xray fast ".dll" -d C:\Windows -c
```

If no index exists for the directory, it will be built automatically on first use. An empty pattern is rejected with an error.

**Options:**

| Flag                 | Description                                    |
| -------------------- | ---------------------------------------------- |
| `-d, --dir <DIR>`    | Directory whose index to search (default: `.`) |
| `-r, --regex`        | Treat pattern as regex                         |
| `-i, --ignore-case`  | Case-insensitive search                        |
| `-c, --count`        | Show match count only                          |
| `-e, --ext <EXT>`    | Filter by extension                            |
| `--auto-reindex`     | Rebuild a stale index with its persisted traversal settings. Off by default; without it, xray uses the stale index and prints a warning |
| `--dirs-only`        | Show only directories                          |
| `--files-only`       | Show only files                                |
| `--min-size <BYTES>` | Minimum file size filter                       |
| `--max-size <BYTES>` | Maximum file size filter                       |
| `--respect-git-exclude` | Respect `.git/info/exclude` during auto-rebuild (default: false) |

---

## `xray content-index` — Build Inverted Content Index

Reads file contents, tokenizes them, and builds an inverted index mapping tokens to file locations. **The tokenizer is language-agnostic** — it works with any text file (C#, Rust, Python, JavaScript, TypeScript, XML, JSON, Markdown, config files, etc.). Specify the extensions you want to index with `-e`.

```bash
# Index C# files
xray content-index -d C:\Projects -e cs

# Index multiple file types (any text files work)
xray content-index -d C:\Projects -e cs,rs,py,js,ts

# Custom token minimum length
xray content-index -d C:\Projects -e cs --min-token-len 3

# Include everything
xray content-index -d C:\Projects -e cs --hidden --no-ignore
```

**Tokenization rules:**

- Text is split on non-alphanumeric characters (except `_`)
- All tokens are lowercased
- Tokens shorter than `--min-token-len` (default: 2) are discarded
- Example: `private readonly HttpClient _client;` → `["private", "readonly", "httpclient", "_client"]`

**Options:**

| Flag                  | Description                                      |
| --------------------- | ------------------------------------------------ |
| `-d, --dir <DIR>`     | Directory to index (default: `.`)                |
| `-e, --ext <EXTS>`    | File extensions, comma-separated (default: `cs`) |
| `--max-age-hours <N>` | Hours before stale (default: 24)                 |
| `--hidden`            | Include hidden files                             |
| `--no-ignore`         | Include `.gitignore`d files                      |
| `--respect-git-exclude` | Respect `.git/info/exclude` (default: false; xray ignores it so locally-excluded files are still indexed) |
| `-t, --threads <N>`   | Thread count (0 = auto)                          |
| `--min-token-len <N>` | Minimum token length (default: 2)                |

---

## `xray grep` — Search Inverted Content Index

Searches the inverted index for tokens. Results use TF-IDF ranking; a single `--exact` term also receives a normalized file-stem signal when it matches the stem. Supports multi-term search (AND/OR) and regex pattern matching against indexed tokens.

Without `--ext`, grep reuses an existing content index for the directory and searches all its indexed extensions. If no usable index exists, it reports an error with an indexing command instead of building an empty index. With `--ext`, grep first tries the exact cache, then an existing index covering all requested extensions, before building one. A stale index is rebuilt with its original extensions, not just the query filter.

The grep query filter accepts comma-separated extensions, trims surrounding whitespace, and matches case-insensitively in exact, substring, regex, and phrase modes. For example, `-e " RS, cs "` includes both Rust and C# files; duplicate entries do not duplicate results or counts. Blank values and empty entries such as `rs,`, `,rs`, or `rs, ,cs` are rejected before loading or building an index. The query filter does not change the selected index's persisted extensions or traversal settings.

Content indexing requires non-empty extensions. Blank values and empty comma-separated entries such as `rs,,cs` are rejected. Old caches with empty extension configurations are ignored during index discovery; valid indexes with no matching files remain usable.

```bash
# Search for a single term (results ranked by relevance)
xray grep "HttpClient" -d C:\Projects

# Multi-term OR search (files containing ANY of the terms)
xray grep "HttpClient,ILogger,Task" -d C:\Projects -e cs

# Multi-term AND search (files containing ALL terms)
xray grep "HttpClient,ILogger" -d C:\Projects -e cs --all

# Regex: find all cache interfaces
xray grep "i.*cache" -d C:\Projects -e cs --regex

# Regex: find all factory classes
xray grep ".*factory" -d C:\Projects -e cs --regex --max-results 20

# Regex: find all async methods
xray grep ".*async" -d C:\Projects -e cs --regex -c

# Show actual matching lines from files
xray grep "HttpClient" -d C:\Projects --show-lines

# Top 10 results only
xray grep "HttpClient" -d C:\Projects --max-results 10

# Count matches
xray grep "HttpClient" -d C:\Projects -c

# Filter by extension
xray grep "HttpClient" -d C:\Projects -e cs
```

### Multi-term search

- Separate terms with commas: `"term1,term2,term3"`
- **OR mode** (default): file matches if it contains **any** of the terms
- **AND mode** (`--all`): each file must match every comma-separated term or regex pattern.
  For example, `xray grep "http,logger" --all` matches `HttpClient ILogger` but not
  `HttpClient HttpHandler`. One token can satisfy multiple conditions: `HttpClient`
  matches both patterns in `xray grep "http.*,.*client" --regex --all`.
- TF-IDF scores are summed across matching terms — files matching more terms rank higher
- `X/N terms` counts the original conditions with `--all` and expanded tokens in OR mode.

### Substring search (default in both CLI and MCP)

- **Default in both CLI and MCP** — compound C# identifiers like `IUserService`, `m_userService`, `UserServiceFactory` are automatically found when searching for `UserService`. Auto-disabled when `--regex`, `--phrase`, or `--exact` is used.
- Uses a trigram index for fast matching (~1ms) — much faster than regex scanning (~12–44ms)
- Solves the compound-identifier problem: searching `DatabaseConnection` finds the token `databaseconnectionfactory` even though it's stored as a single token in the inverted index
- Results sorted by TF-IDF: exact matches rank highest, compound matches lower
- For queries shorter than 4 characters, a warning is included in the response (trigram matching is less selective for very short queries)
- Use `--exact` to disable substring matching and search for exact tokens only
- CLI example: `xray grep "DatabaseConn" -d C:\Projects -e cs` (substring by default)
- CLI exact: `xray grep "DatabaseConn" -d C:\Projects -e cs --exact` (exact tokens only)
- MCP example: `{ "terms": ["DatabaseConn"] }` (substring by default; use `"substring": false` for exact-token-only)

### Regex search (`-r, --regex`)

- Pattern is matched against all indexed tokens using Rust regex syntax
- Anchored with `^...$` automatically — matches full tokens
- Example: `"i.*cache"` → matches `itenantcache`, `iusercache`, `isessioncache`, etc.
- Multiple regex patterns via commas: `"i.*cache,.*factory"`
- Can combine with `--all` for AND across regex patterns
- Performance: scans 754K tokens in ~12ms, then instant posting lookups

### Options

| Flag                | Description                                                                                                                                                                                                                |
| ------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `-d, --dir <DIR>`   | Directory whose content index to search (default: `.`)                                                                                                                                                                     |
| `-c, --count`       | Show match count only                                                                                                                                                                                                      |
| `--show-lines`      | Display actual line content from files                                                                                                                                                                                     |
| `--auto-reindex`    | Enabled by default. Rebuild stale indexes with their original extensions and traversal settings; build missing indexes only when `--ext` supplies an extension configuration |
| `--respect-git-exclude` | Respect `.git/info/exclude` during auto-rebuild (default: false)                                                                                                                                                        |
| `-e, --ext <EXTS>`  | Filter results by comma-separated extensions (trimmed, case-insensitive; empty entries invalid)                                                                                                                              |
| `--max-results <N>` | Limit number of results (0 = unlimited)                                                                                                                                                                                    |
| `--all`             | AND mode: file must contain ALL terms (default: OR)                                                                                                                                                                        |
| `-r, --regex`       | Treat pattern as regex, match against indexed tokens                                                                                                                                                                       |
| `--exclude-dir <S>` | Exclude files with this substring in path (repeatable)                                                                                                                                                                     |
| `--exclude <S>`     | Exclude files matching this pattern in path (repeatable)                                                                                                                                                                   |
| `-C, --context <N>` | Show N context lines around matches (with --show-lines)                                                                                                                                                                    |
| `-B, --before <N>`  | Show N lines before each match (with --show-lines)                                                                                                                                                                         |
| `-A, --after <N>`   | Show N lines after each match (with --show-lines)                                                                                                                                                                          |
| `--phrase`          | Phrase search: find a token sequence separated by whitespace via index candidates + file verification. All filtered candidates must be readable with the indexer's common decoder; read failures are errors, not zero matches |
| `--exact`           | Exact token matching only (disables default substring search); a single term can receive the normalized file-stem ranking signal                                                                                                                                                              |

Phrase searches verify every candidate remaining after extension/path filters before
writing any result records, even with `--count` or `--max-results`. A read failure
(including a deleted file, sharing violation, or exceeded read-size limit) reports
`Error: I/O error: Cannot verify phrase in 'PATH': ORIGINAL_ERROR` on stderr and
exits with code 1, without result records on stdout or a final success summary.
Initial search diagnostics may already have been written to stderr. A genuine
zero-match search still exits 0 with the existing zero-file/zero-line summary.

Verification and source display use the same decoding as content indexing:
UTF-8 (with an optional BOM), BOM-marked UTF-16LE/BE, and lossy UTF-8 decoding
for other byte sequences. Invalid UTF-8 bytes become replacement characters
(`�`), not read errors; legacy Windows-1252 text is not transcoded as Windows-1252.
The shared `MAX_INDEX_FILE_BYTES` read-size limit also applies.

Result records (including `--show-lines` source text) go to stdout; diagnostics,
counts, timing, and errors go to stderr. `--count` suppresses result records, even
when combined with `--show-lines`. If a file becomes unreadable between verification
and `--show-lines` rendering, the command reports
`Error: I/O error: Cannot read source lines from 'PATH': ORIGINAL_ERROR` and exits 1
without a final success summary. Source records already printed for earlier files
may remain on stdout; output is not an atomic snapshot of the filesystem.

Ordinary indexed-token results/counts are unchanged and come from the index.
Its `--show-lines` previews use the common decoder, and unavailable previews
are still skipped on a best-effort basis. It does not verify all indexed files
against the filesystem.

`--exclude` and `--exclude-dir` match literal, case-insensitive path substrings.
Both `\` and `/` are accepted, including mixed separators in relative or absolute
paths. The same filters apply to token, substring, regex, and phrase searches.

---

## `xray info` — Index Information

Shows all existing indexes with their status.

```bash
xray info
```

Example output:

```
Index directory: C:\Users\you\AppData\Local\xray

  [FILE] C:\Windows — 333875 entries, 47.8 MB, 0.1h ago
  [CONTENT] C:\Projects — 48986 files, 33229888 tokens, exts: [cs, rs], 242.7 MB, 0.5h ago
  [GIT]  branch=main  commits=12345  files=2500  authors=42  HEAD=abc123de  1.2 MB  0.5 hours
```

> **Note:** `[GIT]` entries appear when the MCP server (`xray serve`) builds a git history cache for the indexed directory. The git index is created automatically during `serve` and is not built by any standalone CLI command.

---

## `xray cleanup` — Remove Orphaned or Directory-Specific Indexes

Without `--dir`: removes `.file-list`, `.word-search`, `.code-structure`, and `.git-history` indexes whose recorded roots no longer exist, together with their metadata sidecars. It also removes recognized index staging files at least one hour old. Current staging names are kept if the writer process is still running or its status is unknown. Legacy `.tmp` names have no process ID; stop older Xray writers before sweeping those files.

With `--dir`: removes indexes and their metadata only for the specified directory (case-insensitive on Windows). This mode does not sweep staging files.

Both modes skip Git-history caches without usable ownership metadata. Restarting MCP for an existing repository can add the missing root when it reuses a valid cache, without rebuilding Git history.

```bash
# Remove orphaned indexes (root dirs that no longer exist)
xray cleanup

# Remove all indexes for a specific directory
xray cleanup --dir C:\Projects\MyApp

# Remove indexes for current directory (useful after E2E tests)
xray cleanup --dir .
```

| Flag       | Description                                              |
| ---------- | -------------------------------------------------------- |
| `--dir`    | Remove indexes only for this directory (instead of orphaned cleanup) |

Example output (orphaned):

```
Scanning for orphaned indexes in C:\Users\you\AppData\Local\xray...
  Removed orphaned index: Deleted_OldProject_abc12345.file-list (root: C:\Deleted\OldProject)
  Removed orphaned index: Temp_test_dir_12345_def45678.word-search (root: C:\Temp\test_dir_12345)
Removed 2 orphaned index file(s).
```

Example output (`--dir`):

```
Removing indexes for directory '.' from C:\Users\you\AppData\Local\xray...
  Removed index for dir '.': Repos_MyApp_abc12345.file-list (file-list)
  Removed index for dir '.': Repos_MyApp_def45678.word-search (word-search)
  Removed index for dir '.': Repos_MyApp_ghi78901.code-structure (code-structure)
Removed 3 index file(s) for '.'.
```

---

## `xray def-index` — Build Code Definition Index

Parses source files using tree-sitter (C#, TypeScript/TSX, Rust) or regex (SQL) to extract structural code definitions (classes, methods, interfaces, enums, stored procedures, tables, views, etc.). **Unlike the content index, this is language-specific** — supports C#, TypeScript/TSX, Rust, and SQL. See [Language Support](architecture.md#language-support) for details.

> **Note:** XML / `.csproj` / `.config` parsing is **MCP-server-only and on-demand** — it is **not** built into the persisted `.code-structure` index produced by `def-index`. Use `xray_definitions` over the MCP server to query XML files (see [MCP Server Guide](mcp-guide.md)).

```bash
# Index C# files
xray def-index --dir C:\Projects --ext cs

# Index TypeScript files
xray def-index --dir C:\Projects --ext ts

# Index TypeScript + TSX files
xray def-index --dir C:\Projects --ext ts,tsx

# Index Rust files
xray def-index --dir C:\Projects --ext rs

# Index C# + TypeScript together (mixed-language project)
xray def-index --dir C:\Projects --ext cs,ts,tsx

# Index all supported languages
xray def-index --dir C:\Projects --ext cs,ts,tsx,rs,sql

# Custom thread count
xray def-index --dir C:\Projects --ext cs --threads 8
```

**What it extracts:**

| Language               | Definition Types                                                                                                                |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| C# (.cs)               | classes, interfaces, structs, enums, records, methods, constructors, properties, fields, delegates, events, enum members        |
| TypeScript (.ts, .tsx) | classes, interfaces, enums, functions, type aliases, variables (const/let/var), methods, constructors, properties, enum members |
| Rust (.rs)             | structs, enums, traits, functions, methods, constructors (new/default), type aliases, consts, statics, fields, enum variants   |
| SQL (.sql)             | stored procedures, tables, views, functions, user-defined types, indexes, columns, FK constraints (regex-based parser)          |

Each definition includes: name, kind, file path, line range, full signature, modifiers (public/static/async/etc.), attributes/decorators (`[ServiceProvider]`, `@Injectable()`, etc.), base types/interfaces, and parent class.

**Rust call sites:** recognized expression macros (including formatting, assertions,
`vec!`, and Tokio `join!` / `try_join!`) and `tokio::select!` are parsed for explicit
calls in their arguments, futures, guards, and handlers. Nested `spawn` / `async move`
calls retain their containing function and original callable-name source lines,
including split-line chains. Nested callable bodies that are not separately
indexed report analysis gaps instead of false enclosing-function edges. This is source
analysis, not macro expansion: unknown macros, unsupported payload syntax, and
analysis limits retain incomplete-analysis evidence instead of guessing edges.
Definition indexes from before this change rebuild automatically (format v12).
See [`xray_callers`](mcp-guide.md#xray_callers--call-tree) for completeness reporting.

**TypeScript field type resolution** for call-site analysis supports three patterns:

- Constructor DI parameters: `constructor(private service: UserService)`
- Typed class fields: `private cache: CacheService;`
- Angular `inject()` function: `private store = inject(Store)` and `this.router = inject(Router)` (generic type params like `Store<AppState>` are stripped to base name)

**Performance:**

| Metric                | Value                           |
| --------------------- | ------------------------------- |
| ~48,600 files         | ~16-32s (varies by CPU/threads) |
| Definitions extracted | ~846,000                        |
| Call sites extracted  | ~2.4M                           |
| In-memory size        | ~324 MB                         |
| On-disk size          | ~103 MB (LZ4 frame, ~3.2× compression) |

**Options:**

| Flag                | Description                                     |
| ------------------- | ----------------------------------------------- |
| `-d, --dir <DIR>`   | Directory to scan recursively (default: `.`)    |
| `-e, --ext <EXTS>`  | Extensions to parse (default: `cs`)             |
| `-t, --threads <N>` | Parallel parsing threads, 0 = auto (default: 0) |
| `--respect-git-exclude` | Respect `.git/info/exclude` (default: false; xray ignores it so locally-excluded files are still indexed) |

---

## `xray def-audit` — Audit Definition Index Coverage

Loads a previously built `.code-structure` file from disk (instant, no rebuild) and reports which files have 0 definitions. Files >500 bytes with 0 definitions are flagged as "suspicious" — possible parse failures.

```bash
# Show all suspicious files (>500B, 0 definitions)
xray def-audit --dir C:\Projects --ext cs

# Only flag files >2KB as suspicious
xray def-audit --dir C:\Projects --ext cs --min-bytes 2000

# Also show files with lossy UTF-8 conversion
xray def-audit --dir C:\Projects --ext cs --show-lossy
```

**Options:**

| Flag                 | Description                                                 |
| -------------------- | ----------------------------------------------------------- |
| `-d, --dir <DIR>`    | Directory that was indexed (default: `.`)                   |
| `-e, --ext <EXT>`    | Extensions that were indexed (default: `cs`)                |
| `--min-bytes <N>`    | Min file size to flag as suspicious (default: 500)          |
| `--show-lossy`       | Also show files that required lossy UTF-8 conversion        |

**Example output:**

```
[def-audit] Index: 48730 total files, 48177 with definitions, 553 without definitions
[def-audit] 854865 definitions, 0 read errors, 44 lossy-UTF8 files
[def-audit] 390 suspicious files (>500B with 0 definitions):
  C:\...\GlobalSuppressions.cs (2312 bytes)
  C:\...\AssemblyInfo.cs (2122 bytes)
  ...
```

> **Note:** Most "suspicious" files are legitimate — `AssemblyInfo.cs` and `GlobalSuppressions.cs` contain assembly-level attributes that the parser doesn't extract. Use `--min-bytes` to raise the threshold.

---

## `xray serve` — Start MCP Server

Exposes MCP over stdio. With an explicit `--dir`, compatible clients automatically share one workspace backend and its indexes; each `serve` process remains a lightweight proxy. `--dir .` retains dynamic, private workspace binding. See the [MCP Server Guide](mcp-guide.md#shared-workspace-backend) for lifecycle, configuration compatibility, diagnostics, and tests.

```bash
# Start MCP server for C# files
xray serve --dir C:\Projects --ext cs

# With file watching and code definitions
xray serve --dir C:\Projects --ext cs --watch --definitions

# Mixed C# + TypeScript project
xray serve --dir C:\Projects --ext cs,ts,tsx --watch --definitions

# Mixed C# + SQL project
xray serve --dir C:\Projects --ext cs,sql --watch --definitions

# Rust project
xray serve --dir C:\Projects --ext rs --watch --definitions
```

**Options:**

| Flag                   | Description                                                          |
| ---------------------- | -------------------------------------------------------------------- |
| `-d, --dir <DIR>`      | Directory to index and serve (default: `.`)                          |
| `-e, --ext <EXTS>`     | File extensions, comma-separated (default: `cs`)                     |
| `--watch`              | Watch for file changes and update indexes incrementally              |
| `--definitions`        | Load (or build on first use) code definition index (tree-sitter AST) |
| `--metrics`            | Add `responseBytes` and `estimatedTokens` to every tool response     |
| `--standalone`         | Use a private stdio server; refuses an existing owner of an explicitly selected workspace |
| `--debounce-ms <MS>`   | Debounce delay for file watcher (default: 500)                       |
| `--no-periodic-rescan` | Disable the periodic rescan fail-safe (see note below)               |
| `--rescan-interval-sec <SECS>` | Interval for the periodic rescan (default: 300, min: 10 enforced at runtime) |
| `--log-level <LEVEL>`  | Log level: error, warn, info, debug (default: info)                  |
| `--max-response-kb <N>`| Max response size in KB before truncation, 0 = unlimited (default: 16)|
| `--debug-log`          | Write MCP request/response traces and memory diagnostics to `.debug.log` in index dir|
| `--respect-git-exclude` | Respect `.git/info/exclude` during auto-rebuild (default: false; xray ignores it so locally-excluded files are still indexed) |

Directory rename, move, and removal notifications update affected files after the
watcher debounce, with the same indexing exclusions as individual file changes.
This does not require the periodic rescan.

**Periodic rescan fail-safe** (`--no-periodic-rescan`, `--rescan-interval-sec`):

The `notify` crate (and `ReadDirectoryChangesW` on Windows) is best-effort and may drop file events under floods (e.g., immediately after `git checkout && git pull`). When `--watch` is enabled, a background thread runs every `--rescan-interval-sec` seconds (default 5 min) and walks the workspace to detect drift between the on-disk state and the in-memory `ContentIndex` / `FileIndex`. Any drift triggers reconciliation via the same code paths as the live event loop, and `WatcherStats::periodicRescanDriftEvents` (visible in `xray_info`) is incremented — non-zero values in production indicate the watcher is missing events. Pass `--no-periodic-rescan` to disable. Values for `--rescan-interval-sec` below 10 seconds are silently raised to 10 to prevent self-DoS on large workspaces.

---

## `xray serve-workspace` - Select or set up a workspace profile

```powershell
xray serve-workspace --profiles C:\Users\you\AppData\Local\xray\workspaces
```

Selects the nearest registered ancestor of the process working directory,
loads its versioned `config.json`, and starts an ordinary explicit-root shared
MCP proxy. Profiles retain each workspace's `serve` arguments; clients need
only one personal MCP registration, without a `cwd` variable. When the launch
directory has no profile, clients advertising MCP roots can supply exactly one
file root through `roots/list` after initialization. This supports user-scoped
VS Code servers launched outside the workspace. An unregistered workspace
exposes `xray_setup` to propose extensions and obtain explicit user confirmation
before creating a profile or starting indexes. Without MCP roots, first-use setup
requires launching from inside a Git workspace. Multiple discovery roots and
invalid or ambiguous profiles still fail explicitly.

The MCP `instructions` field depends on the launch directory. Inside a registered
workspace the client receives the full `serve` guidance for its languages.
Elsewhere the workspace is not known at initialization, so the client receives a
short language-neutral text that also covers `XRAY_SETUP_REQUIRED`. It is not
replaced after the workspace is selected.

Use `setup-xray.ps1 -UserMcp -RepoPath <workspace>` to install profiles.
See [personal MCP setup](installation.md#personal-mcp-with-workspace-profiles)
for locations, schema, migration, client configuration, and
[first-use setup](installation.md#first-use-setup-for-an-unregistered-workspace).

## `xray tips` — Best Practices Guide

Prints the same best practices and strategy recipes available via the `xray_help` MCP tool. Patterns for architecture exploration, call chains and stack traces use conditional steps: read identified targets directly and minimize unnecessary rounds without a fixed call quota or loss of evidence.
