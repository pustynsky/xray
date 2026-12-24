# MCP Server Guide

Complete guide for the `xray serve` MCP server — setup, tools API, and examples.

## Overview

The MCP server starts its event loop **immediately** and responds to `initialize` / `tools/list` without waiting for indexes to build. If a pre-built index exists on disk, it is loaded synchronously (< 3s). Otherwise, indexes are built in a background thread — search tools return a friendly "Index is being built, please retry" message until ready. This eliminates startup timeouts when Roo/VS Code launches the server for the first time.

## Shared workspace backend

With an explicit `--dir`, `xray serve` is a lightweight stdio proxy. The first
connection automatically starts a separate backend for the canonical workspace;
additional compatible connections reuse its indexes, watcher, rescan and caches.
Different workspaces have separate backends. Existing MCP configuration does not
need to change, and no manual backend startup or administrator privileges are required.

Connections must use the same normalized serve arguments, executable build, and
`XRAY_*` / `GIT_*` environment settings, except `GIT_ASKPASS` and
`GIT_TERMINAL_PROMPT`. These two credential-prompt controls belong to the MCP host,
so VS Code and Copilot CLI can share a backend even when their values differ,
are empty, or are missing. Git configuration, repository, index and object-path
settings still participate in compatibility. This exception does not change the
environment inherited by the backend or forward per-client credentials; Git
commands use the backend's launch environment.

A conflict reports the differing setting
names instead of silently using the first client's settings or loading another
copy. Extension order, case and duplicates are normalized. Reindex can rebuild the
shared indexes, but cannot switch the workspace or change the indexed extensions.
Restart all connections to change backend configuration. While compatible sessions
are still active, a conflicting connection is rejected without stopping them. Once
none remain, a connection with a new configuration retires the idle backend: it stops
admitting sessions, saves its indexes, and releases ownership before a replacement
starts. The proxy retries this startup handshake within its existing startup timeout;
there is no need to wait out the idle timeout. Tool requests are not replayed.
Stop old-version servers before upgrading: older binaries do not participate in
backend ownership locking.

Each connection has its own MCP protocol state and policy-reminder state. Tool
handlers execute serially across connections, so a long reindex can delay other
clients. Proxies keep one call in flight per session and bound buffered input.
Disconnecting a proxy drains its replies and closes its stdout/stderr. Once all
connections close, the backend saves and exits after 600 seconds (10 minutes) without
connections. `XRAY_BACKEND_IDLE_SECONDS` accepts an integer from 1 to 3600 and
overrides this default. A connected but inactive client keeps the backend alive.
This timeout does not prevent the host from terminating its Windows Job Object.

The idle timer belongs to each workspace backend independently. Activity in workspace
B does not extend the lifetime of an idle workspace A, and A stopping does not stop B.
For a per-workspace override, set the environment value in that workspace's MCP entry:

```json
"env": {
  "XRAY_BACKEND_IDLE_SECONDS": "600"
}
```

Another workspace can use a different value, such as `"1800"` for 30 minutes.
All clients of the same workspace must use the same environment setting; omitting it
uses the 600-second default. Apply an override consistently to both VS Code and
Copilot CLI configurations when they share that workspace.

If a backend exits or its host terminates its Windows Job Object, surviving proxies
keep their MCP channels open, elect one replacement, and restore their initialization
state. Indexes may need to reload, so requests can pause during recovery. Only MCP
initialization is repeated. A tool call whose response was lost gets an explicit
JSON-RPC error saying its outcome may be unknown; tool calls and edits are never
replayed automatically. Check the actual result before retrying an edit. If recovery
fails within the startup deadline, the proxy reports the failure and exits.

Local IPC is restricted to the current user: named pipes on Windows and Unix
sockets on Unix. Windows first attempts an independent backend. If the host denies
process breakaway, Xray launches the same shared backend inside the permitted host
job and logs that mode. It does not require elevation, a service, a manual launch,
or a different MCP command. Connection recovery handles termination of that job;
there is still one owner of the heavy indexes, not a private index per session. Proxy
stderr reports the backend PID. Backend stderr is stored under the index directory
in `backends/<workspace-key>.log`; `--debug-log` continues to enable index and
protocol diagnostics in the existing workspace debug log.
On Windows, runtime Git commands and the PID probe use `CREATE_NO_WINDOW`, so
startup/history indexing and Git tools do not open console windows. Their captured
output and error reporting are preserved; no MCP configuration flag is needed.
Clippy enforces use of the shared command constructor in production code. The
backend launcher applies its own process flags and has a local, documented exception;
process-test harnesses and build-time Git metadata probes have separate exceptions.

`--standalone` retains a private stdio server for troubleshooting. It cannot run
alongside a shared owner of the same workspace. The existing dynamic `--dir .`
mode remains private because MCP roots can change its workspace after initialize;
it prints a notice. Use an explicit workspace path to share indexes. Standalone
CLI index-writing commands and older servers are not coordinated by the new
backend lock; do not run them concurrently with a backend writing the same caches.

### Running lifecycle tests

Run the complete backend suite, including positive startup and recovery inside
restricted Windows jobs, using:

```powershell
.\scripts\test-shared-backend.ps1
```

The script runs `cargo test --locked --test shared_backend_stdio -- --nocapture`.
The same tests are part of normal Windows and Ubuntu CI; positive Windows lifecycle
tests are not skipped when breakaway is unavailable. They cover concurrent startup,
configuration conflicts, workspace isolation, watcher updates, edit/reindex, stdin
and output draining, idle configuration replacement, idle shutdown, recovery after
backend death, and loss of an edit response without replaying the edit. A Windows
regression places clients in separate jobs that forbid breakaway, terminates the
first client's entire job, and verifies the surviving sessions share one replacement.
The replacement regression checks an explicit retirement event with a client deadline
shorter than the old idle timeout, rather than imposing a CPU-dependent startup budget.


## Setup in VS Code

For a setup shared by ordinary Copilot Chat, SDK Agent Host, and standalone
Copilot CLI, use [personal MCP with workspace profiles](installation.md#personal-mcp-with-workspace-profiles).
The native `serve-workspace` command selects per-repository settings without
editing a tracked workspace MCP config or requiring a CLI wrapper.
For an unregistered workspace it offers
[first-use setup](installation.md#first-use-setup-for-an-unregistered-workspace)
through `xray_setup`: propose extensions, ask the user for approval, confirm,
then wait for `xray_info` to report ready indexes before retrying the request.
The manual workspace registration below does not configure SDK Agent Host.

1. **Install xray** (if not already):

   ```bash
   cargo install --path .
   # Or copy xray.exe to a folder in your PATH
   ```

2. **Build a content index** for your project:

   ```bash
   xray content-index -d C:\Projects\MyApp -e cs,sql,csproj
   ```

3. **Create `.vscode/mcp.json`** in your workspace root:

   ```json
   {
     "servers": {
       "xray": {
         "command": "C:\\Users\\you\\.cargo\\bin\\xray.exe",
         "args": [
           "serve",
           "--dir",
           "C:\\Projects\\MyApp",
           "--ext",
           "cs,csproj,xml,config",
           "--watch"
         ]
       }
     }
   }
   ```

   > **Tip:** Include non-code file extensions like `csproj`, `xml`, `config`, `manifestxml` in `--ext` to search NuGet dependencies, project settings, connection strings, and other configuration files alongside your code.

4. **Restart VS Code** — the MCP server starts automatically. Your MCP-compatible AI agent (Roo Code, Cline, etc.) now has access to all MCP tools. The server also sends an `instructions` field during MCP initialization with best practices for tool selection. The instructions include:
   - **INTENT → TOOL MAPPING:** compact positive-framed lookup (`"see context around a match" → xray_grep showLines`, `"read source code" → xray_definitions includeBody`, etc.). Placed immediately after `CRITICAL OVERRIDE` so intent-first models see it before reaching NEVER-rules.
   - **MANDATORY PRE-FLIGHT CHECK:** before using a built-in, check intent and scope, then identify a permitted exception or stay with Xray. Habit and quick checks are not exceptions.
   - **DECISION TRIGGERs:** routing guards for built-in operations, including editing and search. Indexed-body reads prefer selected definitions; required outside context has a scoped fallback.
   - **Fallback rule:** check uncertain file types with `xray_info`. For any file, use a permitted exact raw read only if structural tools and scoped content search cannot supply required context or edit ranges.
   - **Strategy Recipes:** an on-demand `xray_help` reference rather than inlined recipes. Steps are conditional; minimize unnecessary rounds without a fixed call quota or loss of evidence.
   - **Named policy anchor:** the instructions are wrapped in `=== XRAY_POLICY ===` / `================================` so the agent sees a stable, reusable policy name during MCP initialization.

   `serve-workspace` started outside a registered workspace does not know the workspace or its languages yet, so it sends a [short version](cli-reference.md#xray-serve-workspace---select-or-set-up-a-workspace-profile) instead.

5. **Verify** — ask the AI: _"Use xray_grep to find all files containing HttpClient"_

### Tool availability versus preference

The verification above checks that the tool is available. To make an explicit
Xray-first choice across sessions, follow the
[manual code-discovery preference setup](installation.md#make-xray-preferred-for-code-discovery).
It includes persistent client instructions and checks using ordinary requests
that do not name an Xray tool.

MCP initialization instructions, tool descriptions, and response reminders guide
the model; they do not enforce tool selection or override higher-priority host
instructions. Strong wording in the server's guidance does not grant it higher
instruction priority. Client and harness support
determines how guidance is loaded. Exclusive Xray-only operation requires
restrictions enforced by the host, not a server instruction or a more forceful
prompt.

> **Installing into a shared repo?** Setup writes local `.github/mcp.json` and `.vscode/mcp.json`, skips tracked target files, and leaves the root `.mcp.json` untouched. See [local configuration and legacy migration](installation.md#local-mcp-configuration-and-legacy-migration). New installations do not use Git filters or index flags.

## Exposed Tools

| Tool                         | Description                                                                                                                             |
| ---------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| `xray_grep`                | Search content index with TF-IDF ranking, single exact-token file-stem signal, regex, phrase, AND/OR                                                                         |
| `xray_definitions`         | Search code definitions (classes, methods, interfaces, etc.). Supports C#, TypeScript/TSX, Rust (tree-sitter) and SQL (regex). `containsLine`, `includeBody`, `audit`. Relevance-ranked when name filter is active. Requires `--definitions` |
| `xray_callers`             | Find callers / callees and build recursive call tree. Supports C#, TypeScript/TSX, and SQL (EXEC call chains). Requires `--definitions`  |
| `xray_fast`                | Search pre-built file name index (instant). `pattern` is an array of strings (multi-pattern OR). Results ranked: exact stem → prefix → contains        |
| `xray_info`                | Show all indexes with status, sizes, age                                                                                                |
| `xray_reindex`             | Force rebuild + reload content index                                                                                                    |
| `xray_reindex_definitions` | Force rebuild + reload definition index. Requires `--definitions`                                                                       |
| `xray_edit`                | Edit files by line-range operations or text-match replacements. Auto-creates new files. Supports best-effort multi-file edits (`paths`), insert after/before, expectedContext. Returns unified diff |
| `xray_help`                | Best practices guide, strategy recipes, performance tiers                                                                               |
| `xray_git_history`         | Fast direct-path history from the workspace cache by default; use `noCache=true` for exact `git --follow` lineage                      |
| `xray_git_diff`            | Commit history with full diff/patch. Always uses CLI (cache has no patch data)                                                          |
| `xray_git_authors`         | Top authors for a file ranked by commit count. Uses in-memory cache when available (sub-millisecond), falls back to CLI                  |
| `xray_git_activity`        | Activity (changed files) for a date range, optionally filtered by path. Uses in-memory cache when available (sub-millisecond), falls back to CLI |
| `xray_git_blame`           | Line-level attribution (`git blame`) for a file or line range. Returns commit hash, author, date, and content per line                   |
| `xray_branch_status`       | Shows current git branch status: branch name, main/master check, behind/ahead counts, dirty files, fetch age. Call before investigating production bugs |

## What the AI agent sees

When the AI connects, it discovers tools with full JSON schemas. Each tool has a detailed description with required/optional parameters and examples.

Example interaction:

```
AI:  "Let me search for HttpClient in your codebase..."
     → calls xray_grep { terms: "HttpClient", maxResults: 10 }
     ← receives JSON with file paths, scores, line numbers
AI:  "Found 1,082 files. The most relevant is CustomHttpClient.cs (score: 0.49)..."
```

---

## Response guidance fields

MCP tool responses can carry two independent guidance types:

| Field | When present | Description |
|---|---|---|
| `policyReminder` | According to the configured cadence | Compact re-materialization of `XRAY_POLICY`, including indexed extensions and an `INTENT->TOOL:` oneliner. The default `adaptive` cadence emits it on the first response, every 25 responses, and after 30 minutes without a response |
| `nextStepHint` | Selected JSON responses | Fixed-dictionary hint suggesting the most likely next xray tool |

Behavior rules:

- `XRAY_POLICY_REMINDER=adaptive|always|off` controls policy frequency independently of presentation; unset or unknown values use `adaptive`, while `1|true|yes|on` and `0|false|no` map to `always` and `off`
- The mode is captured when the server context starts; restart Xray after changing it
- `nextStepHint` and unknown-argument warnings remain available on every applicable response regardless of policy cadence
- With the default text-prefix presentation, a policy reminder uses the framed `XRAY AGENT GUIDANCE` banner; hint/warning-only prefixes are compact unframed lines
- Wire clients must not detect a prefix by the banner: if the first non-whitespace byte is not `{`, split once at the first blank line and parse the suffix as JSON
- `XRAY_GUIDANCE_PREFIX=0|false|no|off` keeps present guidance fields inside `summary`; it does not change policy cadence
- JSON error envelopes participate in the same guidance pipeline; successful non-JSON responses remain unchanged
- Response truncation and metrics account for the final rendered response

### `nextStepHint` dictionary

Initialization gives the Xray-first routing rules. Use `xray_definitions` directly
for a known symbol or line; batch compatible names with the same filters and
ranges. Neither a symbol map nor `xray_help` is a prerequisite. Use `xray_help`
for examples, including edit modes and pagination workflows.

The table lists fallback wording; tool-specific hints take precedence. Navigation is optional:
stop when evidence is sufficient, and verify that suggested corrections preserve
the intended target and restrictions. A generated first-file symbol map is not
a search continuation or an exhaustive plan; skip it for an identified target.

| Tool | `nextStepHint` |
|------|----------------|
| `xray_grep` | `"Next: if needed, narrow xray_grep filters or read known parser-active targets with xray_definitions."` |
| `xray_fast` | `"Next: if needed, xray_definitions for parser-active targets or xray_grep for content."` |
| `xray_definitions` | `"Next: if needed, xray_callers for calls or xray_grep for text/config references."` |
| `xray_callers` | `"Next: if needed, xray_definitions for selected source or xray_grep for text references."` |
| `xray_edit` | `"Next: if verifying, xray_definitions for selected source or xray_grep for related references."` |
| `xray_git_*` / `xray_branch_status` | `"Next: if needed, xray_definitions for selected source or xray_callers for impact."` |
| `xray_info`, `xray_help`, `xray_reindex`, `xray_reindex_definitions` | _(not present)_ |

For `xray_grep` and `xray_fast` the server first tries a result-aware hint derived from the matched files. The values above are the fallbacks used when no result-specific hint applies.

Example:

```json
{
  "summary": {
    "tool": "xray_grep",
    "policyReminder": "=== XRAY_POLICY - ENFORCEMENT === REQUIRED: use xray_* for indexed reads, searches and edits. NO EXCEPTIONS for habit or quick checks. STOP: using a built-in when Xray covers the case is a protocol error. VIOLATION = calling built-in equivalents for [rs]: use xray_definitions (read), xray_grep (search), xray_edit (edit). INTENT->TOOL: context-around-match->xray_grep showLines | read-method-body->xray_definitions includeBody | stack-trace (file:line)->xray_definitions containsLine | replace-in-files->xray_edit | list-dir->xray_fast dirsOnly | find-callers->xray_callers. ================================",
    "nextStepHint": "Next: if needed, narrow xray_grep filters or read known parser-active targets with xray_definitions."
  }
}
```

---

## Response delivery

Set `XRAY_TRANSPORT_MAX_BYTES` in the MCP server environment when a client needs a hard response-text limit. For example, `16384` caps the combined UTF-8 text blocks, including guidance and metrics, at 16 KiB. The value must be an integer of at least 512. It is read when finalizing each response; unset leaves the existing per-tool budgets in place. This is a text-content limit, not a limit on the surrounding JSON-RPC envelope. If useful content cannot fit, Xray returns a compact error instead of claiming a complete result.

With `includeBody=true`, `containsLine` centers the available body window on the
requested line. The inclusive, 1-based `bodyLineStart`/`bodyLineEnd` range takes
precedence and is intersected with the definition bounds. With
`includeDocComments=true`, those bounds include adjacent doc comments. The
per-body `maxBodyLines` and shared `maxTotalBodyLines` cap delivery within that
range; zero disables only the corresponding line cap. The response byte budget
still applies and can cut the fragment further at a line boundary.

`bodyStartLine` and `bodyEndLine` describe the delivered fragment;
`bodyAnchorVisible` reports whether it contains the anchor. `bodyComplete`
covers the whole definition (including requested doc comments), while
`bodyRangeComplete` covers only the range requested by this call. A range that
does not intersect the definition is an empty request: the entry has an empty
`body` with `bodyOmitted`, `bodyRangeComplete: true`, and no budget reason.
Body-line accounting compares that request with the delivered lines. Budget reasons
distinguish line limits (`body_line_budget`) from byte fitting
(`body_byte_budget`); choosing a smaller range is not a budget cut.

Partial bodies can provide `bodyContinuation.beforeArgs` and/or `nextArgs` for
`xray_definitions`. Pass these argument objects unchanged. The exact file,
name, kind, parent (when present), and indexed start/end lines identify the
definition. `bodyTarget.sourceHash` is the SHA-256 of the decoded file snapshot.
Changing only the budget can resize delivery for the same requested interval;
changing the interval, target, doc-comment setting, or filters is a new read.
Cross-tool filters that cannot be represented by `xray_definitions` produce
`bodyContinuationUnavailable` instead of a broader query.

An index rebuild alone does not invalidate an unchanged, authorized target.
If Xray reports `body_source_changed` or `body_target_changed`, restart the
lookup and do not combine those fragments with a new read. The target must
remain authorized in the active workspace; switching workspaces does not
rebind the continuation to an identically named file in the new workspace.

For a local question, a complete requested range may be sufficient. For a
whole-symbol read, track delivered ranges and every outstanding before/after
branch on the same versioned target. A final fragment can have
`bodyRangeComplete=true`, `bodyComplete=false`, and no continuation on that
branch; do not wait for the last response to claim whole-symbol completeness.
Absence of continuation, including `bodyContinuationUnavailable`, is not proof
that all source has been delivered. `safeForExactSemantics` is not a missing-body
signal: file/parent/base-type scope can make it false even with full source.

Paginated lists provide `resultStatus.page.nextArgs`, including the original query and the final continuation token after byte fitting. Use it with the same tool and stop when it is absent. Unknown argument names must be corrected before Xray can generate ready-to-run continuation arguments.

Definition-index-backed `xray_callers` and `xray_definitions` results report
`resultStatus.indexGeneration`: the applied generation of the graph used to answer
that request. While a definition update is in progress (`index_update_in_progress`)
or Xray knows a definition input is unavailable (`definition_input_unavailable`), the tool may
still return indexed results, but reports `status="partial"`, `complete=false`,
`safeForExactSemantics=false`, `safeForExhaustiveClaims=false`, and `totalKnown=false`
(also on `page` when present). Treat matches as provisional and do not infer absence
or exhaustive coverage from them. The freshness reason is appended to existing
`reasons`. Direct XML parsing and definition coverage audit are not stamped.
`indexGeneration` is not a continuation token and does not change cursor rules.
Freshness reflects known work, not a check of the filesystem on each request.
After a restart, transient observations must be rediscovered; a cached full build
can still identify source files it discovered but could not read or parse.

Definition discovery can return up to three `recommendedNextQueries` with `operation: "readSelectedDefinition"`. Each reads one selected file/name/kind/parent using `exactNameOnly=true`, `autoCorrect=false`, and a snapshot-bound `bodyTarget`. Applicable filters, ranges, enrichment, and body budgets are retained; the original discovery query is unchanged. Ambiguous identities or unavailable snapshots do not produce an exact read. Body continuation takes priority over optional hints.

Cross-tool navigation uses `summary.nextStepQuery` when the selected target and original restrictions can be represented. Otherwise, the hint explains why no equivalent query was generated. Search alternatives, including punctuation cleanup, token intersection, and literal source-line matching, carry `semanticsChanged: true` outside `args`; they are not equivalent rewrites. Execute only the nested `args` object with its named tool. All hints count toward the final transport limit and may be omitted to preserve result delivery.

### Index build status at startup and during a workspace switch

With `--definitions`, `xray_callers` needs both the definition and content indexes.
If it returns `INDEX_BUILDING`, poll `xray_info` until both entries have no `status`
field, then retry the same request. A building index is not evidence of zero callers.

During a dynamic workspace switch, an already-running content build follows the latest binding; `contentIndexAction: "build_in_progress"` does not require another request to schedule it. Poll `xray_info` until the content entry has no `status` field (an empty index is also ready). If a build fails for the current workspace, content tools return the JSON error `INDEX_BUILD_FAILED`, and `xray_info` reports content `status: "failed"` with a retry hint. Fix the underlying cause and call `xray_reindex`; polling alone does not retry a failed build. A roots change awaiting explicit reindexing is not a build failure.

## Common arg name mistakes (alias hints)

All xray MCP tools validate incoming args against their JSON schema. Unknown
or alien-named keys are reported in `summary.unknownArgsWarning` (default) or
as a hard `UNKNOWN_ARGS` error when `XRAY_STRICT_ARGS=1` is set. The most
common LLM/agent mistakes get a direct “Use 'X' instead” hint via a built-in
alias table; everything else falls back to a Jaro-Winkler nearest-name
suggestion.

| You probably meant… | The xray name | Notes |
|---|---|---|
| `isRegexp`, `useRegex`, `is_regex` | `regex` | VS Code `grep_search` shape. |
| `includePattern` | `file` | xray `file=` is **substring + comma-OR**, not a glob. Example: `file='Service,Client'`. |
| `excludePattern` | `excludeDir` | Array of directory names. |
| `glob` | `pattern` | `xray_fast` auto-detects `*` / `?`. |
| `query`, `search` | `terms` (grep) / `name` (definitions) | |
| `path`, `filePath`, `file_path` | `file` (single file) or `dir` (directory) | |
| `directory` | `dir` | |
| `limit`, `max`, `count` | `maxResults` | |
| `function`, `func`, `methodName` | `method` | `xray_callers`. |
| `caller` / `callee` | `direction='up'` / `direction='down'` | |
| `preview`, `dry_run`, `dryrun` | `dryRun` | |
| `find`, `oldText`, `oldString`, `newText`, `newString` | `edits=[{search:'…', replace:'…'}]` | `xray_edit` Mode B. |
| `since` / `until` | `from` / `to` | git tools. |
| `repository`, `repoPath`, `repo_path` | `repo` | git tools. |

With `XRAY_STRICT_ARGS=1` (or `true`/`yes`/`on`) set in the server's
environment, unknown args produce an immediate error response — useful in CI
and for agent test runners that want to surface mistakes loudly. Default is
warning-only so existing scripts don't break.

## `xray_grep` mixed terms

In the default substring mode, a request can mix identifier substrings with
literal phrases. For example, `terms=["postMessage","addEventListener('message"]`
finds `postMessage` inside a token and matches the second term literally.
Both are case-insensitive. `mode="or"` returns files matching either term;
`mode="and"` requires both in the same file, not necessarily on the same line.
Mixed responses report `execution.effectiveMode="mixed"` and
`execution.perTermModes` in the order of the normalized, deduplicated terms.
Explicit `phrase=true` still treats every term as a literal phrase.

## `xray_grep` multi-term auto-balance

Multi-term substring-OR and mixed-OR queries (e.g.
`terms=["TODO","clearTimeout","localStorage"]`) auto-balance when ONE term
contributes ≥10× more total occurrences than the rarest matched term.
Dominant-only files beyond an auto-derived cap (`min(100, max(20, 2 *
second_max))`) are dropped so rare-term matches stay visible. Files matching
≥2 distinct terms are always kept. When balancing fires, `summary.autoBalance`
carries `{ dominantTerm, dominantOccurrences, secondMaxOccurrences,
minNonzeroOccurrences, ratio, cap, droppedFiles, hint }`, and the same hint
is appended to `summary.warnings[]`.

Opt-out: pass `autoBalance=false` to keep the previous TF-IDF order verbatim.
Override the cap: pass `maxOccurrencesPerTerm=N` (0..=10000). No effect on
AND mode, regex, phrase, lineRegex, or single-term queries. Auto-balance runs
before cursor pagination, so every page traverses one stable balanced sequence.


## `xray_grep` — Content Search

Search content index with TF-IDF ranking. A single exact-token request (`substring: false`) also uses a normalized file-stem signal; multi-term and other search modes keep their existing scoring. Supports multi-term (AND/OR), regex, phrase, and substring search. **Language-agnostic** — works with any text file indexed via `--ext` (C#, Rust, Python, JS/TS, XML, JSON, config, etc.).

Substring search is **on by default** in MCP mode — compound identifiers like `IUserService`, `m_userService`, `UserServiceFactory` are automatically found when searching for `UserService`. Auto-disabled when `regex` or `phrase` is used. Use `"substring": false` for exact-token-only matching.

All grep modes page files only after their final deterministic ranking and before line-preview formatting. `maxResults` is the page size (`0` means all remaining files). Repeat the same query with `continuationToken`, omit `offset`, and stop when the token is absent. Tokens are bound to the normalized query and content-index epoch. Byte fitting may return fewer files than requested; the next token advances by the number actually returned. `countOnly=true` remains a global aggregate response and rejects `offset` or `continuationToken`. `xray_grep` rejects `offset > ranked file count`; `offset == count` returns an empty terminal page.

Ranking is TF-IDF descending then path ascending for token, token-regex, and substring modes; phrase and lineRegex use occurrences descending then path ascending; invert uses path ascending. Substring-OR auto-balance filters the full ranked sequence before pagination. If the byte budget removes a preview or leaves only context, the response uses spare bytes on the fitted page to restore whole matching lines. It tries one fitting match per file in ranked order before adding more matches or context. A line that cannot fit does not block later lines. `lineContentOmitted: true` means none of that file's preview could be returned; `lineContentLinesOmitted` reports omitted source lines for shortened previews. File and occurrence totals still count matches without previews. Narrow the search to recover more previews. If even one file's metadata cannot fit, `single_item_exceeds_response_budget` returns `isError=true` without advancing the offset.

**Token regex (`regex=true`, CLI `--regex`):** pattern syntax is preserved, not
lowercased: `\d+` and `\D+` remain different conditions. Matching is
case-insensitive by default; inline flags can override it. The entire expression
matches a whole indexed token, including each branch of `alpha|beta`, so that
pattern does not match `alphabet` or `prebeta`. Noncapturing wrapping preserves
user capture numbers and names. Invalid source is an error, not an empty result.
Tokens contain no whitespace, so `\s+` legitimately returns no matches.

Only identical regex sources are deduplicated, preserving their first occurrence.
Different source spellings remain separate even when their matches overlap;
overlapping-pattern AND accounting remains a known limitation (#468), not fixed
by syntax preservation. Remove redundant equivalent patterns when using AND.
Literal token/substring/phrase normalization and raw-line `lineRegex` behavior
are unchanged. MCP preserves whitespace inside each pattern; CLI retains its
existing comma-separated, trimmed pattern input. Continuation tokens remain
bound to the original request, not to normalized or compiled patterns.

> **MCP ↔ CLI parameter name mapping:** MCP `mode: "and"` = CLI `--all`, MCP `substring: false` = CLI `--exact`, MCP `countOnly: true` = CLI `-c/--count`, MCP `showLines: true` = CLI `--show-lines`, MCP `contextLines` = CLI `-C/--context`. See [CLI Reference — `xray grep`](cli-reference.md#xray-grep--search-inverted-content-index) for CLI usage.

### Parameters

| Parameter      | Type    | Default | Description                                                                                          |
| -------------- | ------- | ------- | ---------------------------------------------------------------------------------------------------- |
| `terms`        | array&lt;string&gt;  | — | Search terms (required). Multi-element array for multi-term OR/AND. **BREAKING 2026-04-25:** comma-separated string form is hard-rejected — pass `["foo", "bar"]` instead of `"foo,bar"` |
| `dir`          | string  | server's `--dir` | Directory to search. If a **file path** is passed by mistake, it is auto-converted to its parent directory + `file` filter, and `summary.dirAutoConverted` is populated with a hint (no error) |
| `file`         | array&lt;string&gt;  | — | Restrict results to files whose path or basename contains any of these substrings (case-insensitive). Multi-element array for OR (e.g., `["Service", "Client"]`). Combines with `dir`/`ext`/`excludeDir` via AND. Prefer this over passing a file path in `dir`. **BREAKING 2026-04-25:** array required |
| `ext`          | array&lt;string&gt;  | all indexed | File extension filter (e.g., `["rs", "toml"]`). **BREAKING 2026-04-25:** array required |
| `mode`         | string  | `"or"` | Multi-term mode: `"or"` = ANY term, `"and"` = ALL terms (CLI: `--all`)                               |
| `regex`        | boolean | false   | Treat terms as regex pattern                                                                         |
| `phrase`       | boolean | false   | Literal string match on raw file content -- works with XML tags, angle brackets, slashes, no escaping needed. Example: `terms=['<MaxRetries>3</MaxRetries>'], phrase=true`. Multi-element `terms` arrays are searched independently with OR/AND semantics |
| `lineRegex`    | boolean | false   | Line-anchored regex search. Auto-enables `regex=true` and disables `substring`. Unlike default regex (which matches against tokenized index entries — alphanumeric+underscore only), `lineRegex` applies the pattern to each line of file content with `multi_line=true`, so `^` and `$` anchor to line boundaries and patterns may contain spaces, punctuation, brackets, etc. Required for: markdown headings (`^## `), C# attributes (`^\s*\[Test\]`), Rust function signatures (`^pub fn`), end-of-line braces (`\}$`). Whitespace inside patterns is **significant** — patterns are NOT trimmed (`'^## '` ≠ `'^##'`). Include a distinctive word of 3+ characters, anywhere in the pattern and in every alternative of a `\|`, so that only files containing it are read (`//\s*(TODO\|FIXME)` reads files with `todo` or `fixme`). Otherwise every file in scope is read from disk, so narrow it via `ext`/`dir`/`file`. Mutually exclusive with `phrase=true`. |
| `substring`    | boolean | true    | Match within tokens (finds `IUserService` when searching `UserService`). Auto-disabled for regex/phrase. (CLI: `--exact` to disable) |
| `showLines`    | boolean | false   | Include matching source lines in results (CLI: `--show-lines`)                                       |
| `contextLines` | integer | 0       | Context lines before/after each match, requires `showLines` (CLI: `-C`)                              |
| `maxResults`   | integer | 50      | Page size (0 = all remaining)                                                                        |
| `offset`       | integer | 0       | Offset in the stable ranked file list; mutually exclusive with `continuationToken`                   |
| `continuationToken` | string | —    | Snapshot-bound token from `resultStatus.page` for the next page                                      |
| `excludeDir`   | array   | —       | Directory names to exclude                                                                           |
| `exclude`      | array   | —       | File path substrings to exclude                                                                      |
| `countOnly`    | boolean | false   | Return counts only — no file list (CLI: `-c/--count`)                                                |
| `filesOnly`    | boolean | false   | Paths only, no per-file detail (`grep -l`)                                                           |
| `invert`       | boolean | false   | Return files that do **not** match (`grep -L`). Implies `filesOnly`, requires a scope filter, and is mutually exclusive with `countOnly` |
| `autoBalance`  | boolean | true    | Trim dominant-term-only files in multi-term substring-OR and mixed-OR queries — see [auto-balance](#xray_grep-multi-term-auto-balance) |
| `maxOccurrencesPerTerm` | integer | 0 | Explicit auto-balance cap (0 = derive from the second-largest term)                          |

`file` and `exclude` compare literal, case-insensitive path substrings with
`\` and `/` treated alike, including mixed separators in relative or absolute
paths. Entries in `file` use OR semantics, not exact-path or glob matching:
`Target.cs` also selects `MyTarget.cs`. `excludeDir` still takes directory names.

### Response Fields

```json
// Request
{ "terms": ["HttpClient"], "maxResults": 3, "ext": ["cs"] }

// Response
{
  "files": [
    {
      "file": "Services/CustomHttpClient.cs",
      "score": 0.49,
      "matchingTokens": ["httpclient"],
      "termCounts": { "httpclient": 12 }
    },
    {
      "file": "Controllers/ApiController.cs",
      "score": 0.31,
      "matchingTokens": ["httpclient"],
      "termCounts": { "httpclient": 3 }
    }
  ],
  "summary": {
    "tool": "xray_grep",
    "totalFiles": 1082,
    "returned": 3,
    "searchTimeMs": 0.6,
    "responseTruncated": false
  }
}
```

When `showLines: true`:

```json
{
  "files": [
    {
      "file": "Services/CustomHttpClient.cs",
      "score": 0.49,
      "lineGroups": [
        {
          "startLine": 15,
          "lines": [
            "    private readonly HttpClient _client;",
            "    ",
            "    public CustomHttpClient(HttpClient client)"
          ],
          "matchIndices": [0, 2]
        }
      ]
    }
  ]
}
```

When `countOnly: true`, returns only summary with file/token counts (~46 tokens vs 265+ for full results).

When `responseTruncated: true` appears in the summary, narrow your query with `ext`, `dir`, `excludeDir`, `file`, or use `countOnly: true`.

### Summary Fields (grep-specific)

| Field | When present | Description |
|---|---|---|
| `dirAutoConverted` | `dir=` resolved to a file path | Human-readable note explaining that `dir=<file>` was auto-split into `dir=<parent>` + `file=<basename>`. Teaches the preferred `file='<name>'` pattern for next time. No error is raised — the query still runs |
| `totalFiles` | Always | Number of files that matched the query (before `maxResults` truncation) |
| `returned` | Always | Number of files actually returned in the `files` array |
| `searchTimeMs` | Always | Search duration in milliseconds |
| `responseTruncated` | Response exceeds size limit | `true` when the result set was truncated to fit the size budget — narrow the query |
| `literalPrefilter` | `lineRegex` mode, server started with `--metrics` | Diagnostic block for the literal-trigram prefilter. Always emits `used`, `candidateFiles`, `totalFiles`, `extractedFragments` (up to 5 required words; which of them must occur together is not shown). Without `--metrics`, use `execution.prefilterUsed`, `reason`, `candidateFiles` and `filesScanned`. Conditional fields: `reason` (when `used: false`), `shortCircuited` (when ratio guard tripped), `totalFilesAfterScope` and `candidateFilesAfterScope` (when any `dir`/`file`/`ext`/`exclude*` filter is set — see note below) |
| `perfHint` | Slow `lineRegex` over a large index | Actionable advice for slow scans. Two variants: prefilter-applied + still slow (per-line regex is the bottleneck), prefilter-attempted-but-discarded (cites `execution.reason`) |

### Token-regex expansion telemetry

Token-regex requests (`regex: true`, `substring: false`) keep the raw user patterns in `summary.termsSearched` and report bounded execution metadata in `summary.regexExpansion`.

`regexExpansion.schemaVersion=2` changes the meaning of existing counters and previews. Clients must inspect both `schemaVersion` and `accountingScope`:

| Schema | `accountingScope` | Counter and preview universe |
|---|---|---|
| absent or `1` | implicit global | Entire global token vocabulary |
| `2` | `none` | Empty execution universe; no vocabulary or postings were scanned |
| `2` | `globalVocabulary` | Entire global token vocabulary, matching v1 semantics |
| `2` | `resolvedFiles` | Unique tokens in the resolved execution file scope |

PR 5 emits `resolvedFiles` when the planner selects scoped file-token expansion. Do not infer a global matched-token total from v2 counters unless `accountingScope` is `globalVocabulary`; `globalMatchedTokenCountKnown=false` is explicit for scoped expansion.

For ordinary result entries, the numerator of `termsMatched` remains result semantics. Its denominator follows the selected execution universe: global matching tokens for `globalVocabulary`, scoped matching tokens for `resolvedFiles`. The denominator can therefore differ between forced global and scoped strategies when matching tokens exist only outside the resolved scope. This avoids a global vocabulary regex scan performed solely to reproduce legacy accounting; paths, occurrences, scores, ranking, and the `termsMatched` numerator remain strategy-independent.

The planner uses scoped expansion only for an authoritative, complete reverse map and a filtered scope whose summed token references are below the measured 50% global-vocabulary threshold. Unscoped/all, unavailable, rebuild-pending, inconsistent, and wider scopes retain `globalVocabulary` fallback. Criterion selected 50% after comparing 10%/25%/50% at 1k/10k/50k vocabularies with low/medium/hot sharing; this threshold is internal policy, not a response contract.

`tokensExamined` counts regex-match evaluations, so a request with multiple patterns can report approximately `patterns * scopeUniqueTokens` (or `patterns * globalUniqueTokens`). Use `scopeUniqueTokens` or `globalUniqueTokens` for token-universe cardinality; do not treat `tokensExamined` as the number of unique tokens.

A valid regex with an empty resolved scope compiles first and then returns through the normal result, invert, scope, coverage, and truncation pipeline:

```json
{
  "summary": {
    "termsSearched": [".*"],
    "regexExpansion": {
      "schemaVersion": 2,
      "strategy": "emptyScope",
      "strategyReason": "emptyResolvedScope",
      "accountingScope": "none",
      "patterns": 1,
      "tokensExamined": 0,
      "matchedTokenCount": 0,
      "postingListsVisited": 0,
      "postingsChecked": 0,
      "postingsInScope": 0,
      "timings": {
        "planMs": 0.001,
        "compileMs": 0.020,
        "universeBuildMs": 0.0,
        "scanCollectMs": 0.0,
        "sortDedupMs": 0.0,
        "expansionTotalMs": 0.002,
        "postingScoreMs": 0.0
      }
    }
  }
}
```

An invalid regex remains an error even when the resolved scope is empty. Compilation intentionally precedes the empty-scope decision.

For a non-empty request in the global path, `strategy` and `accountingScope` are both `globalVocabulary`; `tokensExamined`, `matchedTokenCount`, and the optional preview retain their v1 global meaning. `countOnly: true` omits `matchedTokenPreview` and `previewTruncated` in every strategy.

Timing boundaries are serial wall-clock durations:

| Timing | Includes |
|---|---|
| `compileMs` | Construction of all `regex::Regex` values |
| `planMs` | Strategy selection only |
| `universeBuildMs` | Token-universe construction; zero for empty/global paths |
| `scanCollectMs` | Regex matching and conditional cloning of matching token strings |
| `sortDedupMs` | Deterministic MCP sort and dedup |
| `expansionTotalMs` | Planning through finalized expansion; excludes compile and posting score |
| `postingScoreMs` | The complete token posting scorer |

`expansionTotalMs` is at least the sum of plan, universe-build, scan/collect, and sort/dedup phases apart from normal timer precision. `searchTimeMs` additionally includes scope resolution, coverage, result finalization, result sorting, and response preparation.


### `literalPrefilter` scope-aware vs. global counters

`candidateFiles` and `totalFiles` always describe the **indexed corpus pre-scope**: the trigram-prefilter computes its candidate set against the entire content index, then `passes_file_filters` (which honours `dir` / `file` / `ext` / `excludeDir` / `exclude`) is applied per file inside the scan loop. As a result, a `dir`-scoped query and its unscoped sibling will normally report **identical** `candidateFiles` and `totalFiles` even though the scoped query touches far fewer files. The exception is a small scope with very common words such as `get`: looking them up would take longer than reading the files, so the prefilter ignores those words. `candidateFiles` is then larger than for the unscoped query, or `used` is `false`.

When any scope filter is set, `summary.literalPrefilter` additionally emits:

- `totalFilesAfterScope` — number of indexed files that survive the scope filters (without considering the prefilter).
- `candidateFilesAfterScope` — intersection of the prefilter candidate set with `totalFilesAfterScope`. Omitted when the prefilter did not produce a candidate set (`used: false`, e.g. ratio-guard short-circuit).

Use the `*AfterScope` pair to judge per-query selectivity (“did the prefilter help *for the files I actually care about?*”). Use the global pair to gauge selectivity of the literal extraction across the whole corpus.

---

## `xray_callers` — Call Tree

Traces who calls a method (or what a method calls) and builds a hierarchical call tree. Combines the content index (grep) with the definition index (AST) to determine which method/class contains each call site. Replaces 7+ sequential `xray_grep` + `read_file` calls with a single request. Supports C#, TypeScript/TSX, and SQL (call sites from stored procedure bodies: EXEC, FROM, JOIN, INSERT, UPDATE, DELETE). For SQL, the `class` parameter maps to schema name (e.g., `class="dbo"`).

TypeScript uses lexical binding identities rather than repository-wide name matching. Local and same-file callables produce exact edges. Dynamic callable parameters, unresolved or reassigned locals, and unknown globals remain partial with `dynamic_callable_parameter`, `unresolved_local_binding`, or `unknown_global` in `summary.unresolvedCallReasons`. Upward traversal attributes synthetic local callables to their owning class. If a TypeScript root lookup, with or without `class`, matches multiple exported or class-owned roots, traversal stops with `rootResolution.reason="ambiguous_typescript_root"` and bounded candidate locations instead of choosing one arbitrarily. `ambiguityPolicy="legacy"` explicitly restores historical fan-out for those roots in single and batch UP/DOWN queries, while marking the result partial and unsafe for exact semantics. It never guesses an imported target. Mixed-language names do not elect a TypeScript root unless the query is limited to `ts`/`tsx`.

Named imports (including aliases), default imports, and static namespace member calls resolve to the original callable in both directions. Relative paths probe a `.ts` file, a `.tsx` file, and then `index.ts`/`index.tsx`. A trailing `/` or a final `.` or `..` segment restricts the search to the directory index. Explicit `.ts`/`.tsx` paths are literal and `.js`/`.jsx` specifiers can refer to TypeScript sources. Bare paths use the nearest indexed `tsconfig.json` or `jsconfig.json` (`tsconfig.json` wins in the same directory). Exact `paths` mappings precede wildcard mappings; the most specific prefix wins, with a longer suffix as a tie-breaker. Targets in the matched mapping are tried in order, relative to `baseUrl` or the config directory when `baseUrl` is absent. `baseUrl` alone is tried only when no mapping matches. Resolution considers indexed workspace sources only, not ignored or excluded files. If a higher-priority target would leave the workspace, Xray reports `typescript_module_outside_workspace` instead of trying a lower-priority target. Configs are read as JSON with comments and trailing commas; Xray does not execute configs, follow `extends`, or infer package exports or runtime loader aliases.

Named re-exports take precedence over star re-exports; stars exclude `default`. A cycle does not hide a reachable unique declaration, and two paths to one declaration do not create an ambiguity. Distinct value exports are ambiguous even if only one is callable. Type-only bindings never create value edges, but a type declaration sharing a name with a callable value does not prevent an exact edge to that value. A missing, unsupported or ambiguous binding leaves verified edges intact and marks `resultStatus` partial and unsafe for exact or exhaustive claims. `typescriptModuleDiagnostics` (per method in batch responses) contains bounded `items`, `total`, and `truncated`. Each item identifies the call-site `file` and `line`, `module`, and `importedName`, with a `resolution` object containing `status`, a typed `reason`, and workspace-relative candidate paths with counts and a truncation flag.

Upward diagnostics cover eligible imports matching an unscoped TypeScript query. For a class query, an imported class can make an unverified static call partial for the receiver class or a possible declaring base matched by a direct, unambiguous indexed base name. A resolved value of unknown type can make a compatible instance-member query partial, not a static query. An unresolved import requires separate class evidence, such as the imported name; a local alias or member name alone is not enough. These diagnostics do not create edges, infer inheritance, or affect C#-only and exact C# queries. Downward diagnostics cover traversed calls. Old definition caches rebuild automatically to record module facts; a watched workspace refreshes these facts when a source, barrel, or project config changes.

To preserve those exact identities, `xray_definitions` intentionally exposes nested and module-private TypeScript callables as `kind="function"` with `modifiers: ["local"]`. Exported callable variables and class arrow properties retain `kind="variable"` / `kind="field"` and carry a `callable` modifier. These entries retain owning-class context when applicable, use AST-derived signatures, participate in normal definition counts, and are not hidden by default.

TypeScript member signatures preserve a declared `?` after the member name and
include `"optional"` in `modifiers`. Displayed parameter lists retain their `?`
markers. `optionalParameters` lists the zero-based positions of parameters
with that marker (omitted if none), including on callable fields whose
signatures display only the field name or type. Both fields are available in
regular and `containsLine` results. A type that includes `null` or `undefined`
does not make the declaration optional; existing modifiers such as `readonly`
are preserved. The current definition cache (v24) rejects older caches. Restart a server
with definitions enabled to rebuild, or run `xray_reindex_definitions`.

TypeScript method signatures are `method` definitions (class constructor
signatures are `constructor` definitions). Each declaration stays in the
definition list and can be found via `containsLine`. Declaration rows have
`declarationOnly: true`; linked overloads also have an `implementation` with
`line` and `lines` in the same file. Linked methods use the same `name` whether
spelled as an identifier or a quoted name without escapes; `signature` retains
the source spelling. Declaration-only APIs, such as those in
`.d.ts`, have no implementation location. When one owner has several
signatures without an implementation, caller queries use the first signature
as the shared graph target without assigning it a body. Caller queries use the implementation
as the body of a linked overload group. They reject calls proven incompatible
with every declared overload using arity and known primitive types; unresolved
types and spreads are not checked by a TypeScript type checker. Constructor
overload traversal supports `new` with a lexically bound class in the same file.

TypeScript member calls also report `unverified_typescript_member_target` when an otherwise eligible indexed target is rejected because receiver identity is missing or its owner cannot be associated with an indexed class/interface. This reports candidate uncertainty, not a proven missing edge: no name-only edges are invented. Recognized built-ins, proven indexed-owner mismatches, incompatible targets, and absent candidate names do not add this reason. Even zero-node results become partial with `complete=false`, `safeForExhaustiveClaims=false`, and `totalKnown=false` when relevant evidence remains. Upward evidence respects the requested target/class and explicit caller scope, including calls in files without a lexical class reference; downward evidence respects target file/extension/exclusion/production scope. Counts deduplicate by caller and indexed parser-call ordinal within each traversed graph, not by line or candidate, and propagate through recursion. Batch totals sum the individual method graphs. Calls on the same line with different argument evidence can remain distinct.

Module-private roots are excluded from upward exact root election because the same private name may exist in many files; upward queries aggregate only parser-resolved same-file/private callers. Downward queries elect a unique private root, or return `ambiguous_typescript_root` when several private roots share the name.

Common ambient globals such as `setTimeout`, test-runner functions, and `require` are intentionally reported as `unknown_global` until a later resolver can prove their targets. Code that invokes them therefore produces an honest partial/non-exhaustive status in either direction rather than a guessed edge.

Angular `@Component` metadata is parsed from the TypeScript AST. Static inline and in-workspace external templates share one tokenizer and one component graph; persisted `template_owners` records external ownership for lifecycle work, while `template_parents` powers direct reverse lookup. For single-method queries, template navigation accepts class names and selectors, reports the chosen precedence in `query.templateRootInterpretation`, and applies `productionOnly`, `excludeDir`, `excludeFile`, and `ext` before root ambiguity and recursive traversal. Multiple in-scope class or downward-selector roots return `ambiguous_template_root`; fully filtered roots report `template_root_out_of_scope` unless the same text resolves as a selector, in which case `templateRootInterpretation="selector"` reports the fallback. Explicit `ambiguityPolicy="legacy"` preserves root fan-out and sets `summary.legacyAmbiguousRootFanOut=true`. Duplicate child selectors return `ambiguous_template_selector` candidates without choosing a class. Dynamic or missing selector/template states, unavailable external templates, plus temporarily unavailable records during incremental reconciliation, appear in `summary.templateResolutionReasons` and make `resultStatus` partial and unsafe for exhaustive claims.

Upward Angular queries also list the component's non-template roots after its template parents: typed `Routes` / `Route[]` entries (`component`, `loadComponent`, `children`), `provideRouter`, `RouterModule.forRoot` / `forChild`, `bootstrapApplication`, `@NgModule` `bootstrap`, and custom elements in HTML pages that no component owns. Each root node has `nodeKind` (`angular_route_root`, `angular_bootstrap_root` or `angular_host_element`), `evidenceKind` (`route_component`, `route_load_component`, `bootstrap_application`, `ngmodule_bootstrap` or `host_markup`), `source { path, line }` and `target { modulePath, class }`. Targets bind to the exact component class through imports, `tsconfig` paths and lazy `import()` results, so a same-named class elsewhere is never substituted; scope filters apply to the root sources before ambiguity. When several in-scope components share the component's selector, unowned host elements report `angular_host_selector_ambiguous` instead of guessing a host owner; a selector query matching several in-scope components that have roots reports `angular_selector_component_ambiguous` instead of listing them. Dynamic or unresolvable references report `angular_dynamic_route_component`, `angular_route_component_unresolved`, `angular_dynamic_bootstrap_component` or `angular_bootstrap_component_unresolved` and make the result partial; this includes a route object whose `component`, `loadComponent` or `children`, or an `@NgModule` whose `bootstrap`, may be replaced by a later spread or by a computed key, method or accessor name that is not a known string, and a route or `@NgModule` that has such an override but no explicit component or `bootstrap`. Only the last binding of a repeated key counts; a computed string-literal key counts as that key. Indexed host markup over the 4 MiB scanner limit reports `angular_host_markup_unavailable`. Untyped or spread route arrays, complex selectors and namespace-member components are not modeled.

Host pages are scanned only when `--ext` includes `html` or `htm` together with `ts` or `tsx`, for example `--ext ts,html`. They then count as definition index files in `xray_info`, without adding definitions, and existing caches rebuild once because the definition cache key changes. Without them, upward template results include `summary.angularHostMarkupIndexed: false`: pages were not scanned, which does not mean the component has no host, and the result is not made partial for that reason.

```json
// Find all callers of ExecuteQueryAsync, 5 levels deep, excluding tests
{
  "method": ["ExecuteQueryAsync"],
  "direction": "up",
  "depth": 5,
  "excludeDir": ["\\test\\", "\\Mock\\"]
}

// Result: hierarchical call tree
{
  "callTree": [
    {
      "method": "RunQueryAsync",
      "class": "QueryService",
      "file": "QueryService.cs",
      "line": 386,
      "callers": [
        {
          "method": "HandleRequestAsync",
          "class": "QueryController",
          "line": 154,
          "callers": [
            { "method": "ProcessBatchAsync", "class": "BatchProcessor", "line": 275 }
          ]
        }
      ]
    },
    { "method": "ExecuteQueryAsync", "class": "QueryProxy", "file": "QueryProxy.cs", "line": 74 }
  ],
  "summary": { "totalNodes": 19, "searchTimeMs": 0.13, "truncated": false }
}
```

For an exact C# or TypeScript callable, first read `symbolId` from `xray_definitions` or an ambiguity candidate, then reuse it as the root:

```json
{
  "targets": [{ "symbolId": "cs:v1:542d9ed0fc8dac26cf66119daaabf146508c9506ef2e87350f2bc4bc3eac4e77" }],
  "direction": "down",
  "depth": 3
}
```

TypeScript IDs use the declaring module, not its import alias or barrel path. They
are stable across line moves, trivia, and unrelated edits. Distinguishable overload
declarations have separate IDs; declarations that cannot be distinguished without
source positions do not get an ID. A downward query can follow a shared implementation;
an upward query includes an overload's callers only when the indexed invocation
evidence distinguishes it. Incomplete evidence leaves the result partial.
Calls through the declared receiver can be exact; possible interface or base-class
dispatch without enough evidence is reported as `typescript_unverified_dispatch`,
not as a confirmed caller of the selected declaration.

TypeScript target errors include `invalid_symbol_id`, `unsupported_symbol_id_version`,
`stale_symbol_id`, or `symbol_id_out_of_scope`. Refresh the definition index if
needed and run `xray_definitions` again for a stale ID; adjust the query filters
for an out-of-scope target. Definition index v23 caches rebuild automatically.

Legacy `method + class` discovery remains supported. When it matches multiple C# symbols, the default response contains `rootResolution.status="ambiguous"`, bounded candidates, and an empty exact traversal.

### Parameters

| Parameter            | Description                                                                                                                                         |
| -------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| `method` (one of)   | Method name to trace, as an array of strings. Multi-element array enables legacy multi-method batch mode. Mutually exclusive with `targets`. |
| `targets` (one of)  | Exact root selector: `[{"symbolId":"cs:v1:<64 lowercase hex>"}]` or `[{"symbolId":"ts:v1:<64 lowercase hex>"}]`. One target is supported; mutually exclusive with `method` and `class`. |
| `class`              | Scope to a specific class. DI-aware: `class: "UserService"` also finds callers using `IUserService`. Works for both `"up"` and `"down"` directions. See [DI Support](di-support.md) for the full list of resolved patterns and supported containers. |
| `direction`          | `"up"` = find callers (default), `"down"` = find callees                                                                                            |
| `depth`              | Max recursion depth (default: 3, max: 10)                                                                                                           |
| `maxCallersPerLevel` | Max caller/callee nodes emitted per tree level (default: 10). Prevents explosion.                                                                   |
| `maxResults`        | Top-level roots per single-method page, or methods per batch page (default: 0, all remaining).                                                     |
| `offset`            | Top-level root or input-method offset; mutually exclusive with `continuationToken`.                                                            |
| `continuationToken` | Snapshot-bound token from `resultStatus.page` for the next page.                                                                              |
| `maxTotalNodes`      | Max total nodes emitted in the tree (default: 200). Caps output size.                                                                                |
| `excludeDir`         | Directory substrings to exclude, e.g. `["\\test\\", "\\Mock\\"]`                                                                                    |
| `excludeFile`        | File path substrings to exclude                                                                                                                     |
| `resolveInterfaces`  | Auto-resolve interface → implementation (default: true)                                                                                             |
| `ambiguityPolicy`    | C# and TypeScript root ambiguity behavior: `"report"` (default) returns candidates without traversing ambiguous roots; `"legacy"` preserves historical fan-out and marks the result partial and unsafe for exact semantics. |
| `ext`                | array&lt;string&gt; — file extension filter (default: server's `--ext`). **BREAKING 2026-04-25:** array required                                                                                                   |
| `includeBody`        | Include source code body of each method in the call tree (default: false). Also adds `rootMethod` with the target method's body                     |
| `includeDocComments` | Expand body upward to include doc-comments above definitions. Implies `includeBody=true`. Adds `docCommentLines` field (default: false)             |
| `maxBodyLines`       | Max source lines per method when `includeBody=true` (default: 30, 0=unlimited)                                                                      |
| `maxTotalBodyLines`  | Max total body lines across all methods in the tree (default: 300, 0=unlimited)                                                                      |
| `impactAnalysis`     | When `true` with `direction=up`, identifies test methods covering the target. Returns `testsCovering` array with full file path, `depth`, and `callChain`. Test nodes marked `isTest: true`. Recursion stops at tests. Tests detected via C# `[Test]`/`[Fact]`/`[Theory]`/`[TestMethod]`, Rust `#[test]`, TS `*.spec.ts`/`*.test.ts` files. (default: false) |
| `productionOnly`     | When `true`, excludes test files and test methods from the caller/callee tree and sets `resultStatus.scope.productionOnly=true` (default: false)   |
| `includeGrepReferences` | Add `grepReferences[]` — files that contain the method name as text but are absent from the call tree. Catches delegate usage, method groups, reflection. Skipped for method names shorter than 4 characters. (default: false) |
| `bodyLineStart`      | Clip the `rootMethod` body to start at this absolute file line (1-based). Affects `rootMethod` only, not caller bodies                             |
| `bodyLineEnd`        | Clip the `rootMethod` body to end at this absolute file line (1-based). Use together with `bodyLineStart`                                          |

`excludeFile` accepts literal, case-insensitive substrings with either `\` or
`/`, including mixed separators in relative or absolute paths. This applies to
both single-method and batch requests.

### Rust macros and call-graph completeness

Rust UP and DOWN queries use parser-emitted call-site evidence; a name inside a
comment, string, variable, or `stringify!` payload is not a call edge. Recognized
expression macros and Tokio `select!`, `join!`, and `try_join!` expose explicit
calls, including nested async handlers, with original file line numbers. Macro
expansion and arbitrary macro DSLs are not resolved.

Unknown macros or unsupported payloads report `unexpanded_rust_macro`; bounded
analysis reports `rust_call_analysis_limit`. Nested callable bodies that are not
indexed separately report `unindexed_rust_nested_callable` rather than being
attributed to their enclosing function. Affected single and batch queries
return `status: "partial"`, `complete: false`, `totalKnown: false`, and
`safeForExhaustiveClaims: false`, even when no edges were found. DOWN reports gaps
in the traversed graph. UP also checks eligible indexed Rust callers, even when
the target has no indexed definition, including callers that lack
text postings for the target, since a macro may generate an unspelled call;
`unresolvedCallSitesScope: "eligibleRustCallersAndTraversedGraph"` identifies
that wider evidence scope. Extension/file exclusions and `productionOnly` apply
to those callers. Reconnect after upgrading so old definition indexes rebuild.

### Impact analysis

Find which tests cover a method — one call replaces manual multi-step investigation.

```json
// Request
{
  "method": ["SaveOrder"],
  "class": "OrderService",
  "direction": "up",
  "depth": 5,
  "impactAnalysis": true
}

// Response
{
  "callTree": [
    {
      "method": "ProcessCheckout",
      "class": "CheckoutController",
      "callers": [
        {
          "method": "TestCheckout_SavesOrder",
          "class": "CheckoutTests",
          "file": "CheckoutTests.cs",
          "isTest": true
        }
      ]
    }
  ],
  "testsCovering": [
    {
      "method": "TestCheckout_SavesOrder",
      "class": "CheckoutTests",
      "file": "test/CheckoutTests.cs",
      "depth": 2,
      "callChain": ["SaveOrder", "ProcessCheckout", "TestCheckout_SavesOrder"]
    }
  ],
  "summary": { "totalNodes": 3, "testsFound": 1, "searchTimeMs": 0.15 }
}
```

`callChain` shows the method-by-method path from target to test. Short chain (depth 1-2) = direct test. Long chain (depth 4+) = transitive via helpers — may be less relevant.

### Response fields with `includeBody`

When `includeBody: true`, each node in the call tree includes source code:

```json
{
  "callTree": [
    {
      "method": "RunQueryAsync",
      "class": "QueryService",
      "file": "QueryService.cs",
      "line": 386,
      "body": [
        "public async Task<Result> RunQueryAsync(string sql)",
        "{",
        "    return await ExecuteQueryAsync(sql);",
        "}"
      ],
      "bodyStartLine": 386,
      "bodyTruncated": false,
      "callers": []
    }
  ],
  "rootMethod": {
    "name": "ExecuteQueryAsync",
    "class": "QueryService",
    "file": "QueryService.cs",
    "lines": "400-420",
    "body": ["public async Task<Result> ExecuteQueryAsync(string sql)", "{", "    ..."],
    "bodyStartLine": 400,
    "bodyTruncated": false
  },
  "summary": { "totalNodes": 1, "searchTimeMs": 0.2 }
}
```

| Response field    | When present                                    | Description                                          |
| ----------------- | ----------------------------------------------- | ---------------------------------------------------- |
| `body`            | `includeBody=true` and body budget not exceeded  | Array of source lines for the method                 |
| `bodyStartLine`   | `includeBody=true` and body budget not exceeded  | 1-based line number of the first body line            |
| `bodyTruncated`   | Body exceeds `maxBodyLines`                      | `true` when body was cut short                       |
| `bodyOmitted`     | Global `maxTotalBodyLines` budget exceeded        | `true` — body skipped entirely for this node         |
| `bodyWarning`     | Body omitted                                     | Human-readable reason for omission                   |
| `docCommentLines` | `includeDocComments=true` and doc-comment found   | Number of lines that are doc-comments (before method declaration) |
| `rootMethod`      | `includeBody=true`                               | Top-level object with the searched method's own body |
| `callSite`        | Always (caller nodes)                            | Line number of the first call site                   |
| `callSites`       | >1 call sites in same caller                     | Array of all call site line numbers (e.g., `[273, 475, 486]`). Only present when a method is called multiple times within the same caller method. `callSite` is always the first element. |

### Multi-method batch

Query multiple methods in a single call to reduce MCP round trips. Each method gets its own independent call tree with its own `maxTotalNodes` budget. `maxTotalBodyLines` is shared across all methods.

```json
// Request: trace callers of 3 methods at once
{
  "method": ["GetUser", "SaveOrder", "ValidateInput"],
  "class": "OrderService",
  "direction": "up",
  "depth": 2
}

// Response: results array with per-method trees
{
  "results": [
    {
      "method": "GetUser",
      "callTree": [...],
      "nodesInTree": 5
    },
    {
      "method": "SaveOrder",
      "callTree": [...],
      "nodesInTree": 12
    },
    {
      "method": "ValidateInput",
      "callTree": [...],
      "nodesInTree": 3
    }
  ],
  "query": {
    "methods": ["GetUser", "SaveOrder", "ValidateInput"],
    "class": "OrderService",
    "direction": "up",
    "depth": 2
  },
  "summary": {
    "totalMethods": 3,
    "totalNodes": 20,
    "searchTimeMs": 0.45
  }
}
```

**Budget behavior:**
- `maxTotalNodes` — per-method (each gets full budget independently)
- `maxTotalBodyLines` — shared across all methods
- Response size auto-scales: `max(base, 32KB × N methods)`, capped at 128KB

Definitions, ranked grep files, top-level call-tree roots, and multi-method results are recoverable pages. `resultStatus.page` reports `unit`, `offset`, `returned`, `total`, `totalKnown`, `workspaceGeneration`, `indexEpoch`, `queryFingerprint`, `nextOffset`, and `continuationToken`. The token is bound to the normalized query and content/definition index epoch; watcher edits and reindex operations invalidate stale tokens. Byte fitting keeps complete structural entries after optional body stripping and advances by the number actually returned. If one complete item cannot fit, the tool returns `single_item_exceeds_response_budget` with `isError=true` and does not advance the offset.

Use `xray_help(tool="xray_definitions")` or `xray_help(tool="xray_callers")` for the pagination loop. Keep non-pagination arguments unchanged, pass the returned `continuationToken` without `offset`, and stop when the token is absent.

If one single-method caller root is too large even after body stripping, the response switches to `resultStatus.page.unit="callTreeNodes"`. Each `callTreeNodes` record contains `nodeId`, `parentNodeId`, `relation`, `ordinal`, and `node` (the original node without child arrays). Reconstruct the tree by attaching each record to `parentNodeId` under `relation` in `ordinal` order. Continue with the same token loop; after the subtree finishes, the cursor advances to the next top-level root automatically. Node pages are graph-only: bulky auxiliary fields such as `rootMethod`, `testsCovering`, and `grepReferences` are omitted and listed in `summary.nodePageOmittedFields`. Oversized multi-method batch entries still return the bounded single-item error; page those methods individually when subtree continuation is required.

For callers, `page.total` describes the root universe admitted by `maxCallersPerLevel` and `maxTotalNodes`, not an uncapped workspace total. When protective limits omit candidates, or handler-level paging skips traversal of roots or methods, `resultStatus.totalKnown=false` and `page.totalKnown=false`; node totals are lower bounds. A byte-fitted prefix can retain exact node totals because fitting runs after full traversal. With `impactAnalysis=true`, `testsCovering` is page-scoped when traversal was skipped and reason `impact_analysis_page_scoped` is reported.

Definitions reject `offset` and `continuationToken` with `audit=true` or `containsLine`. Broad-query `autoSummary` responses provide `resultStatus.page.nextArgs` for the first record page. Supplying `offset=0` explicitly also opts into individual definition pages; omit both pagination fields to preserve automatic summaries.

When `maxTotalNodes` or `maxCallersPerLevel` omits an otherwise eligible node, `resultStatus` reports `status="partial"`, `complete=false`, `totalKnown=false`, and `safeForExhaustiveClaims=false`. `shown.nodes` is exact; `total.nodes` and `omitted.nodes` are lower bounds because traversal stops at the protective cap. Filling a cap exactly without finding another eligible node remains complete.

`complete` and `safeForExhaustiveClaims` are independent. With `includeGrepReferences=true`, an in-scope definition-indexed code reference outside the AST graph adds reason `grep_references_outside_call_graph` and sets `safeForExhaustiveClaims=false`, even when traversal is complete. Excluded and text-only references stay advisory; test references do too when `productionOnly=true`.

For C# methods and constructors, a direct call such as `client.Send()` can use the
declared field type from another indexed part of the same namespace-qualified
`partial class`. This lookup covers top-level, non-generic classes without primary
constructors, not file-local types or chained receivers. Conflicting or unknown field types
or a possible local binding of an otherwise unresolved receiver produce
`unverified_csharp_partial_field` and `safeForExhaustiveClaims=false` rather than a
guessed edge. Use `includeGrepReferences=true` or `xray_grep` to check for other
references. The server rebuilds older definition indexes on upgrade (format 20).

For C# member-access and constructor call nodes, `receiverType` preserves the canonical constructed type when known, including namespace qualification and generic arguments (for example, `Demo.Result<System.Int32>`).

**Backward compatibility:** Single-method calls (no comma) return the existing format with `callTree` at the top level. Multi-method calls return `results` array.

### Limitations

- **C# resolution is conservative, not compiler-complete.** Exact local syntax evidence is used when available; unsupported conversions, dynamic dispatch, project-wide aliases, and unresolved receiver chains return ambiguity or no exact edge rather than selecting an arbitrary overload.
- **Unknown C# arguments.** For `s.Send(e.Note, 1)`, if the type of `e.Note` is unknown, `Send(Text, int)` and `Send(Note, long)` on the same type are both candidates. The exact `int` match cannot settle which first parameter fits. The call is ambiguous in both directions and is not traversed. If both overloads take `Text` first, the exact `int` match still wins. This comparison also applies to extension methods with the same `this` type. It does not compare overloads across an inheritance chain or model runtime binding for `dynamic` arguments; in those cases an apparent exact match can still hide a possible target.
- **C# argument conversions.** When no method accepts the exact argument types, `xray_callers` also considers methods that accept them after a conversion, for example `Log(object value)` for `Log("text")`. A single possible method of the receiver's class is reported as resolved, even when the index does not show the conversion (such as a base type from a NuGet package). Several possible overloads are reported as ambiguous: C# rules for the better conversion are not applied, so `M(1)` with `M(long)` and `M(object)` returns both. Methods inherited from a base class are also reported as ambiguous, and so is any method when the receiver type is unknown, as in `Find().Log("text")`, unless the receiver has the name of the class, as in `app.Logger.Log("text")`. The same applies to `Name.Log("text")` when `Name` can be both a class and a member of the caller, or when `Log` is not static and the index shows no member called `Name`. Methods that the caller cannot access are skipped. Conversions between different predefined types that C# does not allow, such as `string` to `int` or `double` to `int`, are rejected. An `int` argument is accepted for `byte` and other smaller types, because the index does not show whether it is a constant. A receiver whose type is known but not indexed gives no candidates.

- **C# receiver names.** An exact argument match alone does not confirm a call to `Config.Target(string)`. Xray rules it out for `int.Target("1")`. For an unproven name such as `Console` or `Ns.Log`, it keeps possible targets as ambiguous, even if only one remains. A name may refer to a field, property or `using` alias. Xray does not bind aliases or follow ambiguous calls. A receiver written as `global::Config` may also remain ambiguous because the index does not retain that qualifier.

- **Candidates of ambiguous C# calls.** An ambiguous call is a node with `nodeKind` `ambiguousCall` (`direction=down`) or `ambiguousCaller` (`direction=up`). `resolution.candidates` lists at most 10 methods. The nearest to the caller come first: the same file, then files that share the longest directory path with it, then by path and line. The order does not depend on how the index was built. `resolution.totalCandidates` is the number of all candidates, and `resolution.candidatesTruncated` is `true` when some are not listed. With `direction=up`, the method you searched for can be among those not listed.

- **C# extension calls.** `text.Target()` resolves to an extension method when the receiver type fits its `this` parameter and no indexed instance method applies. Downward queries use the nearest applicable enclosing namespace or source import scope (`using` and `global using`) before ranking overloads. Equally applicable candidates in that scope remain ambiguous. Cross-file global imports are scoped using the nearest unambiguous `.csproj`, or the loose source files in a workspace without a project boundary. Xray does not evaluate MSBuild or conditional imports. When it cannot establish an applicable source scope, it keeps the previous candidates rather than excluding methods that may be visible through implicit SDK imports or project-level `<Using>` items. Class-filtered upward queries still recognize a first parameter with an attribute or a line break before `this`.

  A call can also remain ambiguous when a `using static` target is relative to an enclosing namespace, a non-public extension's cross-project accessibility is unknown, the receiver's base type is not indexed, the `this` type parameter has constraints, or the index cannot prove an argument conversion. When the receiver type is unknown, as in `item.Name.Target()` or `"x".Target()`, only the name and the arguments are checked. Instance methods of types outside the index, such as .NET or NuGet types, can take precedence in compiled code. Calls on `dynamic` values and methods in C# 14 `extension` blocks are not resolved this way. The current C# grammar parses an extension block as a constructor containing a local function; support depends on the grammar work tracked in [#525](https://github.com/pustynsky/xray/issues/525). Older definition indexes rebuild automatically on upgrade; use `xray_reindex_definitions` to rebuild the current workspace's definition index manually.

- **Interface vs concrete class name:** when searching for callers, always use the **interface name** (e.g., `class: "IUserService"`) rather than the concrete class name (e.g., `class: "UserService"`). Calls through DI use the interface type as the receiver. Searching with the concrete class returns 0 callers if all call sites use the interface. Alternatively, set `resolveInterfaces: true` to auto-resolve implementations.

- **Local variable calls — partially tracked.** The C#/TS analysers do infer the type of a local for explicit annotations (`IFoo x = ...`), `new` expressions (`var x = new FooImpl()`), casts (`var x = (IFoo)expr`), `as` expressions (`var x = expr as IFoo`), same-class method return types (`var x = SameClassMethod()`), `await Task<T>` unwrap (`var x = await GetAsync()`), and pattern matching (`if (obj is FooImpl named)`). Cross-class method return types and service-locator chains (`sp.GetRequiredService<IFoo>().X()`, `scope.Resolve<IFoo>().X()`, `factory.Create().X()`) are **not** resolved. DI-injected fields, C# and TypeScript typed parameters (including null/optional chaining), `this`/`base` calls, direct receivers, and ternary/nullish-coalescing receivers whose branches resolve to the same type are fully supported. See [DI Support](di-support.md) for the full matrix.

---

## `xray_definitions` — Code Definitions

Search code definitions: classes, methods, interfaces, enums, functions, type aliases, stored procedures. Supports C#, TypeScript/TSX, and Rust via tree-sitter grammars; SQL via regex parser. Requires `--definitions`.

Results are **relevance-ranked** when a `name` filter is active (non-regex): exact matches first, then prefix matches, then substring matches. Within the same match tier, type-level definitions (classes, interfaces, enums) sort before members (methods, properties), and shorter names before longer. See [Architecture — Relevance Ranking](architecture.md#relevance-ranking) for details.

### Parameters

| Parameter           | Type    | Default | Description                                                                              |
| ------------------- | ------- | ------- | ---------------------------------------------------------------------------------------- |
| `name`              | array&lt;string&gt;  | —       | Non-regex entries combine as OR, not file/name pairs. Page/body budgets are shared; results are ranked, not input-ordered. **BREAKING 2026-04-25:** array required |
| `kind`              | array&lt;string&gt;  | —       | Filter by definition kind. Multi-element array for multi-kind OR (e.g., `["class", "interface", "enum"]`). Valid: class, interface, method, property, field, enum, struct, record, constructor, delegate, event, enumMember, function, typeAlias, variable, storedProcedure, table, view, sqlFunction, userDefinedType, column, sqlIndex, xmlElement. **BREAKING 2026-04-25:** array required |
| `attribute`         | string  | —       | Filter by C# attribute or TypeScript decorator                                           |
| `baseType`          | string  | —       | Exact outer base-type/interface name, case-insensitive. `IAccessTable` matches `IAccessTable<Model>` and `Contracts.IAccessTable<Model>`, not `Wrapper<IAccessTable<Model>>` or `IAccessTableFactory`. Qualified queries match the written qualification; explicit generic arguments must match |
| `baseTypeTransitive`| boolean | false   | With `baseType`, traverses outer base-type names transitively (BFS, max depth 10). Generic arguments do not create inheritance edges. Descendant lookup is name-only, without namespace resolution or generic substitution |
| `file`              | array&lt;string&gt;  | —       | Filter by file path. Directories resolving under the canonical index root use boundary matching; aliases, unresolved paths, and other terms use substring matching. Multi-element array for OR. **BREAKING 2026-04-25:** array required |
| `parent`            | array&lt;string&gt;  | —       | Filter by parent class name. Multi-element array for OR. **BREAKING 2026-04-25:** array required |
| `containsLine`      | integer | —       | Select by line using one resolved file path; a basename may match several files. Ignores `name`. For index-backed definitions, kind/parent still filter and only the innermost gets a body |
| `regex`             | boolean | false   | Use one pattern with alternation; an array of regex names is not OR                      |
| `exactNameOnly`     | boolean | false   | Case-insensitive exact names, not unique overload identity; verify file/signature/range   |
| `maxResults`        | integer | 100     | Page size (0 = all remaining)                                                            |
| `offset`            | integer | 0       | Offset in the stable sorted definitions list; mutually exclusive with `continuationToken` |
| `continuationToken` | string  | —       | Snapshot-bound token from `resultStatus.page` for the next page                           |
| `excludeDir`        | array   | —       | Exclude directories                                                                      |
| `includeBody`       | boolean | false   | Include source code body inline                                                          |
| `includeDocComments`| boolean | false   | Expand body upward to include `///` (C#/Rust) or `/** */` (TypeScript) doc-comments. Implies `includeBody=true`. Adds `docCommentLines` field |
| `maxBodyLines`      | integer | 100     | Per-definition line cap; 0 disables only this cap, not shared line or byte budgets        |
| `maxTotalBodyLines` | integer | 500     | Shared body-line cap; 0 disables only this cap, not response byte budgets                  |
| `audit`             | boolean | false   | Return index coverage report instead of search results                                   |
| `auditMinBytes`     | integer | 500     | Min file size to flag as suspicious in audit mode                                        |
| `crossValidate`     | boolean | false   | With `audit=true`, compares definition index files against file-list index to find coverage gaps |
| `includeCodeStats`  | boolean | false   | Include complexity metrics (`codeStats` object) for methods/functions/constructors        |
| `sortBy`            | string  | —       | Sort by metric descending. Values: `cyclomaticComplexity`, `cognitiveComplexity`, `maxNestingDepth`, `paramCount`, `returnCount`, `callCount`, `lambdaCount`, `lines`. Auto-enables `includeCodeStats` |
| `minComplexity`     | integer | —       | Filter: min cyclomatic complexity. Auto-enables `includeCodeStats`                       |
| `minCognitive`      | integer | —       | Filter: min cognitive complexity. Auto-enables `includeCodeStats`                        |
| `minNesting`        | integer | —       | Filter: min nesting depth. Auto-enables `includeCodeStats`                               |
| `minParams`         | integer | —       | Filter: min parameter count. Auto-enables `includeCodeStats`                             |
| `minReturns`        | integer | —       | Filter: min return/throw count. Auto-enables `includeCodeStats`                          |
| `minCalls`          | integer | —       | Filter: min call count (fan-out). Auto-enables `includeCodeStats`                         |
| `paramCount`        | integer | —       | Filter: exact declared parameter count (`0..=254`) for C#/TypeScript/TSX/Rust callables. Auto-enables `includeCodeStats` |
| `exactNameOnly`     | boolean | false   | Match `name` exactly instead of by substring. Also disables name auto-correction and XML text-content matching for the request |
| `autoCorrect`       | boolean | true    | Allow best-effort kind/name correction when the first pass returns 0 definitions. Set `false` to keep a not-found result exact. Ignored when `exactNameOnly=true` |
| `includeUsageCount` | boolean | false   | Add `usageCount` per definition — how many files contain that name in the content index (not a call count; includes comments and strings). Useful for dead-code scans |
| `bodyLineStart`     | integer | —       | Clip bodies to start at this absolute file line (1-based, inclusive). Pair with `bodyLineEnd` to slice a large body without truncation |
| `bodyLineEnd`       | integer | —       | Clip bodies to end at this absolute file line (1-based, inclusive)                        |

`baseType` does not resolve TypeScript base classes produced by function calls, such as `extends mixin(Base)`. Neither `mixin` nor its `Base` argument is treated as a declared base-type name.

### `containsLine` — Find Containing Method

Find which method/class contains a given line number. No more `read_file` just to figure out "what method is on line 812".

For index-backed definitions with `includeBody=true`, body is emitted **only for
the innermost (most specific) definition**. Parent definitions receive intentional
`bodyOmitted` metadata; read them only if needed. XML on-demand containment uses
element blocks and `parentChain`, including parent promotion for leaf elements;
the indexed kind/parent filtering and innermost-only rule do not describe that path.

```json
// Request
{ "file": ["QueryService.cs"], "containsLine": 812 }

// Response: definitions containing that line, sorted by specificity (innermost first)
{
  "containingDefinitions": [
    { "name": "ExecuteQueryAsync", "kind": "method", "lines": "766-830", "parent": "QueryService" },
    { "name": "QueryService", "kind": "class", "lines": "1-900" }
  ]
}
```

With `includeBody=true`:

```json
// Request
{ "file": ["QueryService.cs"], "containsLine": 812, "includeBody": true }

// Response: innermost gets body, parent gets bodyOmitted
{
  "containingDefinitions": [
    {
      "name": "ExecuteQueryAsync",
      "kind": "method",
      "lines": "766-830",
      "parent": "QueryService",
      "body": ["public async Task<Result> ExecuteQueryAsync(...)", "{", "    ..."]
    },
    {
      "name": "QueryService",
      "kind": "class",
      "lines": "1-900",
      "bodyOmitted": "parent metadata only - read this parent's body only if the task requires it"
    }
  ]
}
```

### `includeBody` — Return Source Code Inline

Retrieve selected definition source without a separate `read_file` call. Use
metadata when the target is unknown; read an identified target directly without
a mandatory overview. Bodies are AST ranges, not verbatim files: imports and
other context outside definitions can be absent, and container/member bodies
overlap. For required outside context, try scoped content search before a
permitted exact raw read.

- **`maxBodyLines`:** caps lines per definition (default: 100; 0 disables this cap only).
- **`maxTotalBodyLines`:** caps shared body lines (default: 500; 0 disables this cap only).
- **`maxResults`:** caps the number of definitions returned (default: 100).
- Response byte budgets still apply, including when both line caps are 0.

When a definition's body exceeds `maxBodyLines`, the `body` array is truncated and `bodyTruncated: true` is set. When the global `maxTotalBodyLines` budget is exhausted, remaining definitions receive `bodyOmitted: true` with a `bodyWarning` message. If the source file cannot be read, `bodyError` is returned instead.

`totalBodyLinesReturned` counts delivered body lines. When line or byte limits
leave delivery short, `totalBodyLinesAvailable` counts the lines this call requested, after applying
doc comments and explicit ranges; it is omitted when a source is unavailable.
Definition, `containsLine`, and caller responses use the same accounting. It is
not a byte estimate or a required retry budget. Short bodies are previews; read enough source,
helpers and tests for the question. Follow returned `bodyContinuation` arguments
for source still needed instead of blindly raising line caps or re-reading
intentional parent metadata. Absolute `bodyLineStart`/`bodyLineEnd` ranges are
clamped to selected definitions, not arbitrary raw-file slices.

Batch compatible ordinary name filters when useful. Preserve separate generated
`bodyTarget` reads/continuations and targets needing different ranges or filters;
do not rebuild them as a broader batch.

```json
// Request
{
  "jsonrpc": "2.0",
  "id": 3,
  "method": "tools/call",
  "params": {
    "name": "xray_definitions",
    "arguments": {
      "name": ["GetProductEntriesAsync"],
      "includeBody": true,
      "maxBodyLines": 10
    }
  }
}

// Response
{
  "definitions": [
    {
      "name": "GetProductEntriesAsync",
      "kind": "method",
      "file": "ProductService.cs",
      "lines": "142-189",
      "parent": "ProductService",
      "bodyStartLine": 142,
      "body": [
        "public async Task<List<ProductEntry>> GetProductEntriesAsync(int tenantId)",
        "{",
        "    var entries = await _repository.GetEntriesAsync(tenantId);",
        "    if (entries == null)",
        "    {",
        "        _logger.LogWarning(\"No entries found for tenant {TenantId}\", tenantId);",
        "        return new List<ProductEntry>();",
        "    }",
        "    return entries.Where(e => e.IsActive).ToList();",
        "}"
      ],
      "bodyTruncated": false
    }
  ],
  "summary": {
    "total": 1,
    "searchTimeMs": 0.4,
    "totalBodyLines": 10,
    "totalBodyLinesReturned": 10
  }
}
```

### `includeCodeStats` — Code Complexity Metrics

Get complexity metrics for methods, functions, and constructors. Metrics are always computed during indexing — this parameter just controls output visibility.

```json
// Request: find 20 most complex methods
{ "sortBy": "cognitiveComplexity", "maxResults": 20 }

// Response
{
  "definitions": [
    {
      "name": "ProcessOrder",
      "kind": "method",
      "parent": "OrderService",
      "file": "Services/OrderService.cs",
      "lines": "45-89",
      "codeStats": {
        "lines": 45,
        "cyclomaticComplexity": 12,
        "cognitiveComplexity": 18,
        "maxNestingDepth": 4,
        "paramCount": 3,
        "returnCount": 4,
        "callCount": 8,
        "lambdaCount": 1
      }
    }
  ],
  "summary": { "totalResults": 1247, "returned": 20, "sortedBy": "cognitiveComplexity" }
}
```

**Combine filters for "God Method" detection:**

```json
// Find methods with high complexity AND many params AND high fan-out
{ "minComplexity": 20, "minParams": 5, "minCalls": 15, "sortBy": "cyclomaticComplexity" }
```

**Exact parameter count:**

```json
{ "name": ["Route"], "parent": ["Router"], "exactNameOnly": true, "paramCount": 2 }
```

`paramCount` matches the indexed parameter count for callables with code stats. It counts declarations, not required call arguments; Rust `self` is excluded. It accepts integers `0..=254` (255 is rejected because C#/TypeScript counts can saturate there), combines with `minParams` using AND, and enables `includeCodeStats`. SQL is excluded ([tracked separately](https://github.com/pustynsky/xray/issues/458)); XML on-demand, `containsLine`, and `audit` combinations return an error.

**Note:** Classes, fields, and enum members do not have `codeStats`. Old indexes (before this feature) return results normally with `summary.codeStatsAvailable: false` — run `xray_reindex_definitions` to compute metrics.

### `audit` — Index Coverage Report

Check if all files in the repository are properly indexed. Files >500 bytes with 0 definitions are flagged as suspicious (possible parse failures).

```json
// Request
{ "audit": true }

// Response
{
  "audit": {
    "totalFiles": 48730,
    "filesWithDefinitions": 48177,
    "filesWithoutDefinitions": 553,
    "readErrors": 0,
    "lossyUtf8Files": 44,
    "suspiciousFiles": 390,
    "suspiciousThresholdBytes": 500
  },
  "suspiciousFiles": [
    { "file": "Tools\\CodeGenerator\\GlobalSuppressions.cs", "bytes": 2312 },
    { "file": "Tests\\Common\\AssemblyInfo.cs", "bytes": 2122 }
  ]
}
```

> **Note:** Most "suspicious" files are legitimate — `AssemblyInfo.cs` and `GlobalSuppressions.cs` contain assembly-level attributes that the parser doesn't extract as definitions. Use `auditMinBytes` to raise the threshold if needed.

### Zero-result hints

When `xray_definitions` returns 0 results, the response `summary` may include a `hint` field with a contextual suggestion to help correct the query. This is particularly useful for LLM agents that may use wrong `kind` values across languages or confuse `xray_definitions` with `xray_grep`.

Five types of hints are generated (first matching wins):

| Hint | When | Example |
|------|------|---------|
| **Unsupported extension** | `file` filter has extension not in `def_extensions` (checked first — highest priority) | If in content index: `"Extension '.xml' is not in the definition index. However, .xml files ARE indexed in the content index. Use xray_grep."` If not in any index: `"Extension '.xyz' is not supported by any index. Use read_file."` |
| **Wrong kind** | `kind` filter set + `name` or `file` filter set, but definitions exist with different kinds | `"0 results with kind='method'. Without kind filter: 8 defs found (5 function, 2 struct). Did you mean kind='function'?"` |
| **File has definitions** | `file` filter matches files with definitions, but other filters (name/kind/parent) are too narrow | If name exists in other files: `"File 'tips.rs' has 8 definitions (...). Found 'X' in other.rs — consider removing file filter."` If name doesn't exist anywhere: `"File 'tips.rs' has 8 definitions (...). Use xray_grep for content search."` |
| **Nearest name** | `name` filter set (non-regex), closest name in index has ≥80% Jaro-Winkler similarity | `"0 results for name='getusr'. Nearest match: 'getuser' (1 definition, similarity 96%)"` |
| **Name in content** | `name` not found as AST definition but exists in content index as text | `"'inputSchema' not found as an AST definition name, but appears in 3 files. Use xray_grep."` |

Hints are **not generated** when results are found (zero overhead for successful queries). The existing `kind='property'` → `kind='field'` TypeScript hint is preserved and takes priority.

### Auto-Correction

Before generating hints, `xray_definitions` attempts to **automatically correct** the query and return results in a single round-trip (no second LLM call needed). Two correction types:

| Correction | When | What happens |
|---|---|---|
| **Kind mismatch** | `kind` filter set + `name` or `file` set, 0 results | Removes kind, finds correct kind, re-runs. E.g., `kind='method'` on Rust code → auto-corrects to `kind='function'` |
| **Nearest name** | `name` set (non-regex), nearest match ≥85% Jaro-Winkler | Re-runs with corrected name. E.g., `name='hndl_search'` → `name='handle_xray_grep'` |

When auto-correction produces results, the response includes an `autoCorrection` object in `summary`:

```json
{
  "definitions": [...],
  "summary": {
    "autoCorrection": {
      "type": "kindCorrected",
      "original": { "kind": "method" },
      "corrected": { "kind": "function" },
      "reason": "kind='method' returned 0 results, auto-corrected to kind='function'"
    }
  }
}
```

For name corrections, the object also includes `"similarity": "95%"`.

If auto-correction produces 0 results, it falls through to the regular hint system described above.

### Missing terms detection

When a multi-name query with a `kind` filter returns results but some terms are silently dropped due to kind mismatch, the response `summary` includes a `missingTerms` array:

```json
// Request: name=["UserService","GetUser"] kind=["class"]
// UserService is a class (found), GetUser is a method (filtered out by kind)
{
  "definitions": [
    { "name": "UserService", "kind": "class", "file": "UserService.cs" }
  ],
  "summary": {
    "totalResults": 1,
    "termBreakdown": { "userservice": 1, "getuser": 0 },
    "missingTerms": [
      { "term": "getuser", "reason": "kind mismatch: found as method, not class" }
    ]
  }
}
```

`missingTerms` is only generated when:
- Multi-name query (2+ array elements)
- `kind` filter is active
- At least one term has results (total > 0)
- At least one term is missing from results

Possible `reason` values:
- `"kind mismatch: found as <actual_kind>, not <requested_kind>"` — the term exists but with a different kind
- `"not found in index"` — the term doesn't exist in the definition index at all

### Auto-summary for broad queries

When `xray_definitions` finds more results than `maxResults` and **no `name` filter** is set (and `includeBody` is false, and `sortBy` is not set), it automatically returns a **directory-grouped summary** instead of truncated entries. This eliminates the need for preliminary `xray_fast dirsOnly=true` calls when exploring unfamiliar code modules.

```json
// Request: explore a large service directory
{ "file": ["Services/"] }

// Response: directory-grouped summary (instead of truncated entries)
{
  "autoSummary": {
    "groups": [
      {
        "directory": "Orders",
        "total": 180,
        "counts": { "class": 12, "interface": 5, "method": 120, "field": 43 },
        "topDefinitions": ["OrderService", "OrderProcessor", "OrderValidator"]
      },
      {
        "directory": "Users",
        "total": 250,
        "counts": { "class": 15, "interface": 8, "method": 170, "field": 57 },
        "topDefinitions": ["UserService", "UserRepository", "AuthenticationManager"]
      }
    ],
    "totalDefinitions": 3222,
    "groupCount": 12,
    "hint": "Use file='Orders' to explore the largest group, or name='OrderService' for a specific class"
  },
  "resultStatus": {
    "status": "summary_only",
    "page": {
      "unit": "definitions",
      "offset": 0,
      "returned": 0,
      "total": 3222,
      "nextOffset": 0,
      "continuationToken": "<opaque cursor>",
      "nextArgs": {
        "file": ["Services/"],
        "continuationToken": "<opaque cursor>"
      }
    }
  },
  "summary": {
    "totalResults": 3222,
    "returned": 0,
    "autoSummaryMode": true,
    "searchTimeMs": 0.8
  }
}
```

**Activation conditions** (all must be true):
- `totalResults > maxResults` — results exceed the limit
- No `name` filter — broad exploration query
- `includeBody` is false — not requesting source code
- `sortBy` is not set — when sorting is requested, individual ranked results are returned instead
- No explicit list page was requested (`offset`, including 0, or `continuationToken`)

**To get individual definitions**, replay `resultStatus.page.nextArgs` as the
arguments to `xray_definitions`. This requests the same sorted first page as
`offset=0` without changing the accepted filters or `maxResults`. In the default
warning mode, unknown arguments are still reported and are omitted from the
generated replay. Follow `nextArgs` on record pages until it is absent. These
cursors page through definitions, not summary groups. If a cursor is stale or
belongs to a different query or workspace, rerun the original query to obtain a
fresh cursor.

For a new search, you can still use `offset=0`, add a `name` filter, or narrow
the `file` scope. `maxResults=0` also disables auto-summary, but may produce a
much larger result.

| Response field | Description |
|---|---|
| `autoSummary.groups[]` | Array of directory groups, sorted by `total` descending |
| `groups[].directory` | Subdirectory name (1 level below `file` filter) |
| `groups[].total` | Total definitions in this directory |
| `groups[].counts` | Definition counts by kind (`class`, `method`, etc.) |
| `groups[].topDefinitions` | Top-3 largest classes/interfaces/structs/enums by line count |
| `autoSummary.totalDefinitions` | Grand total of all matching definitions |
| `autoSummary.hint` | Context-aware suggestion for next query |
| `summary.autoSummaryMode` | `true` when auto-summary is active |

---

### XML On-Demand Parsing

`xray_definitions` supports on-the-fly XML parsing for configuration files that are **not** in the build-time definition index. When you call `xray_definitions file='App.config' containsLine=42` or `xray_definitions file='packages.nuspec' name='version'`, the handler detects the XML extension, parses just that one file with `tree-sitter-xml`, and returns XML-element definitions with full path signatures.

**Supported extensions** (case-insensitive):

| Extension        | Typical use                                           |
| ---------------- | ----------------------------------------------------- |
| `xml`            | Generic XML                                           |
| `config`         | .NET `App.config` / `Web.config`                      |
| `csproj`, `vbproj`, `fsproj`, `vcxproj` | MSBuild project files            |
| `props`, `targets` | MSBuild shared build logic                          |
| `nuspec`         | NuGet package manifest                                |
| `vsixmanifest`   | Visual Studio extension manifest                      |
| `manifestxml`    | Service / component manifest                          |
| `appxmanifest`   | UWP / MSIX application manifest                       |
| `resx`           | .NET resource files                                   |

**How it works:**

- Parsing happens at request time — there is no pre-built XML index.
- The file must live inside the server's workspace (`--dir`); absolute paths outside the sandbox are rejected with an error.
- If a relative path does not resolve directly, a basename or whole-component
  suffix can select a unique path from the definition index's file list. Suffix
  matching ignores ASCII case and requires exact non-ASCII spelling. The default
  definition index does not list XML files. If the file is not listed or multiple
  paths match, pass the full workspace-relative path.
- The AST is walked with a persistent ancestry stack and a hard recursion cap (1024 levels) to protect against pathological inputs.
- Each element becomes one `XmlElement` definition with `signature = "Ancestor1 > Ancestor2 > ElementName[@attr='value']"` (XPath-style path).

**Key parameters (reused from `xray_definitions`):**

| Parameter      | Behavior for XML                                                                 |
| -------------- | -------------------------------------------------------------------------------- |
| `file`         | Required. Relative to server dir, or absolute inside sandbox                     |
| `containsLine` | Returns the innermost element containing the line, plus its parent chain        |
| `name`         | Filter by element name **or** by leaf text content (≥3 chars, e.g. `name='PremiumStorage'` matches `<ServiceType>PremiumStorage</ServiceType>`) |
| `includeBody`  | Returns raw XML fragment for the element's line range                            |
| `maxBodyLines` | Caps body size (default 100; `0` = unlimited)                                    |

**Leaf promotion:** when a leaf element matches `name=`, the result is automatically promoted to the enclosing block (de-duplicated when several leaves inside the same parent match). The response includes `matchedBy: "elementName"` or `matchedBy: "textContent"` and, for text matches, `matchedChild` / `matchedChildren` so you can tell which leaf triggered the hit.

**Response fields specific to XML on-demand:**

| Field                          | Meaning                                                                         |
| ------------------------------ | ------------------------------------------------------------------------------- |
| `summary.xmlOnDemand`          | Always `true` for XML-intercepted responses                                     |
| `summary.parseWarnings`        | Non-fatal issues (malformed tags, depth cap, etc.) — never blocks the response |
| `definitions[].matchedBy`      | `"elementName"`, `"textContent"`, or absent (for containsLine)                  |
| `definitions[].parentChain`    | Array of ancestor element names from root to direct parent                      |

**Example — `containsLine` on `App.config`:**

```jsonc
// Request
{ "file": ["App.config"], "containsLine": 17 }

// Response (trimmed)
{
  "definitions": [
    {
      "name": "setting",
      "kind": "XmlElement",
      "signature": "configuration > appSettings > setting[@key='Timeout']",
      "lineStart": 16, "lineEnd": 18,
      "parentChain": ["configuration", "appSettings"]
    }
  ],
  "summary": { "xmlOnDemand": true, "parseWarnings": [] }
}
```

**Example — `name=` with text-content match on a `.csproj`:**

```jsonc
// Request
{ "file": ["MyApp.csproj"], "name": ["net8.0"] }

// Response
{
  "definitions": [
    {
      "name": "PropertyGroup",
      "signature": "Project > PropertyGroup",
      "matchedBy": "textContent",
      "matchedChild": "TargetFramework"
    }
  ]
}
```

**Limitations — read before relying on exact text content:**

- **Entity escapes are NOT decoded.** `&lt;`, `&gt;`, `&amp;`, `&quot;`, `&apos;`, and numeric entities like `&#xD;` are returned verbatim in `textContent`. If you need the decoded form, post-process on the caller side. Rationale: XML entity decoding is non-trivial (custom DTDs, entity references inside attributes vs. content) and the on-demand path is optimized for structural navigation, not faithful text reconstruction.
- **CDATA sections** participate in `textContent` matching through their inner text; the original `<![CDATA[ ... ]]>` markers remain intact in the `includeBody` slice.
- **Input encoding is UTF-8.** UTF-8 BOM input is accepted, while actual UTF-16/legacy-encoded bytes fail at file read. If an otherwise UTF-8 file declares an incompatible encoding such as `utf-16`, Xray keeps the recovered structure but adds an explicit `parseWarnings` entry.
- **XML 1.0 character validity is pre-validated.** Raw forbidden controls (for example U+0001) and U+FFFE/U+FFFF produce bounded warnings with line/column context in every XML region, including attributes, comments, and CDATA. Structural recovery remains best-effort.
- **Namespaces** are kept as literal prefixes: `<ns:Element>` yields `name: "ns:Element"`. No URI resolution is performed.
- **Malformed XML** (unterminated tags, junk before the document) still parses — tree-sitter-xml is error-tolerant. A `parseWarnings` entry describes each recovered error, but the surrounding well-formed elements are still reported.
- **Extremely deep documents** (>1024 nested levels) are truncated at the tripwire with a warning; the rest of the file is parsed normally.
- **File size**: the whole file is read into memory and inputs above 4 MiB are rejected before tree-sitter parsing. There is no streaming path.

**When to prefer `xray_grep` over on-demand parsing:**

- You only need a count or a line-number list, not structured metadata → `xray_grep countOnly=true`.
- The file is in an indexed-for-content extension and you want ranked results across many files → `xray_grep terms='...'`.
- You want to search **across multiple XML files at once** — on-demand parses one file per call; grep works on the whole index in a single pass.

## `xray_fast` — File Name Search

Search pre-built file name index for instant file lookup (~35ms vs ~3s for live filesystem walk). Auto-builds index if not present. `pattern` is an array of strings (multi-pattern OR). Use `["*"]` or `[]` with `dir` for wildcard listing (all files/directories). Results are relevance-ranked: exact stem match → prefix match → contains match (ranking skipped for wildcard).

### Parameters

| Parameter   | Type    | Default          | Description                                                  |
| ----------- | ------- | ---------------- | ------------------------------------------------------------ |
| `pattern`   | array&lt;string&gt; | —                | File name pattern (required). Multi-element array for OR. Use `["*"]` or `[]` to list all entries. **BREAKING 2026-04-25:** array required |
| `dir`       | string  | server's `--dir` | Directory to search                                          |
| `ext`       | array&lt;string&gt; | — | Filter by extension. Multi-element array for OR (e.g., `["rs", "toml"]`). Ignored when `dirsOnly=true` |
| `regex`     | boolean | false            | Treat as regex                                               |
| `ignoreCase`| boolean | false            | Case-insensitive                                             |
| `dirsOnly`  | boolean | false            | Show only directories. When true, `ext` filter is ignored (directories have no extension); response includes a hint |
| `filesOnly` | boolean | false            | Show only files                                              |
| `maxResults`| integer | 0                | Max results (0 = unlimited). Use to bound response size on large directories |
| `maxDepth`  | integer | —                | Max directory depth for `dirsOnly` results (1 = immediate children only). Unlimited by default |
| `countOnly` | boolean | false            | Count only                                                   |

### Response

```json
// Request
{ "pattern": ["UserService"], "ext": ["cs"] }

// Response
{
  "files": [
    "src/Services/UserService.cs",
    "src/Services/IUserService.cs",
    "test/UserServiceTests.cs"
  ],
  "summary": { "tool": "xray_fast", "totalMatches": 3, "searchTimeMs": 35 }
}
```

With `countOnly: true`, `files` is `[]` and the top-level `count` equals
`summary.totalMatches`, including `0` when nothing matches. `count` is absent
when `countOnly` is `false` or omitted. Clients supporting older servers can
fall back to `summary.totalMatches`.

---

## `xray_info` — Index Information

Shows all existing indexes with their status, sizes, age, and memory usage. Pass `file=["path", ...]` for per-file metadata without file content.

### Software update checks

`softwareUpdate` also appears in ordinary and per-file `xray_info` responses,
including setup-required responses before a workspace profile exists:

| Field | Description |
|-------|-------------|
| `status` | `disabled`, `checking`, `up_to_date`, `update_available`, or `check_failed` |
| `currentVersion` | Version of the running MCP executable |
| `latestVersion` / `releaseUrl` | Validated stable release and its trusted GitHub page, when known |
| `downloadUrl` | Trusted `xray.exe` asset link, only on Windows when that asset exists |
| `updateScriptUrl` | Manual PowerShell update script from the validated release tag, on Windows when the executable asset exists |
| `error` | Sanitized failure code; a failed check is not "up to date" |
| `automaticInstall` | Always `false` |
| `repository` | Configured GitHub `owner/repo` release source |

Checks start in a background thread only after a successful initialize response
and `notifications/initialized`. They never wait for networking in the handshake
or a tool call. Successful results are cached for 24 hours across repositories
and MCP processes in the local Xray data directory (`%LOCALAPPDATA%\xray` on
Windows), using `update-check.json` and an OS-locked `update-check.lock`.
Failures are cached for one hour. A new initialized connection refreshes expired
results; this is not a periodic polling service.

When a newer release is known, a tool response includes an additional text
content block with a link to the manual update script (or the release page on
other platforms). The script link uses the validated release tag, not an
untrusted upstream URL or a mutable default-branch name.
This happens at most once per MCP session, including workspace-setup handoff and
shared-backend recovery. If the response budget cannot fit the hint, it waits
for a later response. The MCP host decides whether/how to present the suggestion;
Xray cannot open a guaranteed user dialog.

Set `XRAY_CHECK_UPDATES=0` in the MCP server's environment to opt out of automatic checks. The default
is enabled; `1` explicitly enables it. Other values disable networking and
report `check_failed` / `invalid_configuration` with a diagnostic.
Disabled sessions do not read or write the update cache.

The anonymous request goes only to
`https://api.github.com/repos/<owner>/<repo>/releases/latest`, with a five-second
HTTP deadline, system TLS certificate validation, no redirects, a 16 KiB header
limit, and a 1 MiB body limit. It sends the Xray version and ordinary HTTP
connection information, not repository paths, source code, Git settings, or
GitHub tokens. Release notes and arbitrary upstream URLs are not relayed to the
agent. Offline checks never block indexing/search and report `check_failed`.

Set `"XRAY_UPDATE_REPOSITORY": "owner/repo"` in the MCP registration's `env` to
change the source (default `pustynsky/xray`). Review and trust that repository's
code before manually running its script. Only GitHub repositories
are supported, not arbitrary API URLs. Invalid settings fail explicitly without
falling back to another source. Caches are isolated by source; source/policy
changes do not invalidate workspace indexes. Reconnect after changing settings.

### Manual updating

The MCP server **only checks versions and offers links**. It never downloads
updates, runs PowerShell, stops sessions, or replaces executables. There is no
MCP installation/confirmation tool.

On Windows, review and download `updateScriptUrl`, then run the existing script
yourself:

```powershell
.\setup-xray.ps1 -UpdateOnly -GithubRepo 'pustynsky/xray'
```

Use the configured `repository` value instead of `pustynsky/xray` for another
source. For a non-default installation, add `-InstallDir '<directory containing
the MCP executable>'`. `-UpdateOnly` changes only the binary, not workspace
profiles or MCP configuration. The script can stop Xray MCP processes while
replacing an in-use binary; Copilot chats are not stopped. Reconnect affected
MCP servers afterward. See the [update procedure](installation.md#5-updating-to-a-new-version).

Manual execution still follows your organization's Defender/ASR policy;
offering a link does not guarantee that policy permits the script or executable.
Linux/macOS receive a release-page link and continue building from source.

### Response fields (per index entry)

| Field | Description |
|-------|-------------|
| `type` | `"content"`, `"definition"`, `"file-list"`, or `"git-history"` |
| `root` | Directory the index was built from |
| `files` | Number of indexed files |
| `sizeMb` | Index size on disk (MB) |
| `ageHours` | How old the index is |
| `inMemory` | Whether the index is currently loaded in memory |
| `workerPanics` | Number of worker thread panics during the last index build. Present only when > 0 |
| `degraded` | `true` when `workerPanics > 0` — the index may be incomplete. Re-run `xray_reindex` or `xray_reindex_definitions` to rebuild |

### Per-file reachability fields

| Field | Description |
|-------|-------------|
| `indexed` / `indexedByContent` | Legacy content eligibility after extension, `.git`, hidden, ignore, and configured git-exclude rules |
| `indexedByDefinitions` | Legacy bulk definition eligibility based on the configured parser and definition walker |
| `indexedByFileList` | `true` when the ready, in-memory file list contains the path; for cold or stale snapshots, see `coverage.fileList` |
| `excludedReason` | Legacy content exclusion reason: `insideGitDir`, `extensionNotIndexed`, or `ignoredByIndexRules`, in that precedence; omitted when content-eligible |
| `definitionParserActive` | Whether a bulk definition parser supports the extension; capability alone does not imply reachability |
| `xmlOnDemandActive` | Legacy XML on-demand capability hint, independent of bulk indexing; the lookup still requires a ready definition index and a readable, parseable file |
| `symbolReadableViaDefinitions` | Legacy hint: bulk definition eligibility or XML on-demand capability, not proof of successful parsing or symbol extraction |
| `coverage.content` / `.definitions` / `.fileList` | Actual membership and readiness in each published in-memory snapshot; no inclusion inferred from an extension |
| `coverage.readStatus` | Result of the separate current-file check: `readable`, `notFound`, `notRegularFile`, `tooLarge`, `failed`, or `outsideWorkspace` |

Each coverage tier has `indexed` (`true` for a member, `false` for a known
non-member, or `null` without a usable snapshot) and `status` (`ready`, `stale`,
`notReady`, `disabled`, or `failed`). A successfully processed definition input
with no symbols is still a member. The file list has no extension filter.
`xray_info` does not build or reload an index; `xray_fast` can build the file
list when needed. A stale snapshot can still report its members. Even `ready`
describes the published snapshot, not a guarantee that it reflects every
filesystem change. For example, a member can now be missing or unreadable.

When available, `reason` describes a boundary (`outsideWorkspace`,
`insideGitDir`), index availability (`indexNotReady`, `indexDisabled`,
`indexUnavailable`), or the applicable reason for a miss: `extensionNotIndexed`,
`hiddenByIndexRules`, `ignoredByIndexRules`, `notFound`, `readFailure`,
`fileTooLarge`, `notRegularFile`, or `notInIndex`. Current read failures do not
erase published membership or imply that file names cannot be listed.
`notInIndex` means there is no more specific evidence, for example after a
historical read error that was not recorded for that path.

### Response

```json
{
  "directory": "C:\\Users\\you\\AppData\\Local\\xray",
  "indexes": [
    {
      "type": "content",
      "root": "C:\\Projects\\MyApp",
      "files": 48986,
      "uniqueTokens": 754000,
      "totalTokens": 33229888,
      "extensions": ["cs", "sql"],
      "sizeMb": 242.7,
      "ageHours": 0.5,
      "inMemory": true,
      "workerPanics": 0
    },
    {
      "type": "definition",
      "root": "C:\\Projects\\MyApp",
      "files": 48730,
      "definitions": 846000,
      "callSites": 2400000,
      "extensions": ["cs"],
      "sizeMb": 324.0,
      "ageHours": 0.5,
      "inMemory": true,
      "workerPanics": 0
    },
    {
      "type": "file-list",
      "root": "C:\\Projects\\MyApp",
      "sizeMb": 47.8
    },
    {
      "type": "git-history",
      "commits": 12345,
      "files": 2500,
      "authors": 42,
      "branch": "main",
      "headHash": "abc123de",
      "sizeMb": 1.2,
      "inMemory": true
    }
  ],
  "memoryEstimate": {
    "contentIndex": "...",
    "definitionIndex": "...",
    "gitCache": "...",
    "process": { "workingSetMb": 512 }
  }
}
```

---

## `xray_reindex` — Rebuild Content Index

Force rebuild the content index and reload it into the server's in-memory cache. Useful after many file changes or when `--watch` is not enabled.

Effective extensions (including server defaults) are trimmed and lowercased for cache lookup, discovery, building, and post-save reload. Uppercase or padded extensions therefore avoid a redundant build after a successful save. Order and duplicates are preserved; empty comma-separated segments remain invalid. Existing-cache reuse on workspace switches and save/reload failure recovery are unchanged.

> **`--respect-git-exclude` propagation:** the `--respect-git-exclude` flag passed to `xray serve` at startup is stored in `HandlerContext` and honored by every rebuild path — `xray_reindex` (including `dir=` workspace switch), the background build after a `roots/list` workspace switch, and the MCP file-list auto-rebuild. You do not need to restart the server to keep `.git/info/exclude` respected across reindexes.

### Parameters

| Parameter | Type   | Default          | Description                       |
| --------- | ------ | ---------------- | --------------------------------- |
| `dir`     | string | server's `--dir` | Directory to reindex              |
| `ext`     | array&lt;string&gt; | server's `--ext` | File extensions (e.g., `["rs", "toml"]`). **BREAKING 2026-04-25:** array required |
| `useCache`| boolean | false            | Opt in to the cache-load fast path for the *current* workspace. Default `false` forces a rebuild from the live filesystem. Ignored when `dir` points at a different workspace, where the cache path is always tried first |

### Response

```json
{
  "status": "ok",
  "files": 48986,
  "uniqueTokens": 754000,
  "rebuildTimeMs": 1200.5
}
```

---

## `xray_reindex_definitions` — Rebuild Definition Index

Force rebuild the AST definition index (tree-sitter) and reload it into the server's in-memory cache. Requires server started with `--definitions` flag.

### Parameters

| Parameter | Type   | Default          | Description                              |
| --------- | ------ | ---------------- | ---------------------------------------- |
| `dir`     | string | server's `--dir` | Directory to reindex                     |
| `ext`     | array&lt;string&gt; | server's definition-parser extensions, or first compiled parser | Optional file extensions to parse (e.g., `["sql", "json"]`). Omitted, `null`, `[]`, and blank-only elements use this fallback, not the raw content `--ext` value |

Nonblank entries are split on commas, trimmed, and lowercased. Blank array elements are skipped; empty comma-separated segments (for example `[","]`, `["sql,"]`, or `["sql,,json"]`) are rejected. The selected effective configuration, including configured defaults, must contain at least one compiled bulk-definition parser: SQL is always available; C#, TypeScript/TSX, and Rust depend on build features. XML is on-demand only and does not qualify. Mixed supported/unsupported extensions are accepted without filtering, reordering, or deduplication. Wrong container or element types return the standard array-of-strings error.

Invalid extensions return an MCP tool error (`isError: true`, text content), before workspace switching, index replacement, readiness changes, or cache writes. The previous live index and persisted cache remain usable. Build, save, and reload use the same normalized extensions. A valid scope with zero matching files or zero definitions still succeeds.

### Response

```json
{
  "status": "ok",
  "files": 48730,
  "definitions": 846000,
  "callSites": 2400000,
  "codeStatsEntries": 320000,
  "sizeMb": 324.0,
  "rebuildTimeMs": 16500.0
}
```

---

## `xray_edit` — File Editing

Edit files by line-range operations or text-match replacements. Works on any text file (not limited to `--dir`). Supports multi-file editing, insert after/before, safety checks, and returns unified diff.

**Recovery:** Xray stages a batch before replacing files one at a time. An error does not guarantee rollback. Before retrying, inspect the destinations, any committed paths listed in the error text and any retained backup. On Windows, a failed rollback can leave even the failing destination changed. Retry only outstanding changes.

`xray_edit` is workspace-scope-agnostic by design: it accepts relative paths (resolved against `--dir`) and absolute paths anywhere on disk, so one server instance can edit files across multiple workspaces, scratch directories, or tooling configs without a relaunch. Read-only tools (`xray_grep`, `xray_definitions`, `xray_callers`, `xray_fast`) stay workspace-bound so in-memory indexes stay scoped and workspace topology does not leak to disk.

On Windows, edits to an existing file preserve named NTFS data streams, including `Zone.Identifier`. Paths that directly address a named stream remain unsupported.

### Safety parameters

| Parameter | Type | Default | Description |
| --- | --- | --- | --- |
| `dryRun` | boolean | false | Preview the diff without writing. Emits none of the reindex fields |
| `expectedHash` | string | — | Single-file precondition — abort unless the file still matches this `sourceHash` from a previous response |
| `expectedLineCount` | integer | — | Abort if the file has a different line count. Counts the way editors and `xray_definitions` / `xray_grep` do (trailing newline is a terminator, not an extra line), so a previous response's `newLineCount` can be passed straight back. Honored in both Mode A and Mode B |
| `allowGitInternals` | boolean | false | Permit writes inside `.git/` |
| `allowBreakHardLinks` | boolean | false | Permit an edit that would break an existing hard link |

### Line endings

| Parameter | Type | Default | Description |
| --- | --- | --- | --- |
| `lineEnding` | string | `preserve` for an existing file, `auto` for a new one | `preserve` \| `auto` \| `lf` \| `crlf`. Resolved per file for `paths` |

`preserve` keeps the format detected on disk. It is an error for a file that
does not exist yet, because there is nothing to preserve — pass `auto`, `lf` or
`crlf` instead. `\n` and `\r\n` inside `content` never override the parameter:
input is always parsed into logical lines and re-serialized with the selected
format. Files with mixed LF and CRLF are still rejected before any write.

#### `auto`

For an existing file `auto` is identical to `preserve`. For a file being
created it follows the line ending Git would materialize in the working tree,
so the result survives `git add` in a repository with `core.safecrlf=true`
without disabling the check.

The decision is resolved **only through Git** — `.editorconfig` and the format of
neighbouring files are deliberately not consulted, because neither of them
affects whether `git add` succeeds, while both could contradict Git and
reintroduce the failure:

1. An effective `eol=lf` / `eol=crlf` attribute wins outright.
2. Otherwise, if `text` or `text=auto` applies, the working-tree format comes
   from `core.autocrlf` (`true` → CRLF, `input` → LF), then `core.eol`
   (`crlf` / `lf`), then the platform default.
3. If `text` is unspecified, `core.autocrlf` alone decides; `false` means Git
   writes the bytes through untouched.
4. `-text`, no worktree, missing Git, or any Git failure → LF.

The legacy `crlf` attribute is honoured per the gitattributes(5) compatibility
table — `crlf` → `text`, `-crlf` → `-text`, `crlf=input` → `eol=lf` — but only
when neither `text` nor `eol` applies, which is what Git itself does. `git
check-attr text eol` does not surface it, so it is queried explicitly.

No Git process is spawned when there is no `.git` above the path, so files
outside a repository cost nothing extra. `xray_edit` never runs `git add` and
never writes Git config — it only reads `git check-attr` and `git config`.

Inside a repository, resolving `auto` costs one `git check-attr` and, unless an
`eol` attribute settles it, one `git config` per file being created. Nothing is
cached, so a config change takes effect immediately; a `paths` batch that
creates many files at once pays that cost per path. Editing an existing file
never consults Git at all.

#### Conversions

Asking for a format the file does not have is a real change — the file is
rewritten, `resultHash` differs from `sourceHash`, and the unified diff (which
is computed over LF-normalized text and would otherwise render as empty) is
replaced by `(line endings: LF -> CRLF)`. A conversion with no text edit is
`operations: []` plus `lineEnding`. A file with no line terminators at all is
byte-identical under either format, so it reports `originalLineEnding: null`,
`lineEndingChanged: false` and `writeStatus: "unchanged"`.

| Response field | Description |
| --- | --- |
| `lineEnding` | Alias of `resultLineEnding`, kept for existing clients |
| `requestedLineEnding` | The requested value, or the default that was applied |
| `originalLineEnding` | `LF` / `CRLF` detected on disk; `null` for a new file or a file with no line terminators |
| `resultLineEnding` | `LF` / `CRLF` actually written or planned |
| `lineEndingDecisionSource` | `explicit` (`lf`/`crlf` requested), `preserve` (requested `preserve`, or `auto` on an existing file), `default-preserve` (omitted, existing file), `gitattributes-eol`, `git-worktree-policy`, `fallback-lf` |
| `lineEndingChanged` | Whether the byte-level line-ending format actually changed |

All six fields are present on `dryRun` responses too, and report the same
decision the subsequent real write makes.

### Response Fields

| Response field     | When present                              | Description                                              |
| ------------------ | ----------------------------------------- | -------------------------------------------------------- |
| `applied`          | Always                                    | Number of edits processed                                |
| `fileCreated`      | File didn't exist before edit             | `true` when file was auto-created (non-existent → treated as empty, insert operations succeed) |
| `diff`             | Always                                    | Unified diff or `"(no changes)"`                         |
| `linesAdded`       | Always                                    | Lines added (net)                                        |
| `linesRemoved`     | Always                                    | Lines removed (net)                                      |
| `newLineCount`     | Always                                    | Total lines after editing                                |
| `totalReplacements`| Mode B with matches                       | Number of text replacements made                         |
| `dryRun`           | Always (single-file)                      | Whether file was actually written                        |
| `skippedEdits`     | `skipIfNotFound=true` with skipped edits  | Count of edits that were skipped                         |
| `skippedDetails`   | `skipIfNotFound=true` with skipped edits  | Array of `{editIndex, search, reason}` per skipped edit  |
| `results`          | Multi-file mode (`paths`)                 | Array of per-file results                                |
| `summary`          | Multi-file mode (`paths`)                 | `{filesEdited, totalApplied, dryRun}`                    |

### Error Diagnostics — Nearest Match Hint

When search text, regex pattern, or anchor text is not found, the error message includes a **nearest match hint** showing the most similar line in the file:

```
Text not found: "Девять "израильтян"". Nearest match at line 2 (similarity 92%): "Девять «израильтян»"
```

**Behavior:**
- Uses char-level LCS ratio (`similar::TextDiff`) for similarity scoring
- Multi-line search text: sliding window of N lines for comparison
- Suppressed for files > 500KB (performance protection)
- Suppressed when best similarity < 40% (unhelpful)
- Applied to all three error types: `"Text not found"`, `"Pattern not found"`, `"Anchor text not found"`

### skipIfNotFound — Skipped Edit Details

When `skipIfNotFound=true` is used and edits are skipped, the response includes detailed information about each skipped edit:

```json
{
  "skippedEdits": 2,
  "skippedDetails": [
    { "editIndex": 0, "search": "SemaphoreSlim(10)", "reason": "text not found" },
    { "editIndex": 3, "search": "missing_anchor", "reason": "anchor text not found" }
  ]
}
```

Possible `reason` values: `"text not found"`, `"regex pattern not found"`, `"anchor text not found"`.

### Synchronous Reindex (added 2026-04-19)

After a successful real write (NOT `dryRun`), `xray_edit` refreshes the inverted-content index and (when `--definitions` is enabled) the definition index in-process before the response returns. A follow-up `xray_grep` / `xray_definitions` / `xray_callers` / `xray_fast` call sees the new content with **zero latency** — the historical 500ms FS-watcher debounce window is eliminated for edits that go through `xray_edit`.

**Response fields added on real writes only** (all of these are absent when `dryRun: true`):

| Field | Type | When present | Description |
|---|---|---|---|
| `contentIndexUpdated` | `bool` | Always (single-file) / per-file (multi-file) | `true` when the inverted index was refreshed for this file. `false` when the file was skipped (see `skippedReason`) or when the index lock was poisoned (see `reindexWarning`) |
| `defIndexUpdated` | `bool` | Always (single-file) / per-file (multi-file) | `true` only after the complete definition delta was applied. With `--definitions`, this includes owned external Angular HTML even when `html` is absent from `--ext`, and Angular host pages when `html` / `htm` is in the definition index extensions; pending/raced enrichment and skipped files return `false` |
| `definitionGeneration` | `u64` | Single-file / `summary` for multi-file when definitions are enabled | Persisted definition generation observed after the synchronous attempt; it advances only after a complete delta apply |
| `fileListInvalidated` | `bool` | Always (single-file) / per-file (multi-file) | `true` only when a NEW file is created — the `xray_fast` file-list cache is marked dirty (`ctx.file_index_dirty.store(true)`) and rebuilt lazily on the next `xray_fast` call. `false` for edits to existing files (the file-list cache is unaffected) |
| `reindexElapsedMs` | `string` | Single-file / `summary` for multi-file | Wall-clock cost of the reindex, formatted with 2 decimals (e.g. `"0.42"`). Multi-file edits report this once at `summary.reindexElapsedMs` because all eligible files are reindexed in ONE batched call (write-lock held ~1ms total, not N times) |
| `skippedReason` | `string` | Per-file, only when reindex was skipped | One of `"outsideServerDir"` / `"extensionNotIndexed"` / `"insideGitDir"` / `"ignoredByIndexRules"`. The file is still **written to disk** — only the index update is skipped because the file is out of the server's indexing scope |
| `reindexWarning` | `string` | Only on lock poisoning | Set when one of the index `RwLock`s is poisoned during reindex. Message reassures the caller that the FS watcher will reconcile within 500ms — the write itself always succeeds |
| `fileCreated` | `true` | Only on new files | Per-file response sets this to `true` when the file did not exist before the edit |

**Skip semantics — the file is ALWAYS written, only the index is skipped.** This is intentional: `xray_edit` accepts edits to ANY text file (the `--ext` filter governs `xray_grep`/`xray_definitions` indexing only — `xray_edit` operates on bytes). When you edit a file that the server cannot index, you still want the disk-write to succeed; the response simply reports `skippedReason` so you know not to expect the next `xray_grep` to find it.

**Why a file is skipped:**

| `skippedReason` | When | Rationale |
|---|---|---|
| `"outsideServerDir"` | The resolved (canonicalized) path does not start with the server's canonical `--dir` | Indexing a file outside the configured scope would pollute results and inflate the index; cross-project edits remain explicitly out of scope |
| `"extensionNotIndexed"` | The file's extension is not in `--ext` (case-insensitive) and it is not an owned Angular template | The server only indexes configured content extensions; owned external Angular HTML is the narrow exception because it is an auxiliary definition input |
| `"insideGitDir"` | The path contains a `.git/` segment | `.git/` internals are never indexed (git operations generate massive event floods that would overwhelm the watcher and the inverted index) |
| `"ignoredByIndexRules"` | The path is excluded from every active index by hidden-file, `.ignore`, `.gitignore`, global gitignore, or enabled `.git/info/exclude` rules | The write succeeds, but the file is not added outside the normal filesystem-indexing scope |

Hidden paths have split scope: content and file-list indexing exclude them, while definition indexing includes them. With `--definitions`, an edit to a hidden source file therefore returns `reindexStatus: "completed"`, `contentIndexUpdated: false`, and `defIndexUpdated: true` when parsing succeeds.

**`dryRun: true` invariant:** when `dryRun: true`, the response contains NONE of the reindex fields above (no `contentIndexUpdated`, no `defIndexUpdated`, no `fileListInvalidated`, no `reindexElapsedMs`, no `skippedReason`, no `reindexWarning`, no `fileCreated`). This preserves the contract that `dryRun` has zero side effects, both on disk and on the in-memory indexes.

**Multi-file batching:** `handle_multi_file_edit` collects all eligible files and calls `reindex_paths_sync` exactly once after the Phase 3b rename step. Definition results are tracked per path: a stable file can report `completed` / `defIndexUpdated: true` while a concurrently busy peer reports `pending` / `false`. This also keeps the inverted-index write lock to one batched acquisition instead of N calls.

**Concurrent safety:** `reindex_paths_sync` reuses the watcher's non-blocking `RwLock` pattern. Source parsing and Angular template I/O/tokenization happen outside the write lock; `(size, mtime, SHA-256)` fingerprints are revalidated in parallel before one atomic stable-subset apply. Raced inputs and TypeScript sources that depend on raced templates are retried once, while unrelated stable peers apply immediately. A second race returns `reindexStatus: "pending"`, `defIndexUpdated: false`, and `reindexWarning` for only the deferred paths instead of claiming completion. Transient input errors are also tracked per path, and a persistent error converges through path-aware tombstoning after three failed batches. A dedicated stress test (`test_sync_reindex_concurrent_edit_and_grep_no_deadlock` in `src/mcp/handlers/edit_tests.rs`) verifies that 20 parallel `xray_edit` calls do not deadlock against continuous `xray_grep` reads on the same file (5-second deadline).

For full parameter documentation, see `xray_help` → `parameterExamples` → `xray_edit`.

---

## Git history tools

Five MCP tools for querying git history, plus `xray_branch_status` for the current checkout. Always available — no flags needed. When the background Git cache is ready and the requested repository canonically matches the bound workspace, `xray_git_history`, `xray_git_authors`, and `xray_git_activity` use sub-millisecond cache lookups. Cache-unavailable, stale, mismatched-repo, and `noCache=true` requests fall back to Git CLI. `xray_git_diff` and `xray_git_blame` are always CLI-only.

Default cached history is intentionally direct-path, not rename-followed history. Cache-backed tools report `source="git-cache"` and identify the detected default-branch snapshot with `cacheBranch` and `cacheHead`; when no conventional default branch exists, `cacheBranch` is the fallback ref `HEAD`. Their CLI fallbacks report `source="git-cli"` and omit cache revision fields. History summaries additionally report `lineage="direct-path"`, `safeForFullHistory=false`, and `totalCommitsExact=false` for cache results. CLI history reports `lineage="follow"` and `safeForFullHistory=true`.

### Response timings

| Summary field | What it measures |
|---|---|
| `searchTimeMs` | Time inside the Git handler dispatch, including handler validation, cache work, CLI fallback, empty-result checks, and shallow-clone annotation. Present without `--metrics`, including on empty results and handler errors. |
| `elapsedMs` | Existing, path-specific timer on successful results. It measures the selected cache lookup, CLI operation, or branch-status work, not the entire handler; its boundaries vary by path. |
| `subTimings` | Individual phases of `xray_branch_status` within its `elapsedMs` window. These timings are rounded separately and need not sum to `elapsedMs` or `searchTimeMs`. |
| `totalTimeMs` | With `--metrics`, wall time from MCP tool dispatch to metrics injection, before final response rendering and transport. For a response from a Git handler, `searchTimeMs <= totalTimeMs`. |

Requests rejected before a Git handler runs (for example, strict argument checking)
retain the general dispatch diagnostics; they have no Git-specific timing.

### Parameters (shared across git tools)

| Parameter    | Type   | Required | Description |
|---|---|---|---|
| `repo`       | string | ✅ | Path to local git repository |
| `file`       | string | ✅* | File path relative to repo root (*required for `xray_git_history`, `xray_git_diff`, `xray_git_blame`) |
| `path`       | string | — | File or directory path relative to repo root. `xray_git_authors` and `xray_git_activity` accept `path` (file, directory, or omit for entire repo). `file` is a backward-compatible alias for `path` in `xray_git_authors` |
| `from`       | string | — | Start date (YYYY-MM-DD, inclusive) |
| `to`         | string | — | End date (YYYY-MM-DD, inclusive) |
| `date`       | string | — | Exact date (YYYY-MM-DD), overrides from/to |
| `maxResults` | number | — | Maximum results to return (default: 50) |
| `top`        | number | — | Maximum authors to return (default: 10, `xray_git_authors` only) |
| `author`     | string | — | Filter by author name or email (case-insensitive substring match). Available on `xray_git_history`, `xray_git_diff`, `xray_git_activity` |
| `message`    | string | — | Filter by the full commit message, including body (case-insensitive literal substring). Message-filtered history/authors/activity requests bypass the subject-only cache; diff is always CLI-backed. Available on `xray_git_history`, `xray_git_diff`, `xray_git_activity`, `xray_git_authors` |
| `noCache`    | boolean | — | Bypass the workspace cache. For `xray_git_history`, use `git --follow` to recover rename/copy lineage; for authors/activity, query Git CLI directly. Available on `xray_git_history`, `xray_git_authors`, `xray_git_activity` |
| `includeDeleted` | boolean | — | If true, restrict `xray_git_activity` results to files that are NOT in the current HEAD (i.e. deleted files). The activity list itself is unchanged — only the post-filter differs. Implementation uses a single `git ls-files` spawn (HashSet lookup), so it scales O(1) per result regardless of repo size. Available on `xray_git_activity`. |

### Cache behavior

| Scenario | Behavior |
|---|---|
| Server just started, no `.git-history` on disk | Cache builds in background (~59 sec). History/authors/activity use CLI during the build. |
| Server restart, `.git-history` exists on disk | Cache loads from disk (~100 ms) and serves eligible requests for the canonical bound workspace. |
| HEAD changed since cache was built | Cache rebuilds in background. Existing HEAD-pinning and shallow-state gates still apply. |
| Default `xray_git_history` | Fast literal-path cache lookup; rename/copy ancestry may be omitted. |
| `xray_git_history noCache=true` | Bypasses cache and uses `git log --follow` for full lineage. |
| Requested `repo` differs from the bound workspace | History/authors/activity bypass the workspace cache and use CLI. |
| `xray_git_diff` | Always uses CLI — diff data is too large and variable to cache. |
| No `.git` directory in `--dir` | Git tools return errors. No cache is built. |

### xray_git_history

Get commit history for a specific existing or deleted file. The default sub-millisecond cache indexes commits by literal path, so it may omit history before a rename or copy. Use `noCache=true` for `git log --follow`. Both followed history and `xray_git_diff` apply filters after tracing the file, even when a rename falls outside the requested dates. Dates select inclusive UTC days by commit time, while `date` in each result shows the author date. Author and full-message filters match case-insensitive literal substrings. Filtered queries count all matches before applying `maxResults`, so they can take longer on long histories. `firstCommit=true` is always CLI-only and followed.

```json
// Request
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"xray_git_history","arguments":{"repo":".","file":"src/main.rs","maxResults":3}}}

// Response (abbreviated)
{
  "commits": [
    {"hash":"commit001...","date":"2025-01-15 10:30:00 +0000","author":"Alice","email":"alice@example.com","message":"Fix null check in main"}
  ],
  "summary": {"totalCommits":1,"totalCommitsExact":false,"hasMoreCommits":false,"returned":1,"file":"src/main.rs","cacheBranch":"main","cacheHead":"snapshot456...","elapsedMs":0.15,"hint":"Fast direct-path cache; may omit history before renames/copies. Set noCache=true for git --follow.","tool":"xray_git_history","source":"git-cache","lineage":"direct-path","safeForFullHistory":false}
}
```

`summary.totalCommitsExact` states whether `totalCommits` is exact against a live Git query. Cache responses are point-in-time snapshots of the detected default branch, identified by `cacheBranch` and `cacheHead`, so their counts are snapshot-scoped and report `false`. Bounded CLI queries may also return `false` when the count is only a lower bound. `summary.hasMoreCommits` is `true` when more matching commits exist than the returned page within the reported source.

### xray_git_diff

Get commit history with full diff/patch for a specific file. Same as `xray_git_history` but includes added/removed lines for each commit. Patches are truncated to ~200 lines per commit to manage output size.

> **Note:** Always uses the Git CLI, not the cache. Xray requests each patch using the path Git followed at that commit, even when a filter excludes the rename or copy. An unchanged rename or copy can show just the transition without a text hunk.

```json
// Request
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"xray_git_diff","arguments":{"repo":".","file":"src/main.rs","maxResults":2}}}

// Response (abbreviated)
{
  "commits": [
    {
      "hash":"abc123...","date":"2025-01-15 10:30:00 +0000","author":"Alice","email":"alice@example.com","message":"Fix null check in main",
      "patch":"--- a/src/main.rs\n+++ b/src/main.rs\n@@ -10,3 +10,4 @@\n+    if value.is_none() { return; }\n"
    }
  ],
  "summary": {"totalCommits":1,"totalCommitsExact":true,"hasMoreCommits":false,"returned":1,"file":"src/main.rs","elapsedMs":1250.5,"tool":"xray_git_diff","source":"git-cli","lineage":"follow","safeForFullHistory":true}
}
```

### xray_git_authors

Get top authors for a file, directory, or entire repository ranked by number of commits. Shows who changed the code the most, with commit count and date range of their changes.

`from` and `to` include whole UTC days. For one day, set both to the same date. Both `xray_git_authors` and `xray_git_activity` reject impossible dates such as April 31. The Git CLI filters by committer time but displays author dates with their original offsets. The cache filters and displays author time in UTC, so results can differ when the two timestamps differ.

The `path` parameter (or its backward-compatible alias `file`) accepts:
- **File path:** authors for a single file (e.g., `"path": "src/main.rs"`).
- **Directory path:** authors across all files in a directory (e.g., `"path": "src/controllers"`).
- **Omitted:** authors across the entire repository.

```json
// Request — single file
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"xray_git_authors","arguments":{"repo":".","path":"src/main.rs","top":3}}}

// Request — directory
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"xray_git_authors","arguments":{"repo":".","path":"src/controllers","top":5}}}

// Request — entire repo
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"xray_git_authors","arguments":{"repo":".","top":10}}}

// Response (abbreviated)
{
  "authors": [
    {"rank":1,"name":"Alice","email":"alice@example.com","commits":42,"firstChange":"2024-03-01","lastChange":"2025-01-15"},
    {"rank":2,"name":"Bob","email":"bob@example.com","commits":17,"firstChange":"2024-06-10","lastChange":"2024-12-20"},
    {"rank":3,"name":"Carol","email":"carol@example.com","commits":5,"firstChange":"2024-09-05","lastChange":"2024-11-30"}
  ],
  "summary": {"totalCommits":64,"totalAuthors":3,"returned":3,"path":"src/main.rs","elapsedMs":0.08,"hint":"(from cache)","tool":"xray_git_authors","source":"git-cache","cacheBranch":"main","cacheHead":"snapshot456..."}
}
```

### xray_git_activity

Get activity across files in a repository for a date range. Returns a list of changed files with their commit counts. Useful for answering "what changed this week?" Date filters are recommended to keep results manageable.

`date` overrides `from` and `to`. As with `xray_git_authors`, the range starts at 00:00:00 UTC on the first day and ends at 23:59:59 UTC on the last day. For example, `to="2024-01-31"` excludes midnight on February 1.

A rename counts as a change to both the old and new paths, with or without the cache, regardless of Git's `diff.renames` setting. With `includeDeleted=true`, the old path appears if it is no longer tracked, even if the file was created before the date range.

The optional `path` parameter filters activity to a specific file or directory:
- **File path:** activity for a single file (e.g., `"path": "src/main.rs"`).
- **Directory path:** activity across all files in a directory (e.g., `"path": "src/controllers"`).
- **Omitted:** activity across the entire repository.

Path filtering uses native `git log -- <pathspec>` for efficiency — git itself filters commits at the source.

```json
// Request — whole repo
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"xray_git_activity","arguments":{"repo":".","from":"2025-01-01","to":"2025-01-31"}}}

// Request — specific directory
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"xray_git_activity","arguments":{"repo":".","path":"src/controllers","from":"2025-01-01","to":"2025-01-31"}}}

// Response (abbreviated — from cache)
{
  "activity": [
    {"path":"src/main.rs","commitCount":12,"lastModified":"2025-01-31 18:45:00 +0000","authors":["Alice","Bob"]},
    {"path":"src/lib.rs","commitCount":8,"lastModified":"2025-01-28 10:20:00 +0000","authors":["Alice"]},
    {"path":"Cargo.toml","commitCount":3,"lastModified":"2025-01-15 09:00:00 +0000","authors":["Carol"]}
  ],
  "summary": {"filesChanged":3,"totalEntries":23,"commitsProcessed":150,"elapsedMs":0.12,"hint":"(from cache)","tool":"xray_git_activity","source":"git-cache","cacheBranch":"main","cacheHead":"snapshot456..."}
}
```

### xray_git_blame

Get line-level attribution for a file or line range via `git blame`. Returns the commit hash, author, date, and source content for each line. Always uses CLI (`git blame --porcelain`).

#### Parameters

| Parameter   | Type    | Required | Description |
|---|---|---|---|
| `repo`      | string  | ✅ | Path to local git repository |
| `file`      | string  | ✅ | File path relative to repo root |
| `startLine` | integer | ✅ | First line to blame (1-based, inclusive) |
| `endLine`   | integer | — | Last line to blame (1-based, inclusive). If omitted, only `startLine` |

```json
// Request — blame lines 10-15 of UserService.cs
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"xray_git_blame","arguments":{"repo":".","file":"src/UserService.cs","startLine":10,"endLine":15}}}

// Response (abbreviated)
{
  "blame": [
    {"line":10,"hash":"a1b2c3d4","author":"Alice","email":"alice@example.com","date":"2025-01-10 14:30:00 +0000","content":"    public async Task<User> GetUserAsync(int id)"},
    {"line":11,"hash":"a1b2c3d4","author":"Alice","email":"alice@example.com","date":"2025-01-10 14:30:00 +0000","content":"    {"},
    {"line":12,"hash":"d4e5f6a7","author":"Bob","email":"bob@example.com","date":"2025-01-12 09:15:00 +0000","content":"        var user = await _repository.FindAsync(id);"},
    {"line":13,"hash":"d4e5f6a7","author":"Bob","email":"bob@example.com","date":"2025-01-12 09:15:00 +0000","content":"        if (user == null) throw new NotFoundException(id);"},
    {"line":14,"hash":"a1b2c3d4","author":"Alice","email":"alice@example.com","date":"2025-01-10 14:30:00 +0000","content":"        return user;"},
    {"line":15,"hash":"a1b2c3d4","author":"Alice","email":"alice@example.com","date":"2025-01-10 14:30:00 +0000","content":"    }"}
  ],
  "summary": {"tool":"xray_git_blame","file":"src/UserService.cs","lineRange":"10-15","uniqueAuthors":2,"uniqueCommits":2,"oldestLine":"2025-01-10","newestLine":"2025-01-12","elapsedMs":45.3}
}
```

---

## `xray_branch_status` — Branch Status

Shows whether you're on the right branch before investigating production bugs. Reports branch name, behind/ahead of remote main, uncommitted changes, and how fresh the last fetch is.

### Parameters

| Parameter | Type | Required | Description |
|---|---|---|---|
| `repo` | string | ✅ | Path to local git repository |
| `expectedRef` | string | — | Local ref, branch, tag, or commit to compare against HEAD. Resolved locally — no fetch, no checkout |

```json
// Request
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"xray_branch_status","arguments":{"repo":"."}}}

// Response
{
  "currentBranch": "users/dev/my-feature",
  "isMainBranch": false,
  "mainBranch": "master",
  "behindMain": 47,
  "aheadOfMain": 3,
  "dirtyFiles": ["src/SomeFile.cs", "src/Other.cs"],
  "dirtyFileCount": 2,
  "lastFetchTime": "2025-06-15 10:30:00 +0000",
  "fetchAge": "3 hours ago",
  "fetchWarning": "Last fetch: 3 hours ago",
  "warning": "Index is built on 'users/dev/my-feature', not on master. Local branch is 47 commits behind remote master.",
  "summary": { "tool": "xray_branch_status", "elapsedMs": 45.2 }
}
```

`dirtyFiles` contains exact file names. A renamed file is listed once, under its new path.

### Fetch age warning thresholds

`lastFetchTime` and `fetchAge` use the modification time of `FETCH_HEAD` in the
requested worktree. If that file is missing, both fields are `null` and
`fetchWarning` suggests `git fetch origin`. The tool never fetches or uses
another worktree's timestamp.

| Time since last fetch | Warning |
|---|---|
| < 1 hour | `null` (no warning) |
| 1–24 hours | `"Last fetch: 6 hours ago"` |
| 1–7 days | `"Last fetch: 3 days ago. Remote data may be outdated."` |
| > 7 days | `"Last fetch: 12 days ago! Recommend: git fetch origin"` |

---

## File not found warning vs deleted file info

The git tools distinguish two distinct cases when a file path returns 0 results:

1. **Never tracked** — the file path was never committed to git. Returns `warning` ("File never tracked in git: ..."). Likely a typo or wrong path.
2. **Deleted** — the file existed in git history but is no longer in current HEAD. Returns full history (`xray_git_history` succeeds via internal `--follow` fallback) and `info` ("... is not in current HEAD. This is NOT an error"). No `warning` is set.

When `xray_git_history`, `xray_git_authors`, or `xray_git_activity` return 0 results and the file was never tracked in git, the response includes a `"warning"` field:

```json
{
  "commits": [],
  "summary": { "totalCommits": 0, "totalCommitsExact": false, "hasMoreCommits": false, "tool": "xray_git_history", "source": "git-cache", "cacheBranch": "main", "cacheHead": "snapshot456..." },
  "warning": "File not found in git: path/to/file.cs. Check the path."
}
```

This cache-served example identifies the snapshot with `cacheBranch`/`cacheHead`; CLI fallback responses omit those fields and apply their own exactness rules. In either source, the warning distinguishes "no commits in the date range" from "wrong file path". When the file exists but simply has no matching commits, no warning is added.

---

## Branch warning

When the MCP server is started on a branch other than `main` or `master`, all index-based tool responses (`xray_grep`, `xray_definitions`, `xray_callers`, `xray_fast`) include a `branchWarning` field in the `summary` object:

```json
{
  "summary": {
    "totalFiles": 42,
    "branchWarning": "Index is built on branch 'users/dev/my-feature', not on main/master. Results may differ from production."
  }
}
```

This warning is **absent** when:
- The current branch is `main` or `master`
- The indexed directory is not a git repository
- The `git rev-parse` command fails (e.g., git not installed)

The branch is detected **once at server startup** via `git rev-parse --abbrev-ref HEAD`. Git tools (`xray_git_history`, `xray_git_diff`, etc.) do **not** include this warning because they query the git repository directly and are not affected by which branch the index was built on.

---

## Deleted files support

All three high-level git tools (`xray_git_history`, `xray_git_authors`, `xray_git_activity`) handle deleted files natively — no separate `git log --all --diff-filter=D` call is required from the LLM.

### `xray_git_history` for a deleted file

If a file was deleted at any point, `xray_git_history` still returns its full history. Internally it tries `git log --follow <path>` first; if that returns nothing AND the file ever existed in git, it falls back to `git log -- <path>` (which works for deleted files even when `--follow` would resolve to the wrong inode).

The response includes `info` to make it explicit that the empty current-HEAD presence is intentional and not an error.

### `xray_git_activity includeDeleted=true`

Use the `includeDeleted` parameter to filter activity results down to files that are not in current HEAD. Useful for answering "what was deleted in the last sprint?".

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"xray_git_activity","arguments":{"repo":".","from":"2025-01-01","to":"2025-01-31","includeDeleted":true}}}
```

Response includes:
- `summary.includeDeleted: true` (echo)
- `summary.hint`: "Filtered to deleted files only (NOT in current HEAD)"
- The activity list contains only files that no longer exist in HEAD

**Performance:** the filter uses a single `git ls-files` spawn (O(N) once) and a HashSet lookup (O(1) per file), so it does not scale linearly with the result count.

### Why no separate "deleted files" tool?

Deleted-file queries are a parameter on existing tools, not a new tool. This keeps the tool count low and removes one decision point for the LLM.

---

## Manual Testing (without AI)

```bash
xray serve --dir . --ext rs --definitions
# Then paste JSON-RPC messages to stdin:
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"xray_grep","arguments":{"terms":["tokenize"]}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"xray_callers","arguments":{"method":["ExecuteQueryAsync"],"depth":3}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"xray_definitions","arguments":{"file":["QueryService.cs"],"containsLine":812}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"xray_definitions","arguments":{"name":["GetProductEntriesAsync"],"includeBody":true,"maxBodyLines":10}}}
{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"xray_git_history","arguments":{"repo":".","file":"Cargo.toml","maxResults":5}}}
```

To check error recovery, send `{"id":8,"method":"ping"}` (missing `jsonrpc`)
and then `{"jsonrpc":"2.0","id":9,"method":"ping"}` on the same connection.
Expect Invalid Request (`-32600`) followed by the normal ping result. Invalid
JSON syntax still returns Parse error (`-32700`), and valid notifications do
not receive a reply.
