# Changelog

## Unreleased

## 0.11.0 (2026-12-24)

- **Preserve UTF-8 BOMs when editing line 1.** `xray_edit` treats an existing BOM as file metadata, so text searches operate on BOM-free content and first-line edits keep the BOM at byte zero. A leading U+FEFF in first-line edit content does not duplicate it. Result hashes and post-write verification include the BOM.
- **Speed up phrase searches in `xray grep` and `xray_grep` (#676).** Xray
  now looks up each word's prefix in the sorted token list instead of scanning
  the entire dictionary. Recent edits are included without a reindex.
- **Send startup instructions when the workspace is not known yet.** With a
  personal registration started outside a registered workspace, `serve-workspace`
  sent no MCP `instructions`. It now sends a short text: use Xray before built-in
  tools, load deferred tools before the first lookup, which tool does what, and
  when to ask about setup or use a built-in. Some hosts, including Copilot CLI by
  default, do not show server instructions to the model. Plain `serve` is unchanged.
- **State clearly when to use Xray instead of built-in tools.** The descriptions
  of `xray_grep`, `xray_fast` and `xray_definitions` now open with the built-in
  search, listing or read they replace and when a built-in is still right.
  `xray_callers` asks to be used before text search. Tool schemas and results
  are unchanged.
- **Speed up `xray_grep` `lineRegex` searches that contain a word anywhere.**
  Xray now skips files that lack the words a pattern requires, even when the
  pattern starts with something else. For example, `//\s*(TODO|FIXME)` reads
  only files with `todo` or `fixme`; previously it read every file in scope.
  Results are unchanged for indexes built with the default `--min-token-len`,
  and no reindex is needed. Patterns with `Σ` no longer miss words where it
  lowercases differently (`ς` at the end of a word). Every alternative of a `|`
  needs a word of at least 3 characters. Patterns that need more than 256
  different words read every file in scope. Very common words are ignored in
  small scopes, where looking them up would take longer than reading the files.
- **Resolve C# extension calls using source imports.** Downward call trees use
  enclosing namespaces and `using` / `global using` directives to select applicable
  extension methods. If source evidence is missing, the previous fallback remains.
- **Find C# calls through fields declared in another partial class file.**
  `xray_callers` now follows direct field calls across indexed parts of the same
  top-level, non-generic class without a primary constructor. Conflicts and
  possible shadowing prevent exhaustive claims. Older definition indexes rebuild
  on upgrade (version 20).
- **Report what each source-body page actually delivers.** Definition and caller
  responses account for the requested lines, including doc comments, and
  distinguish line and byte limits from an intentional slice (#425).
- **Handle a final 10 MiB MCP request without a newline.** The shared proxy
  now returns the reply and exits when the client closes stdin, matching
  standalone mode (#629). A client-supplied newline still counts toward the limit.
- **Find C# extension callers with attributes or a line break before `this`.**
  Class-filtered upward `xray_callers` queries now find receiver-style calls in
  both cases (#569). Xray rebuilds older definition indexes on upgrade (version 19).
- **Ignore comments in C# generic method lists.** `Run<int /* c */>(1)` now
  selects `Run<T>` rather than `Run<T, U>`. Comments in method type parameters
  no longer change the `symbolId` (#611). Definition indexes rebuild on upgrade
  (version 18). Use `xray_definitions` to refresh saved IDs for affected
  declarations: an old ID may now refer to a different overload.

- **Find C# calls on method declaration lines.** Upward `xray_callers` queries
  now find `Run() => Run(1)` when searching for `Run(int)`, without treating
  the declaration itself as a call (#605).

- **Find Angular route, bootstrap and host-page roots of a component.** Upward
  `xray_callers` on a component class or selector now also lists typed
  `Routes` / `Route[]` entries, `provideRouter`, `RouterModule.forRoot` /
  `forChild`, `loadComponent`, `bootstrapApplication`, `@NgModule` `bootstrap`
  and custom elements in HTML pages that no component owns (#424). Each root
  reports `nodeKind`, `evidenceKind`, `source` and the resolved `target` class.
  Dynamic or unresolvable references, including a route `component`, route
  `children` or `@NgModule` `bootstrap` that a later object spread, computed
  key or computed method/accessor name may replace, make the result partial
  instead of being guessed.
  Scope filters apply before ambiguity, and same-selector components or host
  pages too large to scan are reported as partial. Host pages are scanned only
  when `--ext` includes `html` or `htm` with `ts` or `tsx`; otherwise
  `summary.angularHostMarkupIndexed` is `false`, which means "not scanned", not
  "no host". Those pages count as definition index files but add no symbols.
  Existing template parents are unchanged. Definition indexes rebuild on upgrade
  (version 27).

- **Keep possible C# overloads when an argument type is unknown.** `xray_callers`
  no longer confirms a call based on one exact argument when another argument
  could select an overload that requires a conversion (#585).

- **Navigate static TSX component relationships.** `xray_callers` follows
  proven JSX component bindings up and down, with opening-tag locations and
  canonical TypeScript IDs. Intrinsics and fragments are not calls; lazy and
  other unsupported bindings are reported as unresolved, not guessed.
  Definition indexes rebuild on upgrade (version 25, #407).

- **Exclude the next midnight from Git date ranges.** `xray_git_activity`
  and `xray_git_authors` now stop at 23:59:59 UTC on the last requested
  day when using the Git CLI. A commit at midnight the next day no longer
  inflates activity counts or changes author rankings. Both tools reject
  impossible dates rather than letting Git roll them into the next month (#617).

- **Separate Git handler time from MCP dispatch time.** All Git tools report
  their own `searchTimeMs`, including on empty results and handler errors.
  `--metrics` still adds `totalTimeMs`, and existing Git timing fields are
  retained (#396).

- **Open definition records directly from an auto-summary.** Replay
  `resultStatus.page.nextArgs` to get the first record page with the same
  filters and page size, then follow the usual cursors until the last page
  ([#408](https://github.com/pustynsky/xray/issues/408)).

- **Show patches under historical filenames.** `xray_git_diff` now returns
  earlier edits across renames and copies recognized by Git, even when filters
  hide the transition ([#548](https://github.com/pustynsky/xray/issues/548)).

- **Preserve matching `xray_grep` previews when responses are truncated.** An
  oversized line no longer blanks every preview. The response keeps matching
  lines that fit, reports preview loss, and preserves result totals and
  pagination ([#604](https://github.com/pustynsky/xray/issues/604)).

- **Remove unused Roo Code assets.** Removed repository rules, the old Roo
  transcript analyzer, and the manual setup example. The installer's
  `-EnableRoo` compatibility switch remains a no-op; MCP behavior is unchanged.

- **Preserve TypeScript optional member metadata (#412).** Definitions retain
  `?` in signatures and report `optional` for marked members and zero-based
  `optionalParameters` for marked parameters, independently of `null` or
  `undefined` in the type. Definition index v22 rebuilds older caches.

- **Preserve exact Unicode spelling in XML suffix lookup.** `xray_definitions`
  now resolves unique XML basenames and path suffixes from the definition index's
  file list with exact non-ASCII spelling, while still ignoring ASCII case (#477).

- **Check C# static method owners even for exact argument matches.** `xray_callers`
  no longer reports an unrelated static method just because its parameters match.
  A possible instance call through an unproven name stays ambiguous (#584).

- **Shorten repeated MCP guidance.** Initialization, tool descriptions and
  follow-up hints now repeat fewer instructions. Read known symbols directly
  or batch compatible reads; `xray_help` remains optional (#533).

- **Read `xray_fast` counts directly.** With `countOnly: true`, the top-level
  `count` mirrors `summary.totalMatches`, including zero. `files` stays empty
  and normal list responses are unchanged (#392).

- **Require every condition in `xray grep --all`.** Multiple tokens matching one
  substring or regex no longer stand in for a missing condition. A single token
  can still match several conditions (#468).

- **Portable MCP process CI:** Windows and Ubuntu require eight lifecycle
  scenarios to pass, including cache recovery, graceful shutdown persistence,
  watched directory changes, and two-client edit consistency.
- **Windows symlink regression tests:** Local runs report missing symlink
  capability without hiding other fixture errors. Windows CI requires both
  real CLI traversal scenarios to pass.

- **Find earlier commits across renames.** `xray_git_history` with `noCache=true`
  and `xray_git_diff` now follow the file before applying dates, author, message
  and result limits ([#547](https://github.com/pustynsky/xray/issues/547)).

- **Count both paths of a rename in `xray_git_activity`.** Uncached queries now
  include the old path just like cached queries, regardless of `diff.renames`.
  This keeps renamed paths visible with `includeDeleted=true` when they are no
  longer tracked ([#544](https://github.com/pustynsky/xray/issues/544)).

- **Keep Git diagnostics out of setup results.** Git tracing no longer changes
  setup paths or tracked-file checks. Failures in those checks still report
  Git's exit code and diagnostic ([#553](https://github.com/pustynsky/xray/issues/553)).

- **Keep MCP configs local across Git worktrees.** Uninstalling Xray in
  one worktree no longer exposes another worktree's CLI or VS Code config
  to `git add` ([#552](https://github.com/pustynsky/xray/issues/552)).

- **Handle non-ASCII Git paths in PowerShell setup.** Setup, restore, and
  uninstall now resolve repository and worktree paths regardless of the console
  code page, without changing its encoding ([#554](https://github.com/pustynsky/xray/issues/554)).

- **Accept `yes` in setup prompts.** Single-repository and bulk setup accept
  `y` and `yes` regardless of case or surrounding whitespace, without changing
  prompt defaults or non-interactive approval ([#555](https://github.com/pustynsky/xray/issues/555)).

- **Report fetch age in linked Git worktrees.** `xray_branch_status` now reads
  the requested worktree's `FETCH_HEAD` instead of incorrectly reporting it
  missing ([#546](https://github.com/pustynsky/xray/issues/546)).

- **Keep watched searches consistent after directory moves and deletions.** Directory
  notifications update affected content and definitions, including caller paths, even
  with periodic rescans disabled. Existing workspace exclusions still apply.
- **Avoid false empty caller results at startup.** `xray_callers` now returns
  `INDEX_BUILDING` until both the definition and content indexes are ready.
  Check `xray_info` and retry the same request once both are ready (#609).

- **Resolve local TypeScript imports in `xray_callers`.** Aliased, default,
  and namespace calls follow relative paths, project path mappings, and barrel
  re-exports to the original callable. Unresolved or ambiguous imports report
  typed diagnostics rather than guessing a same-named target (#403).
- **Faster, safer interface searches in `xray_callers`.** With `direction=up`,
  a widely implemented interface could take minutes to search or crash the
  server even at `depth=1`. The search now visits each interface once per
  expansion, including interfaces reached through another implementation
  (#596). For an exact C# `symbolId`, it also excludes calls known to target
  a different overload while keeping uncertain matches (#610). Calls through
  a base class no longer resolve to a method that hides it with `new`.

- **Clarify recovery after an `xray_edit` error.** MCP guidance now explains
  that a batch can leave some files changed and what to check before retrying.
  Write behavior is unchanged ([#594](https://github.com/pustynsky/xray/issues/594)).

- **Reply to malformed MCP requests.** Xray returns JSON-RPC Invalid Request
  (`-32600`) instead of dropping invalid request structures, and continues
  handling messages in the same session ([#478](https://github.com/pustynsky/xray/issues/478)).

- **Keep requests after an oversized MCP message.** Xray no longer drops the
  next request when the size check already read the newline, or ends the session
  when a read splits a UTF-8 character in the discarded message
  ([#479](https://github.com/pustynsky/xray/issues/479)).

- **Clean up Git-history caches and abandoned staging files.** `xray cleanup`
  now removes owned Git-history caches and their metadata in both cleanup modes.
  Orphan cleanup also reclaims old staging files for all four index types while
  preserving current staging files from live or unknown writers
  ([#524](https://github.com/pustynsky/xray/issues/524)).

- **Preserve TypeScript overload declarations.** Method and constructor signatures
  remain individually navigable and link to their implementation when present.
  Caller trees use the implementation body and filter known incompatible calls
  against the declared signatures. Definition index v23 rebuilds older caches. (#406)

- **Keep callers behind a C# overload.** With a `symbolId` and `direction=up`,
  `xray_callers` could stop at an overload of the requested method, or at a method
  of another class with the same name, leave out its callers and still report a
  complete answer. For example, the chain `Go()` -> `Run()` -> `Run(int)` ended at
  `Run()`. Most of these callers are now shown, and below the first level calls that
  certainly go to another overload are no longer listed under the wrong one
  ([#597](https://github.com/pustynsky/xray/issues/597)). Other C# callers below
  the first level are still searched by class and method name. A comment between
  call arguments no longer counts as an argument, which could hide the call or show
  it under another overload. The definition index is rebuilt once after the update.

- **Separate callers with the same name and line.** When two methods in different
  files had the same class name, method name and start line, `xray_callers` showed
  only one of them, listed the call lines of both under it, and still reported a
  complete answer. Each method is now a separate node with its own file and call
  lines, also with `direction=down`
  ([#589](https://github.com/pustynsky/xray/issues/589)). Deeper levels of
  `direction=up` in C# are still searched by class name, so they appear under only
  one of these methods, unless they share their name with a requested `symbolId`.

- **Exact TypeScript callable targets.** Copy a `ts:v1` ID from
  `xray_definitions` or an ambiguity candidate into `xray_callers.targets`.
  IDs distinguish the declaring module, callable owner and signature without
  depending on line numbers or whitespace. Definition caches rebuild to v24;
  existing C# IDs are unchanged (#404).
- **Stable candidates for ambiguous C# calls.** `xray_callers` shows at most 10
  candidates of an ambiguous call, but did not say when it left some out, and
  `direction=down` could show a different set after the index was rebuilt
  ([#586](https://github.com/pustynsky/xray/issues/586)). Candidates nearest to
  the caller now come first, in the same order every time, for both directions.
  New fields `totalCandidates` and `candidatesTruncated` show whether the list is
  complete.

- **Preserve concurrent edits during full index rebuilds.** A watched server can
  reconcile edits made after the builder read a file. A superseded content
  rebuild cannot overwrite a newer index or its cache
  ([#550](https://github.com/pustynsky/xray/issues/550)).

- **Speed up repeated extension-scoped exact-token searches.** The server
  reuses file membership and coverage for the most recent eligible extension
  scope until either index changes. Results and coverage warnings are unchanged
  ([#397](https://github.com/pustynsky/xray/issues/397)).

- **Avoid full substring-index rebuilds after small saves.** Watcher updates and
  `xray_edit` keep the index ready when only occurrences change. Small vocabulary
  changes are searchable immediately, including by `lineRegex`. Substring searches
  merge new matches without re-sorting the full result set. Larger batches
  still use the background rebuild. Existing caches remain compatible
  ([#567](https://github.com/pustynsky/xray/issues/567)).

- **Find C# calls whose arguments need a conversion.** `xray_callers` with
  `direction=down` returned no callee for `Log("text")` when the method was
  `Log(object value)`, and claimed the answer was complete. The same happened
  with numeric conversions, base types and interfaces, and such calls were
  missing from `direction=up` with a `symbolId`
  ([#568](https://github.com/pustynsky/xray/issues/568)). A single possible
  method of the receiver's class is now resolved, and several are reported as
  ambiguous. `Name.Method()` no longer leads to a method of another class when
  the class `Name` accepts the call. The base type in
  `record Item(int Id) : Base(Id)` is now indexed as `Base` instead of
  `Base(Id)`, so searches by base type find the record. The definition cache is
  rebuilt once after the update.

- **Find C# extension methods called on a value.** `xray_callers` with
  `direction=down` returned no callee for `text.Target()` and claimed the answer
  was complete. The same calls were missing from `direction=up` with a `symbolId`
  ([#564](https://github.com/pustynsky/xray/issues/564)). The receiver now binds
  to the `this` parameter: through its own type, indexed base types and
  interfaces, common .NET collections, or a type parameter. Applicable indexed
  instance methods win. When the index does not show whether the receiver or an
  argument converts, the call is reported as ambiguous. When the receiver type
  is unknown, the name and the arguments decide. The definition cache is rebuilt
  once after the update.

- **Do not treat a C# parameter as optional because of its attribute.** `=` in
  `[Range(Min = 1)] int x` was read as a default value, so calls without this
  argument matched
  ([#565](https://github.com/pustynsky/xray/issues/565)).

- **Keep the full name of the first changed file in `xray_branch_status`.** When
  the first entry of `dirtyFiles` was changed but not staged (for example,
  modified or deleted), its first letter was cut off: `HANGELOG.md` instead of
  `CHANGELOG.md`.

- **Find C# calls that `xray_callers` missed because of argument modifiers or
  names.** Calls to `in` and `ref readonly` parameters now match every call form
  C# accepts, including no modifier
  ([#480](https://github.com/pustynsky/xray/issues/480)). Named arguments match
  parameters regardless of the `@` prefix
  ([#481](https://github.com/pustynsky/xray/issues/481)). The words `ref`, `out`
  and `in` inside strings, LINQ queries and default values are no longer read as
  modifiers. The definition cache is rebuilt once after the update.

  An argument without a modifier selects `M(int)` over `M(in int)`, as in C#.
  `symbolId` changes for methods whose parameter text contained one of these
  words outside a modifier.

- **Report exact file names from Git.** `xray_git_activity` without the cache no
  longer returns quoted and escaped names for non-ASCII files or drops leading
  and trailing spaces, so `includeDeleted` no longer lists such live files as
  deleted
  ([#471](https://github.com/pustynsky/xray/issues/471)). `dirtyFiles` in
  `xray_branch_status` also uses exact names and lists a renamed file once, under
  its new path, instead of `old -> new`.

- **Support SHA-256 repositories in `xray_git_blame`** ([#475](https://github.com/pustynsky/xray/issues/475)).
  Blame returned an empty successful result there. Output that cannot be parsed
  is now reported as an error.

- **Update vulnerable dependencies.** Upgrade `serde_json` to 1.0.157 and `url` to
  2.5.9 to resolve RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659 and
  RUSTSEC-2026-0592. Replace the yanked `pin-project-lite` 0.2.16 with 0.2.19.

- **Combine substring and literal phrase terms in `xray_grep` AND queries** ([#391](https://github.com/pustynsky/xray/issues/391)). Mixed OR and AND requests now report the matching mode of each term in `execution.perTermModes`. Single-mode matching is unchanged.
- **Avoid a global trigram rebuild for narrowly scoped substring searches** ([#398](https://github.com/pustynsky/xray/issues/398)). Selective `ext=` and `dir=` queries can search the current tokens while trigrams are dirty or rebuilding. Broad scopes and line-regex searches keep their existing rebuild behavior.

- **Keep missed definition updates eligible for reconciliation.** Watcher batches
  and synchronous edits publish changed definitions without moving the full-scan
  watermark past other files' edits. A periodic rescan can repair definitions
  and callers even when grep is already current.
- **Report definition snapshot freshness in MCP.** Index-backed `xray_callers`
  and `xray_definitions` responses report `resultStatus.indexGeneration` and
  return partial results while observed updates have not been applied or a
  known definition input remains unavailable. (#410)

- **Update the rustix dependency.** Upgrade transitive `rustix` to 1.1.6 and its
  required `linux-raw-sys` dependency to 0.12.1 to resolve RUSTSEC-2026-0486.

- **Install with empty MCP configuration files.** Treat empty or whitespace-only
  MCP configs as empty objects with a warning, preserving original backups.
  Workspace restore retains the backup bytes, including BOM and encoding.
  Malformed nonempty JSON and non-MCP files remain strictly validated.
  Installation examples now show `-UserMcp -EnableCopilotCli` for CLI-only users
  without reading or writing personal VS Code configuration.

- **Recover definition indexing after interrupted parses.** Reset reused C#,
  TypeScript/TSX and Rust parsers before each independent document so a timeout
  cannot leak the previous file's nodes into the next file or discard an entire
  worker chunk through a buffer-bounds panic. Definition-cache version 13 and later reject
  older caches, including zero-panic caches that may contain mixed-source results;
  definitions-enabled serve startup rebuilds and persists fresh results without
  changing source files. Existing timeout, size-limit and skipped-file behavior
  remain unchanged; see [definition-cache recovery](docs/storage.md#definition-cache-recovery).

- **Rebuild substring indexes after watcher updates (#399).** File saves and
  `xray_edit` share a background rebuild that waits for quiet between actual
  file events, not just watcher batches. Continuous saves allow one background
  attempt per 30 seconds. Wide searches can still rebuild on demand, and
  checkpoints stay dirty until publication.

- **Report per-file coverage for all three indexes (#409).** `xray_info` now
  distinguishes published content, definition, and file-list membership from
  readiness, exclusion rules, and current read errors. Existing fields and
  hidden-file policy are unchanged, and the request does not build indexes.

## 0.10.1 (2026-11-07)

- **Clarify source-reading guidance.** Read identified symbols directly; use
  metadata maps only when discovery is needed. Tool descriptions, instructions,
  help and hints distinguish definition bodies from files, line caps from byte
  budgets, and list continuation from versioned body coverage. Navigation is
  optional and batching preserves target identity. Defaults, query generation,
  response algorithms and parameter schema structure are unchanged.

## 0.10.0 (2026-10-31)

- **Suggest MCP updates without delaying initialization.** Background anonymous
  HTTPS checks use a shared daily stable-release cache and a one-hour failure
  cooldown. `xray_info.softwareUpdate` reports disabled, checking, up-to-date,
  available, or failed checks. A bounded one-time tool-response hint offers a
  trusted release link and a version-pinned manual Windows update-script link,
  including during first-use workspace setup. The MCP server never downloads
  updates, runs scripts, or replaces executables. `XRAY_CHECK_UPDATES=0` disables
  checking; `XRAY_UPDATE_REPOSITORY=owner/repo` configures the release source.

## 0.9.6 (2026-10-31)

- **Find Rust calls inside Tokio select and expression macros.** Explicit futures,
  guards, and nested `spawn` / `async move` handlers retain their enclosing function
  and callable-name source lines in both caller directions, including split-line
  method chains. Unindexed nested callable bodies report explicit analysis gaps.
  Rust UP requires call-site evidence
  rather than treating comments, strings, or variable names as calls. Unknown
  macro payloads and bounded-analysis gaps make affected single/batch results
  explicitly partial and non-exhaustive. Definition-index format v12 invalidates
  stale pre-fix call-site caches automatically.

- **Set up unregistered workspaces on first MCP use.** Personal `serve-workspace` registrations keep an unknown workspace available through `xray_setup`, which proposes installer-compatible extension settings and requires a separate explicit confirmation before atomically creating its profile. Workspace discovery uses MCP roots or a Git ancestor of the client's launch directory, never an arbitrary host directory. Optional pre-initialize client probes (including Agent Host's `server/discover`) receive normal JSON-RPC errors instead of terminating bootstrap; pings remain available. The connection then joins the existing shared backend; clients wait for authoritative `xray_info` readiness before searching. Existing profiles and installer registrations remain unchanged.

- **Keep PowerShell open after inline setup.** The installer returns to its caller instead of exiting PowerShell.

- **Compact README.** The README now keeps the overview, benchmarks, scenarios, quick start, feature summary, and documentation map. Detailed installation variants live only in the [Installation guide](docs/installation.md); build-from-source, Cargo feature flags, testing, and dependencies moved to the new [Development guide](docs/development.md); response delivery, workspace-switch build status, exact `paramCount`, and `xray_edit` path scope moved to the [MCP server guide](docs/mcp-guide.md).

- **Update only the Xray executable without prompts.** `setup-xray.ps1 -UpdateOnly` downloads and validates the latest GitHub release, stops only processes running from the selected installation directory, and replaces `xray.exe`. No repository path or `-Force` is required; MCP registrations, workspace profiles, trust, and Git settings remain unchanged. Restart affected MCP connections afterward.

## 0.9.5 (2026-10-28)

- **Wait for index builds before filesystem reconciliation.** The event watcher and periodic rescan now wait for both initial builds to finish, including failure or disabled definitions, and for active companion builds on workspace switches. Slow builds warn after five minutes instead of bypassing the startup barrier and reprocessing the whole workspace. The first periodic interval starts after build completion, and workspace changes cancel pending waits. Definition companion builds release ownership even on panic. Query readiness and cache formats are unchanged.

- **Resolve PowerShell filesystem drives during setup.** Repository and installation paths now use their backing filesystem paths before config reads, Git calls, and MCP registration. Session-only drive aliases no longer cause setup to fail when PowerShell can see a config but .NET cannot open its alias path.

## 0.9.4 (2026-10-23)

- **Mark unverified TypeScript member targets non-exhaustive (#394).** MCP caller graphs retain query-time evidence for eligible targets rejected because receiver or indexed-owner identity is unavailable. Relevant UP/DOWN, recursive, batch, and zero-node results report `unverified_typescript_member_target` with partial/non-exhaustive status instead of silently claiming completeness. Evidence follows explicit query scope, survives upward lexical class pruning, and counts indexed call ordinals once per graph without inventing edges. Known-owner mismatches, built-ins, absent candidates, existing exact-edge resolution, parser normalization, and persisted cache formats remain unchanged.

- **Load coherent cache snapshots during replacement (#467).** Content and definition loaders now retain one opened file across version checks, format dispatch, and all header/shard reads. Parallel shard decoding uses bounded, independent positioned reads on Windows and Unix, preventing a successful mixture of one generation's file table and another's entries. An in-flight load may return the complete older snapshot; subsequent loads see the replacement. Existing errors, version checks, legacy LZ4/plain bincode support, cache formats, and shard ordering are preserved. This does not repair caches already corrupted before loading.

- **Preserve token regex syntax and whole-token alternatives (#470, #473).** CLI and MCP no longer lowercase regex source or merge differently spelled regex conditions. Identical sources are deduplicated; matching remains case-insensitive by default with inline flag overrides. Every alternative is anchored as a whole indexed token without renumbering captures. Invalid source remains an explicit error, including dangling escapes, and extended-mode trailing comments remain supported. Diagnostics retain the executed source. Literal/phrase normalization, raw-line `lineRegex`, cursor identity, CLI delimiters, and cache formats are unchanged. Overlapping-pattern AND accounting remains a separate known limitation (#468).

- **Avoid redundant MCP content reindex builds (#507).** Content reindexing now uses the same trimmed, lowercase extension key for cache lookup, discovery, both builder paths, and post-save reload, including configured defaults. Uppercase or padded requests no longer cause an unnecessary second build after a successful save. Extension order and duplicates, empty-segment rejection, cache formats, and recovery behavior are unchanged. Definition reindexing already uses a normalized build/reload key (#503).

- **Report CLI phrase read failures (#508).** Phrase verification now fails with a contextual I/O error and exit code 1 for any unreadable filtered candidate, including deleted files, sharing violations, and files exceeding the shared read-size limit. Verification and source display use the indexer's common decoder: BOM-marked UTF-16LE/BE and UTF-8 are supported, and invalid UTF-8 is decoded lossily with replacement characters rather than treated as a read error. Every candidate is verified before emitting results, regardless of count/display limits. Source-display reread failures also fail without a final success summary; earlier source records may remain on stdout. Genuine zero matches and ordinary indexed-token search retain their existing behavior; previews remain best-effort and now share the same decoder.

- **Fix #503: validate definition reindex extensions before mutation.** `xray_reindex_definitions` rejects empty comma segments and configurations with no compiled bulk-definition parser (including XML-only scopes), without changing the workspace, live index/readiness, or persisted cache. Effective defaults are validated too; omitted/null/empty/blank-only arrays retain the definition-parser fallback. Trimmed, lowercase extensions are shared by build/save/reload, preserving mixed unsupported entries, order, and duplicates. Valid zero-file/zero-definition scopes still succeed.

- **Clarified agent review and release workflows.** Review skills now identify the exact diff scope, distinguish defects from validation blockers, and include uncommitted fixes in follow-up reviews. Release instructions are self-contained and verify published artifacts against clean tagged builds. Exploration budgets and reviewer delegation avoid redundant work without weakening tool or installer safety boundaries.

- **Normalized CLI grep extension filters (#502).** Supplied comma-separated extensions are now trimmed and lowercased once, then applied consistently during index selection, token scoring (exact, substring, regex), and phrase candidate filtering. Padded, mixed-case, and duplicate extensions work without inflating results or counts. Empty entries remain invalid; omitting the filter still searches all indexed extensions. Query filters do not narrow the selected index's persisted extensions or rebuild settings.

- **Preserved CLI traversal scope on expiry (#504).** File and content indexes now persist `hidden` and `no_ignore` alongside the existing `respect_git_exclude` setting. Automatic `fast`/`grep` rebuilds retain those settings, the selected content extensions, and the configured age. File format is now v3 (was v2); content format is v5 (was v4), including production sharded heads. Existing incompatible or corrupt caches are not silently overwritten by CLI queries: rebuild explicitly with `xray index -d ROOT` / `xray content-index -d ROOT -e EXTENSIONS`, deliberately including or omitting `--hidden` and `--no-ignore` for the desired scope. Compatible exact/superset caches are still tried before reporting an error; a missing cache and a valid empty index retain their normal behavior.

- **Resumed superseded content builds (#506).** A single content worker now follows the latest workspace after stale results or errors, including cold startup, without publishing outgoing or ABA-generation results or starting duplicate builders. Latest cache publications win. Current-workspace build failures are reported as `INDEX_BUILD_FAILED` and `xray_info` content status `failed`, with an explicit `xray_reindex` retry hint; polling alone does not retry failures. Primary reindex publication and rollback no longer overwrite newer roots bindings. Empty content indexes remain ready.

- **Completed workspace switches consistently (#505).** Roots-driven reindexing (including symlink/junction roots) and definition reindexing now retarget watchers and periodic rescans, refresh companion indexes and Git state, and reject stale worker mutations and saves. Definition reconciliation accepts canonical aliases of the same root without accepting a different workspace. Pinned-workspace rules remain unchanged. After updating an affected server, restart it and run both `xray_reindex` and `xray_reindex_definitions` to rebuild contaminated caches.

- **Fixed CLI grep without an extension filter (#499).** `xray grep` now reuses an existing content index before trying to build one, keeps its original extensions when rebuilding, and ignores legacy caches with empty extension configurations. Without a usable index or `--ext`, it reports an indexing hint instead of creating an empty cache. Blank extensions and empty comma-separated entries are rejected; valid zero-match and zero-file scopes remain supported.

- **Normalized Windows path separators in grep and caller filters (#498).** MCP grep `file`/`exclude`, MCP callers `excludeFile`, and CLI grep `--exclude`/`--exclude-dir` now treat `\` and `/` alike, including mixed-separator relative and absolute paths. Existing substring matching and scope-status behavior are unchanged. Caller regression expectations follow host-native filename display on Windows and Unix.

- **Made the cross-client setup regression work with Windows PowerShell's input encoding.** The test sends MCP requests as UTF-8 without a BOM and restores the host's original encoding afterward.

- **Aligned Git settings across MCP hosts during setup.** Personal and workspace-local installations now pin `safe.bareRepository=explicit`, `credential.interactive=never`, and `core.fsmonitor=false` in both selected Xray registrations. Repeat and bulk setup migrate existing entries, preserve other environment variables and ordered additional Git overrides, and refuse conflicting or malformed overrides without disclosing values. Restart all Xray MCP connections after updating; the backend's compatibility guard remains unchanged.

- **Limited bulk repository discovery to five levels.** Setup treats `-Root` as depth zero, includes checkouts at depth five, and does not list their children. The startup message shows the limit. Pass a deeper `-Root` to reach checkouts outside that range.

- **Made bulk setup progress visible.** Repository-directory setup reports the discovery phase, current path and counters, then the current repository during configuration checks and application. Plain-text messages remain available without progress-bar rendering. Optional `-ExcludeDirectory` name/wildcard masks prune matching child trees before inspecting their contents, without changing default selection.

## 0.9.3 (2026-10-21)

- **Added repository-directory setup and migration.** `scripts/setup-xray-repos.ps1 -Root C:\Repos` plans personal MCP setup only for previously configured checkouts; `-IncludeNewRepos` also enrolls new ones. The script reuses the existing installer, preserves supported per-repository serve arguments and managed client fields, skips conflicting configurations with a nonzero exit code, and downloads the shared executable only once. `-DryRun` does not write, download, rename profiles, or stop processes. `-Force` approves the plan, while stopping processes for binary replacement requires separate `-KillRunning` consent.

- **Fixed cross-client workspace backend conflicts from Git credential prompts.** VS Code and Copilot CLI/SDK can share a backend when `GIT_ASKPASS` or `GIT_TERMINAL_PROMPT` differs, is empty, or is absent. These MCP-host prompt controls no longer participate in compatibility; Git configuration, repository, index and object-path settings still do, and environment values remain hashed rather than disclosed. The backend's inherited Git environment is unchanged. Apply this native fix by updating the executable and restarting existing connections.

- **Made workspace profile directories readable.** Personal MCP setup uses names such as `c_repos_myproject-22bf3ee8f773` instead of a full path hash. Repeat setup renames only the selected workspace's old directory, preserving its contents and backups without changing shared registrations or other workspace profiles. Restore migrates the directory too and can recover malformed or missing current JSON from a valid matching backup. Uninstall and dry-run handle old or malformed profiles without creating replacements, and an unused malformed backup does not block setup. Repeated checks warn once per unchanged malformed file; ordinary setup refuses a malformed current profile without overwriting its good backup. Conflicting profiles and mismatched roots are refused rather than overwritten.

## 0.9.2 (2026-10-20)

- **Clarified installation, updates, and migration.** Quick-start examples select personal MCP explicitly and explain that personal mode always includes CLI/SDK for Agent Host, even with `-EnableVSCode`. The update guide distinguishes repeat setup, one-time workspace migration, and binary-only replacement, uses the actual default installation path, and explains shared-process shutdown, extension selection, and post-update verification.

- **Hardened MCP restore and uninstall.** Setup rejects simultaneous `-Restore -Uninstall`, including with `-DryRun`, before writing files. Personal uninstall checks that the config text still matches the entry whose ownership was approved, preserving concurrent replacements, unrelated server edits, and deleted configs without creating a backup.

- **Prevented mixed-scope MCP registrations during upgrades.** Workspace setup and restore now stop before writing files when a personal Xray registration exists in Copilot CLI/SDK or the selected VS Code profile. They explain how to update or explicitly migrate with `-UserMcp -MigrateLegacy`, rather than recreating a workspace entry that can override personal setup. Other MCP servers are preserved, and workspace uninstall remains available.

- **Added personal MCP setup with workspace-specific profiles.** `setup-xray.ps1 -UserMcp` registers one native `serve-workspace` launcher in personal Copilot CLI/SDK and VS Code configurations, keeping each repository's settings under the installation directory instead of changing tracked workspace MCP files. Personal entries contain no workspace variables or pinned `cwd`, so VS Code can forward them to the Copilot harness. Profiles resolve from the session launch directory, or a single MCP `roots/list` result when a client starts outside the workspace, and use the existing shared backend. Unknown or ambiguous roots fail explicitly. Migration requires consent and refuses genuine tracked Xray entries; verified local Git-filter overlays can be removed without writing the index. Uninstall preserves other workspaces and the shared executable. Legacy workspace-local installation remains the default.

- **Missing explicit `--dir` no longer wedges the server.** A missing directory or a path to a file now leaves the workspace unresolved instead of pinning it and attempting to build indexes. Earlier versions could leave tools returning `INDEX_BUILDING` indefinitely while `xray_reindex dir=...` refused to switch workspaces; shared-backend startup could instead exit during path resolution. Tools now report `WORKSPACE_UNRESOLVED` with the invalid path, and clients advertising roots receive a `roots/list` request. Bind a valid root and reindex, or call `xray_reindex dir=<path>` directly to recover without restarting. Failed recovery attempts restore the previous workspace status, so another invalid path does not turn `WORKSPACE_UNRESOLVED` into a misleading `INDEX_BUILDING`. Invalid paths use a private server before shared-backend path resolution; existing explicit directories remain pinned.

## 0.9.1 (2026-10-20)

- **Keep idle workspace backends alive for 10 minutes by default.** After the last client disconnects, the default shutdown delay is now 600 seconds instead of 60. Explicit `XRAY_BACKEND_IDLE_SECONDS` overrides (1 to 3600 seconds) are unchanged. This does not change recovery when a Windows host terminates the backend's process group.

- **Stopped Git console windows flashing from the Windows MCP backend.** Runtime Git commands, including startup branch detection, history-cache builds and live Git tools, now use `CREATE_NO_WINDOW`. The PID probe uses the same background command helper. Captured stdout/stderr and exit-status handling are unchanged. A Windows regression runs a child from a detached parent and verifies that no console is allocated while both output streams remain readable; an explicit completion marker prevents a renamed or missing inner test from passing silently. Clippy rejects direct runtime `Command::new` calls outside the background helper and explicitly documented launcher exceptions.


- **Shared indexes across MCP clients for explicitly selected workspaces.** `xray serve --dir <path>` now automatically starts or connects to one backend per canonical workspace, with a shared index set, watcher and cache persistence. Compatible clients keep separate MCP sessions; conflicting configurations are rejected while sessions are active. An idle backend can be replaced immediately when all clients restart with a new configuration. Closing a proxy drains its pending responses and closes its stdio handles without stopping other clients, including on Windows. Backends save and exit after an idle timeout. `--standalone` retains private serving, and dynamic `--dir .` binding remains private. Windows hosts that prohibit breakaway now launch the shared backend within their permitted process group instead of refusing startup. Surviving proxies restore one backend and their MCP initialization after that group is terminated, keeping their client connections open; tool calls with lost responses return an explicit unknown-outcome error and are not replayed. Positive Windows lifecycle tests run inside restricted jobs in normal Cargo/CI runs, including termination of the first client's entire job and loss of an already-applied edit's response. Fresh backends cannot be retired by incompatible clients before their first session.

## 0.9.0 (2026-10-16)

- **Kept watcher filters aligned with reindexed content.** Reindexing with a different extension set now restarts the watcher even within the same workspace. Watcher events, startup reconciliation, and periodic rescans use the live content extensions rather than the startup configuration. In-flight batches and reconciliation snapshots cannot apply an outgoing extension scope to the replacement index. Definition filters remain independent, and cache formats are unchanged.

- **Kept background definition builds bound to the current workspace.** Startup and cross-workspace workers now reject an outgoing build at publication, including switches away and back to the same path. The worker builds the latest workspace instead of leaving it pending, and does not overwrite an index loaded from the new workspace's cache. Ready/building flags change under the same workspace guard as publication. Cache formats are unchanged.

- **Fixed regex edit context checks for selected occurrences.** `xray_edit` now validates `expectedContext` near the requested regex match rather than the first match, preventing an unrelated occurrence from authorizing a write. Out-of-range occurrences are reported before context checks. Replace-all keeps its existing first-match context behavior.

- **Fixed content-index retries after partial updates.** A temporary read failure for an already-indexed file now keeps the full-scan watermark unchanged even when other files are updated or removed successfully. Targeted watcher and synchronous-edit updates no longer advance that shared watermark. Old postings stay searchable, and periodic rescans retry the file after access is restored without another filesystem event, including after saving and reloading a partially updated cache. Unreadable new or previously skipped files remain eligible for addition without blocking the watermark. The cache format is unchanged.

- **Documented manual Xray-first code discovery setup.** The installation guide now includes persistent client instructions, verification of instruction loading and actual tool selection, fallback guidance, and removal steps. README and MCP guidance link to the workflow and distinguish preferences from host-enforced restrictions. Installer behavior is unchanged.

- **Kept client restore running when CLI launcher cleanup fails.** A tracked launcher or other cleanup error no longer prevents the VS Code backup from being restored after the CLI backup. Restore reports the cleanup failure and exits nonzero while preserving the protected launcher. Launcher exclude cleanup skips Git worktree enumeration when no exact launcher rule exists.

- **Added a local Copilot CLI launcher for repositories with a root MCP config.** Setup creates and Git-excludes `copilot-xray.cmd` when a root `.mcp.json` would hide `.github/mcp.json`, without changing the root config. The launcher explicitly loads the local Xray config, sets the session directory with `-C`, preserves literal arguments and the CLI exit code, and leaves the caller's directory unchanged. Tracked or unrecognized launchers are never overwritten. Restore, uninstall and obsolete-launcher cleanup also remove the local exclude rule, including after manual launcher deletion, but keep it while another linked worktree has a launcher. Setup now accepts Copilot-generated leading `//` config headers on PowerShell 5.1 and 7 while preserving settings and original backups.

- **Fixed MCP setup workflow validation.** The Windows matrix now selects conditional steps with explicit PowerShell 5.1 and 7 shells. GitHub does not allow the matrix context in a step's `shell` expression. Dependency fixtures select one Git executable when several runner PATH entries match.

- **Hardened local MCP setup and uninstall.** Concurrent config changes now block empty-file deletion and retain the backup. JSON serialization refuses truncation before overwriting configs or backups. New directory-local ignore rules no longer hide nested files with the same name. The dependency test suite explicitly exits successfully when its assertions pass, including when invoked in the same process by CI.

- **Moved MCP setup to local CLI and VS Code configs.** Setup now configures both clients by default, or only those selected with `-EnableVSCode` / `-EnableCopilotCli`. It writes `.github/mcp.json` and `.vscode/mcp.json`, preserves other servers, excludes configs and backups locally, and refuses tracked targets. No new Git clean/smudge filters or index flags are installed. Legacy root entries and Git protection require explicit migration consent (`-MigrateLegacy` or an interactive confirmation); `-Force` does not grant it. `-GitVisibility` is deprecated. Interactive setup offers persistent Copilot CLI trust, respecting `COPILOT_HOME`, preserving settings, and backing up changed config. Isolated setup, trust, migration, extension and dependency tests run on PowerShell 5.1 and 7 in CI.

- **Kept caller node-budget reservation compatible with the Rust minimum.** An explicit compare-exchange loop replaces the newly deprecated atomic `fetch_update` API without requiring its newer replacement. Exact-fit results remain complete; rejected reservations mark truncation. Boundary and concurrent reservation tests cover the limit.

- **Changed `baseType` to match the outer base-type name exactly.** `xray_definitions baseType="IFoo"` still finds `IFoo<T>` and namespace-qualified declarations, but no longer includes `Base<IFoo<T>>` or `IFooFactory`. Transitive traversal uses outer base-type names at every level, including qualified and generic bases. Matching remains case-insensitive; explicit generic arguments still narrow direct matches. This replaces substring matching without adding a mode switch. Descendant lookup remains name-only, without namespace resolution or generic substitution. TypeScript base classes produced by function calls, such as `extends mixin(Base)`, are not resolved. MCP descriptions stay within the existing token budget.

- **Definition tombstones compact at 50% retained waste.** Stable update and reconciliation batches now bound definition-index memory earlier and, under `--debug-log`, emit a `definitionCompact` phase with elapsed time, before/after counts, removed entries, waste percentage, and Windows process-memory counters.

- **Pinned the VirusTotal badge to the scanned release binary.** The README badge and report link both use the SHA256 of the `v0.8.1` executable instead of combining a latest-release badge with an older report.

## 0.8.1 (2026-09-07)

- **Exact parameter-count definition filter.** `xray_definitions` accepts `paramCount` (`0..=254`) to filter C#, TypeScript/TSX, and Rust callables by their indexed parameter count, with automatic code-stats output. The filter combines with `minParams` using AND and is preserved in executable follow-up queries. Invalid inputs, saturated counts, and XML on-demand/`containsLine`/`audit` combinations return errors; SQL placeholder counts are excluded. SQL parameter parsing is tracked in [#458](https://github.com/pustynsky/xray/issues/458).

## 0.8.0 (2026-09-06)

- **Executable scoped follow-up hints.** Definition discovery offers bounded, snapshot-bound reads of selected definitions with schema-shaped arrays and retained filters/budgets. Search alternatives explicitly report semantic changes; cross-tool hints preserve expressible restrictions or explain why no equivalent query exists. Byte-fitted pages drop optional hints when that retains strictly more result entries, keep hints on ties, and preserve or omit structured queries atomically. UTF-16 hint decoding uses fixed-size array chunks for Clippy compatibility.

- **Optional hint snapshots are capped at 1 MiB (1,048,576 source bytes) per file.** Metadata-only discovery skips snapshot hints above this limit and reports `nextQueryUnavailable`; result metadata and explicit body reads remain available. Reads use a size precheck and a capped reader, with at most one extra byte to detect growth. The existing per-response file cache reuses snapshots and skipped reads across the first three selected definitions.

- **Cross-tool scope limits remain explicit.** Angular selector matches in a selected template file deliberately receive an explanation only: `xray_callers` cannot preserve the grep file scope, so no broader template-navigation query is generated. Caller-to-definition reads omit `maxResults` because caller roots and definitions use different count units; source-read budgets and expressible exclusions are retained.

- **Stabilized stdio delivery tests across platforms.** Fixtures wait for the definition index and use canonical paths, including Windows 8.3 aliases.

- **Definition file-scope diagnostics.** File-filtered searches and `containsLine` lookups now report missing files, full or partial `excludeDir` exclusions, and symbol misses in `summary.scopeDiagnostic`. Partial exclusions remain visible when no symbols match. Bounded excluded-file samples echo the supplied patterns; candidate counts describe file scope before symbol filters. Empty file scopes suppress name suggestions, while unmatched ordinary file filters retain nearest-file and unsupported-extension hints. Scope selection and diagnostics share one file-list pass. XML on-demand applies exclusions after sandbox validation and before reading content; unread candidate counts remain unknown. XML path resolution precedes incompatible-kind hints, so `missing.xml` with `kind=method` reports a resolution error. File/exclusion matching, public arguments, exact-name behavior, and result-status contracts are unchanged.

- **Recoverable body delivery and bounded response text.** Optional `XRAY_TRANSPORT_MAX_BYTES` caps final UTF-8 response text, including guidance and metrics. Large bodies retain contiguous fragments with version-checked continuation arguments where replay is supported; restricted queries retain fragments with explicit continuation-unavailable metadata. Internal source bookkeeping is omitted from delivered JSON and its byte budget. `containsLine` centers body windows on the anchor unless an explicit range is supplied, including XML on-demand reads. List pages now include ready-to-run `nextArgs` tied to the final byte-fitted cursor.

## 0.7.0 (2026-09-06)

- **Separated installer extension confirmation from manual input.** Enter, `y`, or `yes` accepts the suggested list; `n` or `no` opens a separate extension prompt. Bare yes/no answers are retried during manual input; use `.y` or `.n` to select those extensions individually. Each prompt allows ten attempts, then stops with an error, including when input closes during manual entry. Piped custom lists now need a preceding `n`; automation can use `-Extensions` directly. `-Force` and `-Extensions` behavior is unchanged.

- **Clearer installer error when Git is missing.** Setup now reports that `git.exe` is unavailable on `PATH` separately from repository inspection failures and explains how to retry.

- **Fixed tool responses waiting on indexes during startup.** `INDEX_BUILDING` responses and optional metrics now use nonblocking index reads, so a background write lock cannot stall readiness replies. `xray_info` also reports trigram status as `busy` when the content index cannot be read immediately.

- **Hardened installer updates of a running `xray.exe`.** If an MCP host restarts Xray while the installer replaces the binary, setup now stops the restarted process and retries instead of failing with "Cannot create a file when that file already exists."

- **Updated UTF-16 decoding for current Clippy.** Byte-pair handling now uses slice chunks directly without changing decoding or truncated-tail behavior.

- **Updated workspace review guidance.** Rust, general documentation, installer, and git-filter changes now have separate specialist reviewers with a shared playbook for evidence, validation, and verdicts. The Explore agent now chooses quick or medium depth from the question unless thorough investigation is requested explicitly.

## 0.6.2 (2026-08-12)

- **Compact `xray_grep` responses by default.** Performance and index telemetry is now omitted unless the server runs with `--metrics`; result counts, scope, warnings, and correctness diagnostics remain available.

- **Fixed mixed substring and phrase OR searches.** Each term now keeps its own matching semantics before global ranking, counting, and pagination; phrase verification failures also report partial results.

- **Disabled default MCP performance metrics.** The installer no longer adds `--metrics`, reducing response payloads for newly configured servers.

- **Corrected zero-result definition hints.** Wrong-kind and cross-file suggestions now preserve exact-name and remaining query filters, while multi-name content fallbacks report each matching term.

## 0.6.1 (2026-08-09)

- **Hardened standalone installer dependencies.** Public releases now download over HTTPS without requiring `gh`; Git-managed and Hidden setup validates the work tree and runtime filters before mutation and rolls back failures transactionally.

- **Expanded installer project coverage and launch docs.** Detection retains rare supported project, build, resource, and manifest extensions, while the README and installation guide document regression-tested `cmd.exe` launch patterns.

- **Accelerated auto-balanced count-only searches.** Multi-term substring counts now derive balancing diagnostics from compact aggregates without building ranked file results.

- **Accelerated count-only substring aggregation.** Single-term, AND, and auto-balance-disabled requests now collect compact per-file totals without building ranked line results; auto-balanced multi-term OR keeps the existing path.

- **Accelerated count-only substring searches.** Default metrics-off requests no longer clone or sort matched token names that count-only responses omit.

- **Reduced broad substring response latency.** Matched tokens now avoid stable-sort overhead when producing broad search results.

- **Accelerated substring searches with selective trigram intersections.** Grep, CLI expansion, and caller discovery now intersect rare trigrams first, deduplicate repeated trigrams, and stop as soon as no candidates remain. Grep and CLI expansion now handle short Unicode terms by character count, including the `xray_grep` broad-result warning.

- **Reduced CLI phrase-search file reads with a shared line-level candidate core.** CLI and MCP phrase search now intersect token postings by file and line before verification, while CLI diagnostics report posting scan, intersection, files read, and file verification timings.

- **Added opt-in substring search stage metrics.** When the server starts with `--metrics`, `xray_grep` reports index lookup, scoring, ranking, preview, and response finalization timings plus matched-token, posting, and file counters.

- **Reduced substring scoring allocations.** Grep now tracks matched terms directly in per-file scores and borrows matched token strings, avoiding redundant per-file sets and cloned token roundtrips.

## 0.6.0 (2026-08-03)

- **Documented installer launch from Command Prompt.** README and the installation guide now provide tested bare and parameterized `cmd.exe` launch commands, including safe quoting for repository paths containing spaces.

- **Hardened installer dependency handling.** Public `xray.exe` releases now download directly over HTTPS without requiring GitHub CLI authentication, while authenticated `gh` remains a fallback for private repositories. Git-managed and Hidden operations fail before mutation when Git cannot inspect the work tree, and tracked Hidden installs exercise their real clean/smudge runtime through Git before creating backups or changing MCP config; missing `bash`/`perl` now produces a non-zero result with filter rollback instead of silent passthrough.

- **Kept rare structural files in installer auto-selection.** The installer detection allowlist now covers all supported solution, project, build, Razor, XAML, XML, resource, and manifest extensions; detected structural files remain selected below the normal percentage threshold while explicit `-Extensions` remains authoritative.

- **Preserved monotonic definition generations during server startup.** Definition-index cache loads and background rebuilds now publish strictly above both the persisted and current in-memory generation, so MCP `definitionGeneration` telemetry cannot move backward when watcher or `xray_edit` updates race startup publication.

- **Made Angular definition updates atomic across TypeScript and owned HTML inputs.** The effective definition-index upgrade for this release is v7 to v11; v11 persists a monotonic definition generation plus `(size, mtime, SHA-256)` input fingerprints. Watcher batches, periodic recovery, and synchronous `xray_edit` reindexing now prepare and validate TypeScript/TSX component records and external-template contributions outside the write lock, retry one raced snapshot, then publish selectors, owners, forward/reverse template edges, source states, and fingerprints under one lock and one generation bump. Transient source-read races preserve the previous graph and requeue only unstable paths while stable batch peers continue; a runtime pending registry retries paths independently of the global watermark and path-aware tombstoning and runtime quarantine end a persistent failure after three batches until a new edit event reactivates the path. A second synchronous conflict is reported as `pending` with per-path update telemetry. Owned external HTML is an auxiliary definition input even when `html` is absent from `--ext`; edit/delete/recreate, selector changes, component removal, and combined template/metadata renames become visible immediately without a full rebuild. Definition indexes rebuild automatically after upgrade.

- **Angular template callers now resolve class and selector roots exactly and honor caller scope.** Upward class queries use the component selector, downward selector queries resolve the matching component root, ambiguous in-scope roots return `ambiguous_template_root` by default, and `productionOnly`, `excludeDir`, `excludeFile`, and `ext` filter roots and recursive template nodes before ambiguity, pagination, and totals. Responses expose the chosen class/selector precedence through `query.templateRootInterpretation`. Fully filtered component roots report `template_root_out_of_scope` unless the same text resolves as a selector, in which case `templateRootInterpretation="selector"` reports the fallback; explicit `ambiguityPolicy="legacy"` retains fan-out and marks it with `summary.legacyAmbiguousRootFanOut`.

- **Angular component metadata is now AST-structured and supports static inline templates.** Definition indexing now persists explicit inline, external, unavailable-external, dynamic, and missing template states in `angular_components`; full builds derive selector, normalized template-owner, child, and reverse-parent indexes from those records. Inline and external templates use the same active-context tokenizer, duplicate selectors return ambiguity metadata instead of first-match resolution, and dynamic/missing/unavailable/unresolved states make template navigation partial via `summary.templateResolutionReasons` (`ambiguous_template_selector`, `unresolved_template_selector`, `dynamic_template_index_blind_spot`, `component_record_unavailable`, `dynamic_component_selector`, `missing_component_selector`, `dynamic_template`, `missing_template`, `unavailable_external_template`, plus stale-index reasons). `xray_definitions` adds `selectorState`, `selectorStateReason`, `templateSource`, `templateState`, `templatePath`, and `templateStateReason` while retaining `selector` and `templateChildren`.

- **Added recoverable cursor pagination to `xray_grep`.** All token, substring, phrase, lineRegex, files-only, and invert results now page after final stable ranking (and after substring-OR auto-balance) but before preview formatting; count-only remains global and cursor-free, byte fitting advances by complete files actually returned, and oversized line details degrade to file metadata before an irreducible-item error. Files-only queries skip preview rereads and therefore do not emit stale-line warnings.

- **TypeScript duplicate roots now honor the explicit legacy ambiguity policy.** `xray_callers` continues to report bounded `ambiguous_typescript_root` candidates by default; `ambiguityPolicy="legacy"` restores historical name-based fan-out for single and batch UP/DOWN queries while marking the response partial and unsafe for exact semantics.

- **Prevented TypeScript bare calls from resolving by repository-wide name coincidence.** Definition indexing now tracks lexical scopes, exact local and same-file callable targets, shadowing, closure capture, destructuring, and conservative reassignment; parameters, unresolved locals, imports awaiting module resolution, and unknown globals remain typed unresolved references that reduce semantic completeness without polluting the exact call tree. Nested and module-private callables are visible to `xray_definitions` as `function` entries with `local` modifiers, owning-class context where applicable, and AST-derived signatures for exact upward/downward attribution. Name-only caller queries now stop with bounded `ambiguous_typescript_root` candidates instead of merging multiple exported, class-owned, or private roots; elected root identities also control `rootMethod`. TypeScript AST recursion now stops at a Windows-safe language-specific depth cap. The definition-index format changes and existing indexes rebuild automatically.

- **Stopped inactive HTML contexts from creating Angular template edges.** Custom-element extraction now ignores comments, declarations, CDATA, quoted attributes, and `script`/`style` raw text while preserving symmetric navigation for active component selectors; templates above the shared 4 MiB parser limit are skipped. Rebuild persisted definition indexes after upgrading to remove stale pre-fix template edges.

- **Invalidated continuation tokens after every completed in-scope edit reindex attempt.** Successful writes no longer leave pagination tokens valid when a transient read failure or poisoned index lock prevents the immediate in-memory update; update telemetry remains truthful and the watcher can reconcile afterward.

- **Made response-size truncation recoverable for definitions and call trees.** `xray_definitions` and `xray_callers` now expose stable pages with offsets and index-epoch-bound continuation tokens; byte fitting preserves complete structural entries after optional body stripping, covers attribute-filtered definitions and caller/callee roots, keeps interface-expanded root order stable at recursive depths, and splits an oversized single-method caller subtree into reconstructable node/edge pages instead of blocking the cursor chain.

- **Made `xray_info` file reachability truthful.** Per-file `indexed` now reflects actual content-index inclusion rather than extension eligibility alone; additive content/definition reachability fields and exclusion reasons expose hidden, ignored, `.git`, and extension-policy outcomes.

- **Made cached Git totals revision-honest.** Cache-backed Git responses now expose their detected default-branch snapshot as `cacheBranch`/`cacheHead`, while live fallbacks report `source=git-cli`; `xray_git_history` reports `totalCommitsExact=false` unless history is queried live. This avoids exact-count claims after branch or HEAD changes without adding a Git subprocess to the cache hot path.

- **Made synchronous edit reindexing idempotent with watcher updates.** Content updates now deduplicate path identities and resolve purge targets under the write lock, preventing concurrent new-file indexing from appending duplicate postings. Persisted pre-normalization path maps are upgraded on load without requiring an index rebuild.

- **Clarified Git history totals and excluded repository metadata from definition indexes.** `xray_git_history` now reports `totalCommitsExact` and `hasMoreCommits` so bounded CLI lower bounds are distinguishable from exact counts; full and incremental definition walks skip exact `.git` path components while preserving similarly named paths such as `.github`.

- **Corrected XML kind filtering and definition reindex defaults.** XML on-demand returns an empty result when `kind` excludes `xmlElement`, and omitted `ext` on `xray_reindex_definitions` now uses the server's definition extensions rather than every content extension.

- **Hardened caller analysis, branch status, and strict definition misses.** Production-only filtering now recognizes exact framework test attributes without substring false positives; multiline calls report the invoked member line and retain their callers; C# `receiverType` preserves canonical constructed types; constructor syntax resolves only constructors and preserves the selected body across generic/non-generic owner collisions; in-scope indexed code references outside the graph make exhaustive-claim safety conservative; `origin/HEAD` selects the operational base branch; and strict exact-name misses skip fuzzy suggestion scans. C# type signatures omit inline comment text before normalization. Definition indexes rebuild once to adopt the corrected call-site payload.

- **Corrected exact XML, Git message, and definition directory scopes.** XML on-demand definitions now honor `exactNameOnly` without substring or text-content matches; Git history searches the full commit message while retaining rename lineage; and existing directory filters no longer include sibling-prefix directories while fuzzy file terms keep substring semantics.

- **Streamlined repository code-review follow-ups.** The reviewer batches Xray discovery, reuses validation only when bound to the exact diff hash, and limits consolidated follow-ups to prior findings and changed invariants while escalating scope drift or new contract risk to a full review.

## 0.5.0 (2026-07-31)

- **Release gates now pass on the current stable Rust toolchain.** File-stem scoring keeps path parsing lazy while satisfying the new lint, and adaptive-guidance coverage separates timing-sensitive truncation from full-budget cadence checks while retaining framed and unframed wire-metric assertions. Production scoring, truncation, and reminder cadence are unchanged.

- **Make MCP policy reminders adaptive while keeping actionable guidance continuous.** The default emits the generic Xray policy on the first response, every 25 responses, and after 30 minutes of inactivity; `XRAY_POLICY_REMINDER=always|off` provides explicit compatibility and suppression modes. Tool-specific `nextStepHint` and unknown-argument warnings remain available on every applicable response, with compact unframed text when no policy reminder is due. `XRAY_GUIDANCE_PREFIX` remains a presentation-only switch.

- **Added test-only lexical scorer matrices and completed locked BM25 and class-aware hybrid comparisons.** Candidate and quality runners can evaluate TF-IDF, smoothed TF-IDF, BM25, and a frozen BM25-for-OR/TF-IDF-for-AND policy without changing production behavior. Pure BM25 was rejected after repeatable `multi_term_and` regressions and lower holdout MRR@10. The hybrid then improved independent-holdout NDCG@10 by 0.134922, MRR@10 by 0.133061, and Success@1 by 0.142857 while its TF-IDF routing invariant kept all AND rankings identical, but failed the pre-frozen no-class-regression gate (`exact_identifier` NDCG@10: -0.010852). It was rejected without retuning, so production remains on `tfidf-file-stem-v1`.

- **Single-term exact token searches now add a normalized file-stem signal to TF-IDF ranking.** CLI `xray grep --exact` and MCP `substring=false` use the same additive pseudo-TF when a term matches the file stem after case-folding and separator removal, so `OrderProcessor` promotes `order_processor.rs` without changing substring, phrase, line-regex, token-regex, or multi-term modes. On the checked 40-query corpus, overall NDCG@10 rises from 0.906323 to 0.914894; the exact-identifier class rises from 0.81254 to 0.88111 while Recall@50 remains 1.0.
- **Added a checked `xray_grep` relevance evaluation harness.** A versioned 18-file neutral corpus and 40 graded queries now measure NDCG@10 and MRR@10 ranking quality, grade-3 Success@1, and a Recall@50 matching canary through the real MCP dispatch path. CI checks all-query and 35-query scorer-only aggregates, per-class quality, query-level rankings, and corpus bytes/extensions against a deterministic production-scoring baseline; an explicit ignored test writes machine-local latency and query details under `target/relevance/`.

- **Relevance evaluation now supports intent-aware blind candidate grading.** Query records require an explicit intent, the ignored collector calls production `xray_grep` at depth 50 while omitting ranks and scores, and schema-v3 quality reports include `explicitNegativeHitsAt10`. Candidate reports use an independent schema v1. Production ranking is unchanged.

- **`xray_grep` now ignores duplicate search terms instead of treating them as hidden ranking boosts.** Case-equivalent token, substring, phrase, and token-regex terms are deduplicated while line-regex patterns use exact-string identity, preserving meaningful case and whitespace differences. Duplicate inputs no longer inflate scores or occurrence counts, distort `mode=and`, or change `autoBalance` caps; CLI `xray grep --exact` now applies the same stable deduplication, and the first unique spelling remains in diagnostics. If phrase deduplication leaves one effective phrase, `searchMode` reports `phrase` rather than a multi-phrase mode.

- **`xray_grep` now returns deterministic results when relevance scores tie.** Token and substring results are ordered by path after TF-IDF, and `autoBalance` uses the same path tie-break before applying its cap, so equal-score and zero-IDF queries return a stable top-k across runs. Results with different scores keep their existing relevance order.

- **`xray_git_*` tools now report a missing git binary and a non-repository path in one consistent, actionable form.** Both helpers behind the git tools — the one used by `xray_git_history`, `xray_git_diff`, `xray_git_authors`, `xray_git_activity` and `xray_git_blame`, and the separate one used by `xray_branch_status` — now share the same two messages: `git is not available: <io error>. Install git and make sure it is in PATH.` and `Not a git repository: '<repo>'. xray_git_* tools need the 'repo' argument to point at a git working tree.` Previously the wording depended on which of the two a tool happened to use — `xray_git_history` answered `Failed to execute git: program not found. Is git installed and in PATH?` while `xray_branch_status` answered `Failed to get current branch: Failed to run git: program not found` — and a wrong `repo` argument leaked raw `fatal: not a git repository (or any of the parent directories): .git` with no hint about which argument to fix. A `repo` path that does not exist is no longer misreported as a missing git installation: the spawn fails with the same error kind either way, so the path is probed before the message is chosen, and a spawn failure that is conclusive about neither — a permission error, say — is reported neutrally as `Failed to start git in '<repo>': <io error>`. The non-repository diagnosis no longer relies on git's English wording alone: the stderr match is anchored to the `fatal:` line so an ordinary diagnostic quoting a user-supplied path cannot trigger it, and a filesystem probe covers localized git builds while still treating bare repositories, linked worktrees and a `GIT_DIR` override as repositories. That probe only runs on git's fatal exit code 128, so a routine non-zero status such as `git config --get-regexp` reporting an unset key never pays for it. Every other git failure keeps its stderr and now names the failing subcommand instead of the generic `git command failed`. Nothing else changes: no git invocation, argument or environment variable is altered, the tools still answer with `isError: true` and the message in the response's `error` field, the background git-cache builder keeps its own log-only diagnostics, and a directory without `.git` still starts the server normally and only skips that cache.

- **`xray_edit` now controls line endings through a `lineEnding` parameter (`preserve` | `auto` | `lf` | `crlf`).** Previously a new file was always written with LF and there was no way to ask for CRLF at all — passing `\r\n` inside `content` did not help, because input is parsed into logical lines and re-serialized with the format the tool picked. In a Windows repository running `text=auto`, `core.autocrlf=true` and `core.safecrlf=true` this made `git add` fail with `fatal: LF would be replaced by CRLF`, forcing a `git -c core.safecrlf=false` workaround.

  An existing file still keeps its detected format when the parameter is omitted, and `preserve` is rejected for a file that does not exist yet. A file being created now defaults to `auto`, which resolves the line ending Git would materialize in the working tree — only through Git, and only for the physical destination, so a directory symlink attributes the file to the repository it actually points into. An effective `eol=lf`/`eol=crlf` attribute wins outright; otherwise `text`/`text=auto` combined with `core.autocrlf`, then `core.eol`, then the platform default decides; an unspecified `text` is governed by `core.autocrlf` alone. The legacy `crlf`, `-crlf` and `crlf=input` attributes are honored per the gitattributes(5) compatibility table, which `git check-attr text eol` does not surface — but only when neither a modern `text` nor a modern `eol` attribute applies, which is what Git itself does. `.editorconfig` and the format of neighbouring files are deliberately not consulted: neither affects whether `git add` succeeds, and both could contradict Git and reintroduce the failure. No Git process is spawned when there is no `.git` above the path, and a missing Git, a path outside a worktree, or any Git failure degrades to LF — the previous behavior. `xray_edit` still never runs `git add` and never writes Git config.

  Converting an existing file counts as a real change — the file is rewritten, `resultHash` differs from `sourceHash`, and the diff reads `(line endings: LF -> CRLF)` when the text itself is unchanged; a conversion with no text edit is `operations: []` plus `lineEnding`. Responses (including `dryRun`) add `requestedLineEnding`, `originalLineEnding`, `resultLineEnding`, `lineEndingDecisionSource` (`explicit` | `preserve` | `default-preserve` | `gitattributes-eol` | `git-worktree-policy` | `fallback-lf`) and `lineEndingChanged`, with `lineEnding` kept as an alias of `resultLineEnding`. The parameter is resolved per file for `paths`, mixed LF/CRLF files are still rejected before any write, and a file with no line terminators — byte-identical under either format — reports `originalLineEnding: null` and `lineEndingChanged: false` instead of claiming a conversion.

- **`xray_edit` now rejects a NUL byte in text a request asks to write.** `operations[].content`, `edits[].replace` and `edits[].content` are checked before anything is applied. Bytes already present in the file are untouched, so no previously-accepted edit starts failing. The tool has always refused to read a file whose first 8 KB contain a NUL, so writing one produced a file it could not edit again; a NUL would also flip Git's `text=auto` detection to binary and invalidate the line ending `auto` resolved.

- **Audited and hardened the two review agents.** `xray-code-reviewer` gained a read-only command whitelist so it acquires the diff itself instead of trusting whatever patch the requester pasted, and its project profile no longer claims the crate has no FFI and no production `unsafe`; the evidence protocol (evidence tiers, the `xray_callers` false-negative trap, validation delegation, confidence calibration), a diff budget rule for large PRs, a security check section, and repository gates are back. `xray-script-reviewer` replaces stale suite counts — it claimed 6 fixtures and 27 checks against an actual 7 and 38 — with a map of all nine `scripts/mcp-filter/` suites, corrects the mutated-paths profile to `<git-common-dir>/info/attributes` and both installed filters, adds hard execution-safety limits for the `execute` tool, and binds the public entry-point matrix to the tests that actually cover it. `prompts/rust-expert-code-review-prompt.md` was removed as a competing source of truth that had already drifted from `Cargo.toml`.

- **Documentation audit against the 0.4.0 code base.** Every git-tracked doc was re-validated against the live CLI help, the MCP `tools/list` schemas, and the AST index. `architecture.md` no longer claims that no `Ctrl+C` handler is installed (`ctrlc::set_handler` has been in `run_server_with_io` for a while, and the `signal` shutdown path saves both indexes), and its module tree now matches all 79 `src/**/*.rs` files, without the stale `cmd_find` / `FindArgs` names or the orphan Mermaid node. `cli-reference.md` and `storage.md` no longer describe `--auto-reindex` as defaulting to true or taking a value, and the `xray fast` section drops an empty-pattern example and a comma-separated multi-pattern claim that the CLI never supported. `mcp-guide.md` corrects the `nextStepHint` dictionary and the `xray_fast ext` type, and documents 15 previously missing parameters across `xray_grep`, `xray_callers`, `xray_definitions`, `xray_fast`, `xray_reindex`, `xray_edit`, and `xray_branch_status`. `di-support.md` replaces a non-existent function name, three stale line anchors, a broken heading anchor, and the invented `--no-respect-gitignore` flag. `installation.md` stops advertising the disabled Roo config path. `benchmarks.md` no longer states that the CLI defaults to exact token matching. Release-tag pin examples and the reported unit-test counts were refreshed.

- **`xray serve --help` now lists `xray_edit`.** The tool was missing from the `AVAILABLE TOOLS` section. `xray def-index --help` reports the measured ~103 MB LZ4 index size instead of an uncompressed figure, and the `--no-periodic-rescan` help text no longer references a bug-report path that does not exist in the repository.


## 0.4.0 (2026-07-25)

- **Updated `crossbeam-epoch` to 0.9.20.** This resolves `RUSTSEC-2026-0204` before release.

- **`xray_git_history` now distinguishes fast cached history from full followed history.** Default requests use the repo-scoped literal-path cache and report `source="git-cache"`, `lineage="direct-path"`, and `safeForFullHistory=false`; `noCache=true` bypasses cache for `git --follow` and reports `source="git-cli"`, `lineage="follow"`, and `safeForFullHistory=true`. `firstCommit` and `xray_git_diff` remain CLI-only, and authors/activity no longer use a workspace cache for another repository. The Git cache format remains version 2.

- **`xray_callers` now finds DI callers through non-conventionally named interfaces.** Short implementation names and exact implementation `symbolId` roots include callers whose receivers use the implementation's declared base types, matching interface-root and fully-qualified queries.

- **Added `scripts/install-local.ps1` for local source deployments.** It builds the current checkout and installs `xray.exe` to `%LOCALAPPDATA%\xray` with hash verification.

- **`xray_edit` now preserves NTFS alternate data streams on Windows.** Existing files are committed with `ReplaceFileW`, retaining binary, empty, Unicode-named, and `Zone.Identifier` streams byte-for-byte while changing only the unnamed stream. Direct requests targeting an ADS path remain rejected.

- **D20 C# semantic scale baselines are reproducible.** `scripts/bench-d20-csharp-semantics.ps1` deterministically generates 100,000-method overload and namespace-collision corpora from seed `0xD20C5`, validates the committed corpus manifest, runs release `def-index`/MCP measurements with cold-build, RSS, index-size, incremental-lifecycle, candidate-set, and warm-query samples, and stores machine-specific raw output under `target/`. A run records a baseline without claiming budget compliance until a comparator with matching corpus, lockfile, toolchain, hardware, and environment is supplied.

- **MCP response diagnostics now distinguish argument handling from edit execution.** Unknown arguments are described as ignored, rejected, or present in a failed request according to the actual outcome. Bounded and byte-truncated `xray_edit` diff footers no longer imply preview or commit status; existing response fields and write behavior are unchanged.

- **C# call graphs now distinguish overloads and namespace-colliding types.** `xray_definitions` returns stable `symbolId`/`qualifiedType` metadata, and `xray_callers` accepts an exact `targets: [{"symbolId": "cs:v1:..."}]` root. Literal, named, `ref`-kind, direct `this`/`base`, file-scoped namespace, and array `params` evidence narrow overloads conservatively; unresolved ties return explicit ambiguity nodes instead of merged exact subtrees. Legacy fan-out remains available only through `ambiguityPolicy="legacy"` and is marked unsafe. The definition-index format is now v7, so v6 indexes rebuild automatically.

- **D20-Core now has a standalone release-binary gate.** `scripts/test-d20-release.ps1` builds or accepts a candidate binary, compiles and runs an independent .NET fixture oracle, exercises exact and ambiguous C# calls through MCP, verifies watcher lifecycle cleanup, and emits raw JSON measurements under `target/`. The optional baseline control builds pre-D20 commit `ef14a4875914fb8a5323313001f06c246688513c` with the same lock/toolchain, requires the old overload/namespace behavior to fail, and uses its genuine v6 index to verify the current v6-to-v7 rebuild path. Migration checks poll `xray_info` until asynchronous definition rebuilds are ready instead of racing `INDEX_BUILDING`, and record readiness attempts and wall time.

- **Scoped grep queries now resolve their content-index file scope once per request.** Normal token, substring, phrase, line-regex, coverage, and invert paths reuse a compact query-local membership mask. No on-disk index format change is required.

- **Line-regex telemetry now uses schema v2 funnel accounting.** `summary.lineRegexScan` includes `schemaVersion=2`, `filesConsidered`, `scopeFiles`, and `scheduledFiles`; `filesVisited` now counts scanner invocations rather than the whole index. Transitional `execution.filesConsidered` preserves the old index-size meaning while `execution.filesScanned` reports scheduled files.

- **Token-regex responses now preserve the user query without vocabulary amplification.** `termsSearched` contains the raw patterns while bounded `regexExpansion` metadata reports examined/matched tokens and posting counters; `countOnly` omits token previews. Matching semantics and the on-disk index format are unchanged, and the `token_regex_expand` Criterion group covers 1k, 10k, and 50k vocabularies.

- **Valid token-regex queries with an empty resolved file scope now skip vocabulary expansion and posting traversal.** Regex compilation still runs first, so invalid patterns remain errors. `regexExpansion.schemaVersion=2` is a semantic migration: clients must use `accountingScope` before interpreting counters or previews (`none` for the empty execution universe, `globalVocabulary` for the existing non-empty path). Bounded phase timings separate planning, compilation, universe construction, scan/collection, sort/dedup, total expansion, and posting scoring. No on-disk schema change or reindex is required; the `token_regex_empty_scope` and `token_regex_phase` Criterion groups cover 1k, 10k, and 50k vocabularies.

- **Narrow token-regex file scopes can expand against authoritative `file_tokens`.** Scoped execution reports `accountingScope=resolvedFiles` and does not scan the global vocabulary merely to recover legacy metadata. The `termsMatched` numerator remains result semantics, while its denominator follows the selected execution universe and may differ from global fallback when matching tokens exist only outside the resolved scope. Clients must interpret the denominator with `accountingScope`; `globalMatchedTokenCountKnown=false` makes the unavailable global total explicit. A measured 50% scope-reference threshold was selected after comparing 10%/25%/50% across 1k/10k/50k vocabularies and low/medium/hot sharing. The `token_regex_scope_strategy` and `token_regex_scope_threshold` Criterion groups cover forced global, forced scoped, and planner-selected execution. Search paths, occurrences, scores, ranking, and on-disk schema remain unchanged.

- **Scoped definition queries now intersect file-derived active definition IDs before materializing results.** `file` combines early with name, regex, kind, attribute, base-type, parent, and exclusion filters; exact full-path `containsLine` requests use `path_to_id` while basename queries keep substring fallback semantics. Definition summaries add `candidateDefinitionsBeforeFileScope`, `candidateDefinitionsAfterFileScope`, `scopeFiles`, and `scopeResolutionMs`; the before count is the post-secondary-filter candidate set for ordinary searches and the active definition universe for `containsLine`. The `definition_candidate_intersection` Criterion group covers 1k, 10k, and 50k definitions. The on-disk index format is unchanged.

- **Scoped-query Criterion coverage was added.** The `scope_resolution`, `line_regex_schedule`, `posting_scope_filter`, and `phrase_scope_filter` groups cover 1k, 10k, and 50k synthetic workspaces.


## 0.3.1 (2026-07-22)

- **C# and TypeScript caller resolution is more precise.** Inline, typed, conditional, and nullish receivers retain their known class instead of expanding to unrelated same-named methods.

- **XML definition parsing handles more real-world input.** Entity decoding and CDATA are supported, and malformed XML is validated before structural parsing so recovery warnings remain accurate.

- **Caller graph truncation is reported truthfully.** `xray_callers` now distinguishes a complete graph from a result cut short by configured limits.

- **Watcher rename reconciliation is atomic.** Rename paths are updated together, avoiding stale index state during file moves.


## 0.3.0 (2026-07-21)


- **C# and TypeScript call graphs now resolve inline constructor receivers.** Calls such as `new Service().Run()` retain the receiver class, so `xray_callers` no longer loses class-scoped callers or expands a call to unrelated same-named methods.

- **C# and TypeScript call graphs now resolve typed parameters and compatible conditional receivers.** Parameter calls (including null/optional chaining) remain class-scoped, while ternary and nullish-coalescing (`??`) receivers resolve only when both branches have the same known type. Incompatible top-level receivers no longer fan out to unrelated same-named class methods.

- **Malformed XML now reports recovery warnings.** XML on-demand parsing still returns recoverable definitions, while `summary.parseWarnings` identifies syntax errors that may make results incomplete.

- **XML text-content lookup now includes CDATA and entity references.** Searching `xray_definitions name` preserves source boundaries and raw named/numeric references such as `&amp;` and `&#x26;`, while CDATA keeps the same parent-promotion behavior as ordinary leaf text.

- **`xray_edit` now preserves result fidelity for large and mixed-ending files.** Files over 2,000 lines return bounded real diff hunks instead of an all-or-nothing omission marker, with explicit rendered/omitted line and hunk counts; these bounded previews are intentionally not patch-applicable. Any rendered diff over 256 KB is truncated within that byte cap, including its explanatory footer. Existing files that mix LF and CRLF are rejected before dry-run or write processing rather than silently normalizing untouched lines; pure LF and CRLF behavior is unchanged.

- **`xray_edit` now rejects invalid or dangerous writes before filesystem side effects.** Failed edits to missing files no longer create parent directories before content validation; per-edit `expectedMatchCount` enforces actual literal, regex, insert, or skipped match counts before staging; and logical or resolved paths inside `.git` are rejected by default, including dry runs and Windows case variants. `allowGitInternals: true` is an explicit override, while synchronous reindex remains skipped with `insideGitDir`.

- **`xray_edit` now detects concurrent source changes before atomic commit.** Existing files are revalidated by physical identity, final path kind, hard-link count, supported metadata, and raw SHA-256 immediately before replacement; new files atomically reserve the destination name and revalidate symlinked parents. Hard-link-capable filesystems publish complete staged bytes immediately; other filesystems fall back to portable create-new copy without clobbering an existing destination, so the new file may be visible while it is filled. Responses expose `sourceHash` (`null` for a new file) and `resultHash`, while optional single-file `expectedHash` supports round-trip preconditions. Multi-file edits preflight the full batch and recheck each target before commit; an external change between commits can still produce the existing, explicitly reported partial-commit outcome.

- **`xray_edit` now preserves supported file metadata across atomic replacement.** Existing Unix files retain permission mode bits, including executable bits; Windows files retain ReadOnly, Hidden, System, Archive, and NotContentIndexed attributes in single-file, multi-file, and symlink-target edits. ReadOnly targets are temporarily prepared for replacement and restored on handled failures. Ownership, ACLs, xattrs, timestamps, compression, and encryption remain outside this guarantee.

- **`xray_edit` now preserves file-symlink identity and guards hard links.** Existing file symlinks are edited through their canonical targets while responses and synchronous reindexing retain the logical workspace path; successful responses expose `symlinkFollowed: true`, while dangling symlinks are rejected without replacement. Files with multiple hard links are refused unless `allowBreakHardLinks: true` explicitly accepts breaking link identity and reports `hardLinkBroken: true`; multi-file edits reject aliases of the same physical file before writing.

- **Windows definition-index updates now share the content index's case-insensitive path identity.** Definition build, edit, watcher, reconcile, caller lookup, and removal paths reuse one internal key for case-variant spellings. The persisted definition-index format advances to version 5 so old keys are rebuilt from disk.

- **Incremental indexing now preserves normal ignore scope.** Files excluded from every active index by `.ignore`, `.gitignore`, global gitignore, or enabled `.git/info/exclude` rules are not added by either `xray_edit`'s synchronous refresh or the debounced filesystem watcher; edits are still written and return `reindexStatus: "skipped"` with `reindexSkipReason: "ignoredByIndexRules"`. Hidden paths preserve the existing split scope: content and file-list indexing skip them, while an active definition index is refreshed synchronously and by the watcher.

- **Trigram readiness and query timing are now observable without changing rebuild scheduling.** `xray_info` reports `ready`, `dirty`, or `building` plus the last dirty/build triggers, build duration, and ready timestamp. Wide trigram-dependent `xray_grep` substring and line-regex responses add directly measured `queryMs`, `waitForTrigramMs`, and `trigramBuildMs`; narrow and phrase paths continue to skip trigram timing.
- **Exact phrase search now preserves one-character words.** Indexed tokens still narrow candidate files and lines, but the final match verifies the complete raw phrase, preventing false positives such as treating `Xray z` as `Xray`.
- **Windows content-index updates now use case-insensitive path identity.** Watcher, synchronous reindex, and reconciliation reuse the existing `file_id` for case-only path variants; watch-index initialization also removes previously duplicated IDs and stale postings.
- **Directory-scoped grep no longer canonicalizes every indexed path.** Scope validation retains its workspace-boundary checks, while trusted indexed paths use lexical prefix matching; large-repository `file + dir` and `scope_not_found` queries return in milliseconds instead of seconds. Token-regex guidance now correctly states that `^` and `$` anchor indexed tokens, not source lines.

- **Index-backed responses now declare local-worktree provenance.** `xray_grep`, `xray_definitions`, `xray_callers`, and `xray_fast` return a top-level `analysisContext` (`schemaVersion: 1`) with canonical workspace root, workspace status/binding mode/binding generation, branch name/source, `targetKind: local_worktree`, and `revisionEvidence: not_verified`. The context survives error wrapping and response truncation, uses the existing branch TTL cache, and does not add a per-response Git probe. **Response contract migration:** these four tools no longer duplicate `serverDir`, `workspaceStatus`, `workspaceSource`, or `workspaceGeneration` in `summary`; consumers must read `analysisContext.source.workspaceRoot`, `workspaceStatus`, `workspaceBindingMode`, and `workspaceBindingGeneration`. Other tools retain their existing summary fields.

## 0.2.11 (2026-07-20)

- **`xray_grep`: stale phrase candidates now recover matches from current file content.** If indexed line numbers drift after insertions or deletions, phrase search rescans the already-loaded candidate file without extra disk I/O, returns current line numbers, and marks results `partial` with `stale_index` instead of returning a false `not_found`. Multi-phrase, count-only, punctuation, read-error, and worker-failure paths share the same machine-readable diagnostics.

- **`xray_branch_status`: optional expected-revision preflight for remote reviews.** Responses now always include `actualHead` and `worktreeDirty`. Passing `expectedRef` resolves a local branch, remote-tracking branch, tag, or commit to `expectedHead` and returns `revisionMatches`, `revisionStatus` (`match`, `mismatch`, `unresolved_ref`, or `shallow_history`), and a separate `revisionWarning`. Omitted `expectedRef` uses `not_requested` and preserves existing branch/ahead/dirty behavior. Resolution uses only the local Git object database; Xray never fetches, checks out, or mutates the worktree. Fourteen handler/schema tests plus one classifier unit test cover match, mismatch, dirty state, missing and hex-like named refs, shallow ancestry/full-object ambiguity, malformed/range/reflog expressions, remote-only refs, annotated and lightweight tags, detached HEAD, option-injection rejection, backward compatibility, and schema advertisement.

- **`xray_grep`: explicit file/directory/extension scopes no longer report a false `not_found` when matching files are outside the content index.** Scoped requests now cross-check the shared lazy file-list index and return typed `unindexed_scope`, `scope_not_found`, or mixed `partial` status with `totalKnown=false`, structured `coverage` counts, `coverageWarning`, and one actionable fallback. Partial accounting is explicitly marked `accountingScope: "indexed_only"` with `unknownFiles`. This is an intentional response-contract change: mixed `dir`/`ext` scopes that previously appeared `complete` now report `partial`, so consumers should inspect `resultStatus` instead of assuming scoped totals are exhaustive. Fully indexed scopes keep the existing search status, while broad unscoped grep does not initialize or scan the file-list index. `xray_fast` and `xray_grep` now share the same single-flight file-index builder. Fourteen end-to-end tests and one unit test cover exact and substring file scopes, explicit directories/extensions, mixed coverage with and without indexed matches, active-extension drift, `countOnly`, every search mode, `invert`, canonical aliases, and the broad-path no-overhead contract.

## 0.2.10 (2026-07-08)

- **`xray_grep`: stale line evidence is never returned, and phrase search
  recovers matches moved by on-disk edits.** The inverted index records physical
  line numbers captured at index time, while result context is read from the
  current file. Substring and exact-token searches verify posting lines against
  fresh content and drop stale entries from both `lineContent` and `files[].lines`.
  Phrase search now rescans the already-loaded candidate content when indexed
  lines no longer describe the current phrase locations, without a second disk
  read. Recovered matches return their current lines; removed matches no longer
  produce a trustworthy `not_found`. Detected staleness sets `resultStatus` to
  `partial` with reason `stale_index` and `totalKnown=false`, while
  `phraseDetail` reports stale, recovered, and unresolved unique file counts.
  Multi-phrase diagnostics aggregate across every phrase instead of exposing only
  the last one. Unreadable candidates and worker failures now also produce partial
  results with `file_read_error` or `worker_panic`. The regression matrix covers
  line insertion/deletion, removed phrases, count-only, multiple occurrences,
  punctuation, multi-phrase OR/AND, truncation, read failures, and worker failure.

- **Security: bump `anyhow` to `1.0.103` (RUSTSEC-2026-0190).** Resolves an
  unsoundness in `Error::downcast_mut()` (undefined behavior when downcasting a
  mutable reference after `Error::context`). Lockfile-only bump — `anyhow` is a
  transitive dependency; the advisory's patched range is `>=1.0.103`.

- **CI: scan release `.exe` assets with VirusTotal + README badge (chore).**
  New `.github/workflows/virustotal.yml` uploads `.exe` release assets to
  VirusTotal on `release: published` and appends the analysis links to the
  release body (`contents: write`, `request_rate: 4` for the free public API,
  `github_token` passed explicitly as the action requires it for release
  events). Adds a VirusTotal badge + caption to `README.md` linking directly
  to the VirusTotal file report. A `workflow_dispatch` (`tag`) input also scans
  an existing release's assets on demand.

## 0.2.9 (2026-06-29)

- **`xray_branch_status`: `behindMain` no longer reports a bogus count when a repo carries an unrelated `main`/`master` orphan ref.** `detect_main_branch_name` resolves the trunk by a fixed `main → master` priority and `compute_behind_ahead` then measured `HEAD…origin/main` unconditionally. In a repo whose real trunk is `master` but which also carries an unrelated `main` (stale GitHub default, migration leftover, orphan branch), HEAD and `origin/main` share no merge-base, so the symmetric-difference count blew up to tens of thousands (`behindMain: 65028`) — a number that never shrank on `git pull` because pulling `master` does not change the distance to an unrelated `origin/main`. **Fix (two defects):** (a) behind/ahead is now computed against the trunk remote that actually *shares history* with HEAD — the detected trunk is tried first, then the alternate well-known trunk (`main`↔`master`), so a repo on `master` with an orphan `main` correctly reports against `origin/master`, and the trunk actually compared against is surfaced in `mainBranch`; (b) when NO well-known trunk remote shares a merge-base with HEAD the count is suppressed (`null`); a new `unrelatedHistories: true` field + explanatory `warning` are emitted **only with positive evidence** of a genuine orphan — a trunk remote exists, the repo is not shallow, and HEAD resolves to a commit. A shallow graft (which can truncate the real common ancestor) or an unborn HEAD suppresses the count *without* the orphan claim, so a shallow CI checkout is never mislabelled. Pure git-CLI: one `git merge-base HEAD origin/<trunk>` guard per candidate, plus `rev-parse --verify` existence probes only on the fallback path — the common single-trunk repo pays one extra `merge-base` spawn. **Tests:** `test_branch_status_falls_back_to_related_trunk_when_main_unrelated`, `test_branch_status_suppresses_count_for_unrelated_histories`, `test_branch_status_shallow_missing_merge_base_not_flagged_unrelated`, `test_resolve_behind_ahead_unborn_head_not_unrelated`, and `test_build_warning_unrelated_histories`, built on real temp repos using `git commit-tree` parentless root commits to synthesise unrelated histories; existing `detect_main_branch_name` / `build_warning` suites updated for the new signature; full `cargo test --bin xray` 2693 pass, clippy clean.

- **`scripts/setup-xray.ps1`: new `-GitVisibility Visible|Hidden` switch for the `xray` entry in `mcp.json`.**
  Adds a Visible mode (the new interactive default) that writes the `xray`
  server entry directly into `mcp.json` as a normal, user-visible change — no
  smudge/clean filter, no `skip-worktree`, no `.git/info/exclude`. The entry
  carries a `"//"` warning field ("…MAKE SURE you want to commit/push this
  change…") so it stands out in `git diff`; if the file is tracked the user
  decides whether to commit it. Hidden mode is the previous behavior
  (smudge/clean filter on tracked files, with `.git/info/exclude` /
  `skip-worktree` fallback) and remains the default under `-Force` to preserve
  existing automation. Mode resolution: explicit `-GitVisibility` always wins;
  otherwise interactive runs prompt (default Visible), `-Force` defaults to
  Hidden, and outside a git repo the mode is Visible. Visible writes preserve
  existing formatting and other servers via single-line injection — idempotent
  across re-runs and hidden→visible switches (strips the old `_xrayMcpMarker`
  line and tears down any prior filter), with a JSON-reserialize fallback for
  multi-line/legacy entries and unusual container shapes; unparseable files are
  left untouched. Switching an existing Hidden install to Visible tears down the
  smudge/clean filter and lifts `skip-worktree` / `.git/info/exclude` so the file
  actually surfaces in git. New `scripts/mcp-filter/test-visible-mode.ps1` covers
  Visible on tracked `.mcp.json` / `.vscode/mcp.json`, the `-Force`→Hidden default,
  both hidden↔visible transitions, and uninstall; the partial-rerun recovery case
  in `test-standalone-install.ps1` now pins `-GitVisibility Hidden` (it exercises
  the hidden-mode git-protection path). The Visible writer only removes a prior
  single-line `xray` entry in place when it is the FIRST container member;
  otherwise it defers to a JSON reserialize so a non-first entry never orphans the
  preceding entry's trailing comma (which `ConvertFrom-Json` tolerates but Copilot
  CLI's strict parser rejects) — covered by a strict-JSON regression (validated
  with `System.Text.Json`). The interactive `RepoPath` prompt now explains it is
  the local project folder xray will index (with a `C:\Repos\MyProject` example).
  Also fixes a pre-existing cosmetic bug where the extension-selection prompt
  showed a literal `` `n `` (backtick-n in a single-quoted string) instead of a
  leading blank line.

- **Docs: humanize README and `docs/` pass — strip AI-fingerprint patterns from prose.**
  Cosmetic pass over `README.md` and 5 docs (`docs/architecture.md`,
  `docs/benchmarks.md`, `docs/mcp-guide.md`, `docs/storage.md`,
  `docs/tradeoffs.md`). Two mechanical normalizations:
  - Bullet `- **Label** — desc` / `- Word — desc` → colon form
    (`- **Label:** desc` / `- Word: desc`). Removed the dominant
    AI-style em-dash separator from ~140 bullets across
    `docs/tradeoffs.md` (sections 1–14), `docs/storage.md`,
    `docs/mcp-guide.md`, and `README.md`.
  - Title Case `##` / `###` headings → sentence case (e.g.
    `## Index File Layout` → `## Index file layout`). Acronyms and
    product names preserved (VS Code, AI, MCP, CLI, AST, TF-IDF, LZ4,
    DI, HEAD, SQL, XML, C#, TSX, JSON, YAML). ~30 headings total.
  Tables, code blocks, mermaid diagrams, links, file paths, and the
  numbered section titles in `docs/tradeoffs.md` (`## 1. Index Storage:
  Bincode + LZ4`, etc.) were intentionally left as-is. No content,
  factual, or structural changes — prose intent is unchanged.

## 0.2.8 (2026-05-20)

- **`save_sharded` streams directly to disk — eliminates transient compressed
  buffers.**
  Rewrites `save_sharded` from parallel in-memory shard compression
  (`Vec<u8>` per shard) to sequential streaming through
  `FrameEncoder<&mut BufWriter<File>>`. Head and per-shard compressed
  sizes are written as placeholders, then patched by seeking back.
  Shards are drained one at a time so entries are freed before the next
  shard starts serializing. A `TempFileGuard` drop guard ensures the
  temp file is removed on any early exit. On-disk format is unchanged —
  `load_sharded` reads new files without modification.
  Measured on Shared (693 MB compressed content-index, 3.88M entries):
  autosave WS spike during save reduced from hundreds of MB to ~19 MB;
  `serializeLoopMs` ~3.3–3.9 s (sequential) vs ~1.1 s (prior parallel)
  — acceptable trade for the memory win. `T: Sync` bound removed since
  threads are no longer used. `fileWriteMs` metric removed (merged into
  `serializeLoopMs`).

- **Git cache background builds now fail open instead of hanging silently.**
  Startup git-cache warmup now bounds git metadata probes and cold `git log`
  builds, including the stdout parser path. If primary indexes or git
  subprocesses stall, `xray serve` marks the cache path terminal and emits a
  `gitCacheReady` reason instead of leaving `gitCache=absent` forever.

- **Autosave transient memory reduced further by streaming save.**
  `save_sharded` now streams directly to disk (see above), so
  `periodic_autosave` no longer produces GB-scale transient compressed
  buffers. `force_mimalloc_collect()` is retained for residual encoder
  allocations. Measured on Shared: autosave WS spike ~+19 MB (was
  ~+900 MB after the previous mimalloc-collect fix, ~+2 GB before that).

- **`xray_grep` adds `filesOnly=true`, `invert=true`, and a literal-glob
  warning for `file=`.**
  - `filesOnly=true` strips per-file payload to `{path, occurrences}` only
    (no `lines` / `lineContent` / `score`), letting callers ask the
    `grep -l` question without tripping the global response byte cap or
    paying for line bodies. Works across `substring`, `phrase`,
    `lineRegex`, and the normal token mode.
  - `invert=true` lists in-scope files that did NOT match (`grep -L`).
    Implies `filesOnly=true`. Strictly requires an explicit scope
    (`file=`, `dir=`, `ext=`, or an exact file path) — without one, the
    inverted complement would silently span the entire indexed corpus,
    which is rarely intended. Adds `summary.totalFilesInScope` and
    `summary.totalFilesWithMatches` for transparency.
  - When `file=` contains glob metachars (`*`, `?`, `[`, `{`) AND the
    search returns zero files, a one-shot
    `summary.warnings.fileFilterLiteralGlob` warning fires. `file=`
    entries are case-insensitive substrings, not globs — the warning
    points users to `ext=` and substring forms instead of letting them
    assume the corpus has no matches.
  - Truncation hint (`summary.hint` on oversize `files` responses) now
    mentions `filesOnly=true` as a remediation alongside `countOnly=true`
    and dir/ext/exclude narrowing.
- **`xray_definitions regex=true` is now case-sensitive (behaviour change).**
  Previously the regex engine was hard-wired to `case_insensitive(true)`,
  which silently made character classes `[A-Z]` and `[a-z]` equivalent
  and produced spurious matches for anchored patterns
  (`^Fetch[A-Z][a-z]+Async$` matched `FetchWithRetryLogicAsync`).
  Regex is now applied to the original-case `DefinitionEntry::name`
  (not the lowercased `name_index` key) and respects case as written.
  Migration: prepend `(?i)` for case-insensitive matching, e.g.
  `(?i)^execute.*async$`. Aligns with `xray_grep` regex behaviour.
- **`xray_fast` glob patterns ending in `*` or `?` now match files with
  extensions (behaviour change).** `maybe_glob_to_regex` previously
  produced fully-anchored `^…$`, so `Invoice?_V?` could never match
  `Invoices_V2.sql` (length-exact rejection). The trailing `$` anchor
  is dropped ONLY when the pattern ends with a glob wildcard (`*` /
  `?`). Patterns ending in a literal character keep strict-suffix
  semantics: `*.cs` still rejects `.csproj` and `.css`; `Use?Service`
  (internal `?`) still requires exact length. New behaviour:
  `Invoice?_V?` matches `Invoices_V2.sql`; `Order*` matches both
  `Order` and `Order123.cs`.
- **`xray_definitions` autoSummary no longer collapses into a single
  `"C:"` bucket on Windows.** When `file=` was omitted, the directory
  grouper took the first path component of the absolute path, which on
  Windows is the drive letter. `build_auto_summary` now passes
  `index.root` as the relativization base when no `file=` scope is
  provided, and `extract_group_directory` strips a stray `X:` segment
  defensively. Grouping now uses real workspace top-level directories.

- **MCP arg-validation hardening (chore).** Three UX/discoverability gaps
  found during edge-case probing of the public tool surface, all in
  `src/mcp/handlers/`. Pure additions — wire format and existing behaviour
  on the happy path are unchanged.
  - `xray_grep regex=true phrase=true` used to silently drop `regex` and
    return phrase results — caller had zero indication their query was
    rewritten. Now hard-errors symmetric with the existing `lineRegex +
    phrase` mutex; the error message names both flags and explains the
    semantic difference (regex against the token index vs phrase against
    raw file content).
  - `xray_definitions containsLine file=["Cargo.toml"]` (or any other
    extension without an active definition parser) used to return an
    empty `containingDefinitions` array silently — indistinguishable
    from a real "no definition at this line" answer. `handle_contains_line_mode`
    now classifies the filter via a tight heuristic
    (`unsupported_extension_hint_candidate`): rejects bare basenames
    (no dot), dotted directory/version fragments (`My.Project`,
    `net8.0`, multi-dotted names), `.gitignore`-style leading-dot
    entries, and suffixes longer than 5 chars or containing
    non-alphabetic characters — only fires on plausible `<base>.<ext>`
    shapes whose suffix is not in the **runtime** `ctx.def_extensions`
    (intersection of `--ext` and parser support). The hint is attached
    AFTER the file-path scan so a substring filter that DOES match
    indexed files (e.g. `User.cs` on a workspace where `cs` is active)
    proceeds normally and only emits the hint on empty results. The
    hint names the extension, lists active extensions, and points at
    `xray_info` for confirmation. A server with `--ext cs` correctly
    hints on `.rs` queries even though the binary was built with
    `lang-rust` (regression of the compile-time-vs-runtime split is
    trapped by a dispatch-level test with a negative assertion against
    the pre-fix wording).
  - `xray_definitions audit=true` already flagged suspicious files
    (size > `auditMinBytes` with zero definitions), but the reason was
    invisible. The audit handler now best-effort sniffs each suspicious
    file's first 4 KB for known macro markers (`proptest! {`,
    `quickcheck! {`, `#[proptest`, `#[quickcheck]`, `lazy_static! {`,
    `thread_local! {`) and attaches a per-file `hint` naming the
    detected markers plus pointing at `xray_grep terms=["fn "]` for
    enumeration. Read failures are silently treated as "no marker" —
    audit is a diagnostic command, not a correctness gate. Helper
    `detect_macro_definition_markers` is `pub(super)` for direct unit
    testing without building a real definition-index fixture.
  9 new tests in `src/mcp/handlers/handlers_tests_misc.rs`: phrase+regex
  mutex, unsupported-ext hint (Cargo.toml integration), no-hint-for-bare-
  basename regression guard, classification matrix (11 assertions
  covering bare basenames, supported extensions, real unsupported
  extensions, restricted-`--ext` server, dotted substring filters,
  edge cases), dispatch-level `Active extensions:` runtime-list pin,
  and three marker-detection cases (proptest, quickcheck, missing
  file, plain-rust negative). `cargo clippy --workspace --all-targets
  --locked -- -D warnings` clean; full suite 2673 passed (was 2664 on
  main, +7 new arg-validation tests). Known optional follow-up: three
  marker strings in `detect_macro_definition_markers` (`#[proptest`,
  `lazy_static!`, `thread_local!`) are not pinned by positive
  fixtures — removing them from the marker list would not fail the
  current tests; adding a single combined fixture covers the gap if
  ever needed.

- **MCP server-initiated response panic guard (P0-1 follow-up).** Closes the
  remaining gap acknowledged in the P0-1a / P0-1 follow-up shipping rounds:
  `handle_pending_response` (the entry point that consumes server-initiated
  response payloads such as the client's `roots/list` reply in
  `src/mcp/server.rs`) ran directly inside `run_server_with_io` with no panic
  protection. The dispatcher panic guard from PR #283 only wraps
  `tools/call`; a panic in workspace-mutation, URI parsing, or response
  payload validation here would propagate up through the event loop, kill the
  MCP server, and surface to the client as an abrupt stdio EOF — losing the
  in-memory indexes. Worse, the handler mutates 5 `WorkspaceBinding` fields
  (`dir / canonical_dir / mode / status / generation`) plus 2
  `Arc<AtomicBool>` ready flags between the `workspace.write()` and the final
  successful exit; a panic mid-block could leave the server pinned to a new
  dir with `status = Reindexing` and `content_ready = true` forever, so every
  subsequent tool call returns `WORKSPACE_REINDEXING` until restart. This
  commit:
  - Wraps the `handle_pending_response(...)` call site in
    `std::panic::catch_unwind(AssertUnwindSafe(...))`; on caught panic
    emits a structured `error!` + `crate::index::log_protocol_event(
    "response/panic", ...)` and continues the event loop (no JSON-RPC
    response is written — this branch handles incoming responses, not
    requests, so stdout stays clean).
  - Adds a new RAII type `PendingResponseStateGuard` next to the existing
    panic-guard helpers. `new(ctx)` snapshots
    `dir/mode/status/generation/content_ready/def_ready` under a brief read
    lock; `dismiss(&mut self)` flips an internal flag. `Drop` returns early
    if `dismissed || !std::thread::panicking()`; on panic-unwind it
    restores all 5 workspace fields (via `ws.set_dir(...)` so the cached
    `canonical_dir` recomputes correctly) and both ready atomics
    (`Ordering::Acquire` on snapshot, `Ordering::Release` on restore,
    matching the rest of the file).
  - Installs the guard inside `handle_pending_response` immediately before
    `ctx.workspace.write()`; calls `state_guard.dismiss()` at the very end
    of the successful mutation block so a late panic in the trailing
    `if roots.len() > 1` warn or surrounding event-loop code cannot undo
    the committed workspace switch. `WorkspaceBindingMode` and
    `WorkspaceStatus` are already `Copy`, so the snapshot does not require
    a new `#[derive(Clone)]` on `WorkspaceBinding`.
  - `#[cfg(test)] pub(crate) const TEST_PANIC_PENDING_RESPONSE_ID: u64 =
    0xDEAD_BEEF;` is the test seam: `handle_pending_response` panics at
    entry if the incoming response id matches. Never compiled into release.
  - 4 new tests in `src/mcp/server_tests.rs`: `_no_op_on_normal_drop` (pins
    both the `dismissed` and `std::thread::panicking()` checks),
    `_rolls_back_workspace_on_panic` (panic mid-mutation restores all 5
    fields + both atomics from snapshot), `_dismiss_blocks_rollback_on_panic`
    (late panic after `dismiss()` leaves new state intact), and
    `_continues_after_pending_response_panic` (end-to-end: server-initiated
    response with `TEST_PANIC_PENDING_RESPONSE_ID` followed by `ping`;
    asserts the ping reply still arrives — proves loop survival). Reviewer
    note: the e2e test fires before the guard is armed (acceptable optional
    hardening — the 3 unit tests above already cover the rollback wiring
    end-to-end on the guard surface). With this PR the entire MCP event
    loop — `tools/call` AND server-initiated responses — is panic-isolated.

- **Workspace-switch panic-rollback (P0-1 follow-up).** Companion to the
  previous MCP dispatcher panic guard: a panic *inside* `handle_xray_reindex`
  or `handle_xray_reindex_definitions`, caught by
  `dispatch_request_with_panic_guard`, could leave the workspace pinned to a
  half-built directory with `WorkspaceStatus::Reindexing` for the rest of the
  server's life — every tool call after that would return
  `WORKSPACE_REINDEXING`. A new RAII type `WorkspaceSwitchPanicGuard` snapshots
  the pre-switch `dir / mode / generation` before the workspace binding is
  mutated; its `Drop` impl checks `std::thread::panicking()` and (only on
  unwind) calls the existing `rollback_workspace_state` (or, for
  no-dir-change reindexes, forces `status = Resolved`). The guard exposes a
  `dismiss()` method which both reindex inners call immediately after the
  coherency commit point (`ws.status = Resolved` + `{content,def}_ready =
  true`), so best-effort post-commit work (cross-load definitions, watcher
  restart, git-cache rebuild) cannot roll the workspace back into a state
  incoherent with the newly-published index. Existing explicit
  `rollback_workspace_state` calls in error branches are untouched (guard is
  panic-only safety, idempotent with manual rollback). 3 new regression
  tests in `src/mcp/handlers/handlers_tests_workspace.rs` cover:
  rollback-on-unwind (panic before dismiss restores dir/mode/generation/status),
  no-op-on-normal-drop (pins the `thread::panicking()` check — regressing it
  would silently undo every successful reindex), and dismiss-blocks-rollback
  (panic after dismiss leaves the new workspace state intact). Known
  remaining gap: `handle_pending_response` in `src/mcp/server.rs` sets
  `WorkspaceStatus::Reindexing` on the client-roots workspace-switch path
  without the same RAII protection — separate follow-up.

- **MCP server panic guard (P0-1a).** A `panic!()` inside any tool handler used
  to propagate up through `run_server_with_io`, kill the server process, and
  surface to the MCP client (VS Code / Claude / Cursor) as an abrupt EOF on
  stdio — losing the in-memory indexes and the entire session context. The
  per-request dispatch is now wrapped in
  `dispatch_request_with_panic_guard(...)` which runs `handle_request` inside
  `std::panic::catch_unwind(AssertUnwindSafe(...))` and returns a JSON-RPC
  `-32603 Internal error: handler panicked: {msg}` on caught panic (built via
  the existing `safe_to_value(JsonRpcErrorResponse::new(...))` path so the
  wire format is unchanged). A new `panic_payload_to_string` helper extracts
  `&'static str` and `String` panic payloads (`panic!("literal")` and
  `panic!("{}", x)` shapes); other payload types collapse to a
  `<non-string panic payload>` marker. The event loop continues with the next
  request, structured `error!` log + `crate::index::log_protocol_event("handler/panic", …)`
  are emitted (stderr only; stdout stays reserved for JSON-RPC). Companion
  RAII fix in `src/mcp/handlers/mod.rs`: `handle_xray_reindex` and
  `handle_xray_reindex_definitions` used to reset their `content_building` /
  `def_building` `AtomicBool` flags only on the normal return path, so a
  panic-converted-to-error would leave the flag stuck at `true` and block
  every subsequent reindex with `ALREADY_BUILDING_MSG` until process restart;
  a new `BuildingFlagGuard` RAII type now resets the flag on every exit path
  (normal, `?`-early-return, unwind). 5 new tests in `src/mcp/server_tests.rs`
  and `src/mcp/handlers/handlers_tests.rs` lock the contract:
  direct guard, pass-through, end-to-end loop survival, panic-payload
  extraction, and build-flag reset on unwind. A `#[cfg(test)]`-only
  `"$test/panic"` method in `handle_request` is the test seam; never compiled
  into release builds. Known follow-up: `WorkspaceStatus::Reindexing` is NOT
  reset on workspace-switch panic — recovery still works because the build
  flag guard lets the next `xray_reindex` proceed, but the status field
  itself needs its own RAII rollback (separate user story).

- **Contributor tooling cleanup (chore).** Fixed 22 pre-existing
  `cargo clippy --workspace --all-targets --locked -- -D warnings` errors on
  `main` (`manual_pattern_char_comparison`, `collapsible_if` x3 collapsed via
  Rust 2024 `&& let` chains, `missing_const_for_thread_local`,
  `needless_return`, `manual_repeat_n` x2, `field_reassign_with_default` x6,
  `type_complexity` x2 — extracted `CurrentBranchCache` and
  `LoadOrBuildDefinitionIndexResult` type aliases). Added `clippy.toml` with
  thresholds `too-many-arguments=7`, `cognitive-complexity=50`,
  `type-complexity=250` so the CI gate stays representative as the codebase
  grows. Extended `.gitattributes` with a full LF/CRLF/binary policy (renormalize
  pass is intentionally deferred to a separate PR to keep this diff
  reviewable). Consolidated every `unsafe { std::env::set_var/remove_var }`
  call site in tests into a single `EnvVarGuard` helper
  (`src/mcp/handlers/handlers_tests_misc.rs`) — made it `pub(crate)`, added a
  `set(key, value)` constructor next to the existing `remove(key)`, and
  migrated 7 raw call sites in `handlers_tests.rs` and `arg_validation.rs` to
  use the guard; the only 4 remaining raw env-mut calls in the repo are
  inside the helper itself. Serialization via the existing
  `STRICT_ARGS_ENV_LOCK` (re-export of `PROCESS_ENV_LOCK`) is unchanged. CI
  workflow doc-comment documents why `cargo clippy` is not yet wired into the
  `feature-matrix` job (pre-existing `dead_code` / `unused_imports` under
  `--no-default-features` from `pub(crate)` helpers in
  `mcp/handlers/callers.rs` and a `#[cfg(test)]` helper in
  `definitions/incremental.rs` — gating those with `#[cfg(...)]` is the
  follow-up). All 2760 tests pass; `cargo clippy --workspace --all-targets
  --locked -- -D warnings` clean on default + `--all-features` (which are
  identical for this crate today).

## 0.2.7 (2026-05-16)

- **Shallow-clone awareness across all `xray_git_*` tools.** All git tool responses (`xray_git_history`, `xray_git_diff`, `xray_git_authors`, `xray_git_activity`, `xray_git_blame`, `xray_branch_status`) now inject a `shallowClone` field when the repo's `.git/shallow` file exists — carries `isShallow=true`, `boundaries: ["<hash>", ...]`, and a single-line `warning` that names the graft hashes (first 12 chars), explains that history before them is locally invisible, and tells the user to run `git fetch --unshallow`. Solves a recurring debugging trap where investigations on shallow clones (common with VS / `az repos` / dev-box bootstraps that silently use `--depth=N`) silently returned 1-commit-per-file histories that looked like real “file created on this date” evidence — the LLM had no signal that the rest was truncated. Escalation: when a response carries `firstCommit.hash` equal to a graft boundary, the warning is rewritten to explicitly state the reported `firstCommit` IS the graft boundary (NOT the real first commit). `xray_branch_status` additionally exposes `isShallow` + `shallowBoundaries` as native top-level fields. Implementation is a single post-process at `dispatch_git_tool` boundary (`annotate_shallow_clone`) so handlers stay unchanged. Pure addition — no existing field renamed/removed; tools on full-history repos return identical JSON. **Worktree / submodule / gitfile support:** the shallow file path is resolved via `git rev-parse --git-path shallow` (memoised per repo), so linked worktrees and submodules whose `<repo>/.git` is a gitfile pointing at a separate gitdir work correctly — the previous hardcoded `<repo>/.git/shallow` lookup silently returned “not shallow” for them. **Cache invalidation — multi-layer:** `GitHistoryCache` stores a `shallow_fingerprint` (sorted, deduped graft hashes joined by `,`) AND a new per-request freshness gate (`cache_is_fresh_for_shallow`) runs ahead of every cached read in `xray_git_history` / `_authors` / `_activity`, so `git fetch --unshallow` performed against a running server is observed on the very next request (HEAD does NOT move on unshallow, so the existing HEAD-pinning alone would have served stale truncated history forever). The same fingerprint check (`is_valid_for_with_shallow`) gates startup disk-cache load AND workspace-switch reload, so a cache published after switching workspaces also respects current shallow state. **TOCTOU closed in `GitHistoryCache::build`:** the shallow fingerprint is sampled BEFORE spawning `git log`, not after — a race against `--unshallow` during the streaming parse stamps the OLDER fingerprint into the cache, so the next request observes mismatch and triggers a clean rebuild instead of silently freezing the stale snapshot. **Coherency design:** `git::shallow_fingerprint` memoises ONLY the resolved file path (one subprocess per repo, ~5 ms cold) and re-reads the (typically <1 KB) shallow file on every call — ~10–50 µs on Windows NTFS, ~2–10 µs on Linux. No mtime/size memo, no undocumented dependency on filesystem timestamp resolution: a `--depth=N` fetch that rewrites `.git/shallow` with new boundaries is detected even if the filesystem reports an unchanged mtime. `FORMAT_VERSION` bumped 1 → 2 to force a one-time rebuild of pre-existing on-disk caches. **Tests (32 new across 4 files):** `git/git_tests.rs` covers detect/no-detect, blank-line tolerance, fingerprint sort+dedup, fingerprint-changes-on-unshallow, warning-text invariants, real `git rev-parse --git-path shallow` resolution, AND a real `git worktree add` regression that asserts `<repo>/.git` is a gitfile and that the shallow file at the resolved gitdir path is picked up (the exact case the hardcoded path used to miss). `git/cache_tests.rs` covers the full predicate matrix: both-None, both-Some, after-unshallow, boundary-changes, became-shallow, HEAD-mismatch-wins. `mcp/handlers/git_handler_tests.rs` covers `annotate_shallow_clone` (no-op for non-shallow / error / missing-repo, injection for shallow, escalation when `firstCommit.hash` equals boundary, no escalation otherwise) AND the freshness predicate (both-None, after-unshallow drift, became-shallow, fingerprints match). `mcp/handlers/handlers_tests_git.rs` adds two real e2e dispatch tests against `xray_git_history`: cache stamped Some + live repo non-shallow asserts the response hint does NOT contain `from cache` (CLI fall-through), and the positive control with matching shallow state asserts the cache IS used. All 2760 tests pass; clippy clean on all changed files.

- **`xray_callers` — mid-tree interface expansion + de-noised `interface_vias_caveat` (one PR, two related fixes).** Pre-fix, `expand_interface_callers` ran ONLY at `current_depth == 0`, so callers reachable through interfaces of intermediate tree nodes were silently dropped — even with the default `resolveInterfaces=true`. Investigations with chains of DI-injected interface layers had to issue follow-up `xray_callers class=I<X>` calls per intermediate class to recover the missing branches. The condition is now `current_depth == 0 || (parent_class implements an interface declaring this method)` — depth>0 expansion is gated by a new shared helper `interfaces_declaring_method(class, method, def_idx)` that returns only interfaces from `class.base_types` that actually declare a method with the searched name on the interface itself. The gate is intentional: without it, every node would pay the cost of scanning `name_index[method_lower]` inside `expand_interface_callers` for popular method names (`Dispose`, `Equals`, `ToString`). Mid-tree `expand_interface_callers` calls now recurse with `current_depth` (NOT `current_depth + 1` and NOT the previously-hardcoded `1`) — the interface walk is a *sibling* search whose results are appended at the same visible tree level as direct callers, so consuming an extra depth level would silently drop nodes when the visible tree level equals `max_depth`. This also fixes a pre-existing depth-0 off-by-one (root-level interface-walk branches used to consume one extra depth level relative to direct-caller branches). Per-builder dedup `iface_expand:<iface>:<method>` in `self.visited` prevents re-expanding the same (class, method) pair across multiple branches. Per-builder cache `interface_lookup_cache: HashMap<(class_lower, method_lower), Vec<String>>` keeps the gate at O(unique pairs) instead of O(nodes). The same `interfaces_declaring_method` helper now also gates `interface_vias_caveat`, fixing a latent false-positive: previously, `Foo : IDisposable, IMyThing` with a query for `DoWork` would surface `class=IDisposable` as a recommended re-run target, even though `IDisposable` does not declare `DoWork`. Hint wording updated to "interface(s) declaring `<method>`" to reflect the tighter semantics. Tests in `src/mcp/handlers/advisory_hints.rs`: 5 new unit tests for `interfaces_declaring_method` (no-interface class, IDisposable-only base + unrelated method, single match, deterministic sort across multiple matches, ambiguous-short-name union); new `interface_vias_skips_interfaces_without_matching_method` (regression for the false `class=IDisposable` recommendation); existing `interface_vias_*` tests updated to wire interface methods into their fixtures (the gate was already implicit in the real index since AST captures interface method bodies; tests now match production shape). Tests in `src/mcp/handlers/callers_tests.rs`: `test_advisory_interface_vias_emitted_when_class_implements_interface` updated to add an interface method def so the new gate is satisfied (and `base_type_index` index-shift documented); new end-to-end `test_mid_tree_iface_expansion_finds_caller_through_sibling_impl` builds a `Worker.Foo ← Impl1.Mid ← (IMid sibling-impl walk) → Impl2.Mid ← Consumer.Run` chain and pins three contracts in one test: (a) `Consumer.Run` surfaces at depth 2 with `resolveInterfaces=true` AND `max_depth=2` (this assertion fails if the recursive depth handoff is reverted to `current_depth + 1`), (b) `Consumer.Run` is absent with `resolveInterfaces=false` (no interface walk at all), (c) `Consumer.Run` is absent with `max_depth=1` (depth budget exhausted before expansion site). Companion `test_root_iface_expansion_honors_visible_depth_budget` independently locks the depth-0 (root-level) branch of the same recurse fix: fixture `ConcreteImpl1.Method (no direct callers) ← (root IFoo→ConcreteImpl2 walk) ← Caller.Run ← RootCaller.Top` with `max_depth=2`; asserts `RootCaller.Top` at visible depth 2 (fails under the same `current_depth + 1` mutation). All 2624 tests pass.

## 0.2.6 (2026-05-11)

- **`xray_definitions` schema guidance for optional filters and `containsLine`.** The `attribute` and `baseType` parameter descriptions now explicitly tell MCP clients to omit unset optional strings instead of passing empty strings. `containsLine` now advertises its `>= 1` line-number requirement, the need for a real `file` path, and the fact that it switches the request into line-containment lookup. Runtime validation and query semantics are unchanged.

- **MCP tool schema cues for unbounded outputs (`xray_callers`, `xray_fast`, `xray_git_history`).** Top-level tool descriptions only — no runtime, contract, or parameter changes. `xray_callers` description now points LLMs at `productionOnly=true` for prod-only call-tree investigations and tells them to reduce `depth=` / tighten `class=`/`excludeDir=` instead of raising `maxCallersPerLevel` when `perLevelTruncated=true` is returned (existing parameter was undersold in the schema, so agents kept missing it). `xray_fast` description now states the result list is unbounded and recommends `countOnly=true` for presence/scale checks plus `dir=`/`ext=`/`maxResults=` for scoping on large repos. `xray_git_history` replaces the soft "Use date filters to narrow results" line with an explicit unbounded-list cue mentioning `from=`/`to=`/`author=`/`message=`/`maxResults=`. Pure documentation/discoverability fix; `cargo check` clean.

- **`xray_git_history` / `xray_git_authors` / `xray_git_activity` — HEAD-pinned cache invalidation for empty results (correctness fix).** The in-memory git history cache used to return cached empty results indefinitely, even after the repo HEAD moved. A query for a file that was added (or first matched a new author/message/date filter) AFTER the cache was built returned a stale empty result, silently producing a false negative ("file has no history" / "no commits matched"). Empty cache results are now HEAD-pinned: when the cache returns zero rows AND the repo's live HEAD differs from the cache's snapshot HEAD, the handler falls through to the authoritative `git log` CLI fallback. Non-empty cache results are unchanged (the cache is monotonic for files already known) and the extra `git rev-parse HEAD` call is paid only on empty results, so non-empty queries see zero overhead. The `xray_git_activity` `includeDeleted=true` post-filter is unaffected: a known path that the cache populates and `includeDeleted` then trims to zero is still served from cache. Cache `read()` lock is now released before any git subprocess (`rev-parse HEAD`, `ls-files`) to avoid blocking concurrent cache rebuilds.

- **`scripts/setup-xray.ps1` hardening — tracked compact MCP configs now fail closed instead of reporting false success.** A tracked `.vscode/mcp.json` shaped as `{"servers":{}}` cannot be safely round-tripped by the line-based smudge/clean filter without changing the canonical tracked formatting. Setup now treats “filter installed but snapshot injection failed” as a hard error: it rolls back filter artifacts and exits non-zero instead of completing with no registered xray server. `scripts/mcp-filter/test-vscode-tracked.ps1` now covers this compact tracked case.

- **`scripts/setup-xray.ps1` follow-up hotfix — local git protection now survives repo `.gitignore` re-include rules.** Some repositories ignore `.vscode/*` but explicitly re-include `!**/.vscode/mcp.json` in tracked `.gitignore`. That higher-priority negation overrides `.git/info/exclude`, so the installer could correctly append `.vscode/mcp.json` to `.git/info/exclude` and Git would still show it as untracked. After writing the exclude entry, setup now verifies the effective ignore result with `git check-ignore`; if a repo `.gitignore` keeps `.vscode/mcp.json` visible, setup creates a local untracked `.vscode/.gitignore` containing `mcp.json` (and hides that helper too). If the helper itself is re-included, setup now fails closed, removes freshly generated files, and rolls back exclude lines added by the failed run. The standalone installer regression suite now covers this Shared-style `.gitignore` precedence case on PS 7 + PS 5.1. For root `.mcp.json`, where no closer per-directory override exists, setup now fails closed, removes a freshly generated file, and rolls back its exclude line if git protection is ineffective.

- **`scripts/setup-xray.ps1` follow-up hotfix — rerun after a partial failed install now restores git protection.** If the previous broken in-memory launch had already created an untracked `.vscode/mcp.json` with an `xray` entry, a rerun could warn that the entry already existed, accept the default "do not update" answer, and skip the final git-protection path because `$writeVscode` had been set to `$false`. The installer now tracks this as a recovery case: it leaves the existing config unchanged but still adds untracked generated MCP configs to `.git/info/exclude`, so `git status` stays clean. The same recovery flag exists for Copilot CLI `.mcp.json`. This follow-up also switches git-repo detection from `Test-Path <repo>/.git` to `git -C <repo> rev-parse --show-toplevel` and normalizes to the real worktree root before writing configs, so non-standard worktree layouts do not skip git protection.

- **`scripts/setup-xray.ps1` hotfix — documented in-memory bootstrap no longer crashes before git protection.** The README A1 launch form (`& ([scriptblock]::Create((Invoke-WebRequest ...).Content))`) runs the script body from memory, where `$MyInvocation.MyCommand.Path` is `$null`. The merged `perf/setup-xray-scan-prune` path called `Split-Path -Parent $null` while configuring the MCP filter and aborted after creating `.vscode/mcp.json` but before the final git-protection block could add untracked generated configs to `.git/info/exclude`. The hotfix null-guards both filter call sites and lets `Install-McpFilter` accept `$null` / empty `-ScriptDir`, forcing the embedded filter fallback. `scripts/mcp-filter/test-standalone-install.ps1` now exercises file-based, in-memory, partial-rerun recovery, and repo `.gitignore` negation setup on PS 7 + PS 5.1, enables both VS Code and Copilot CLI in the fresh install paths, and asserts `.vscode/mcp.json` stays hidden with `git status --short` clean even when `.git/info/exclude` is overridden by a tracked `.gitignore` rule.

- **`scripts/setup-xray.ps1` — four production install-path fixes
  (`perf/setup-xray-scan-prune`).**
  1. **`Get-DetectedExtensions` rewrite** (140–284× speed-up on
    representative repos): replaced the recursive
    `Get-ChildItem -Recurse -Force -ErrorAction SilentlyContinue` walk
    with an explicit stack-based DFS that prunes at directory
    boundaries (skips `.git`, `node_modules`, `target`, etc. before
    descending), skips reparse points via
    `[IO.File]::GetAttributes -band [IO.FileAttributes]::ReparsePoint`
    so junctions/symlinks can’t cause infinite loops, and widens the
    `try/catch` blocks so a single unreadable directory or
    permission-denied file no longer aborts detection. Tracked test
    coverage: `scripts/test-detect-extensions.ps1` (7 cases including
    pruned-dir, deep-extension, reparse-point, and
    permission-denied; both PS 7 and PS 5.1).
  2. **PS 5.1 stderr-leak fix in `Test-IsTrackedFile` /
    `Get-ResolvedGitDir` / `Get-ResolvedGitCommonDir`.** Under PS 5.1,
    native-command stderr (e.g. `git ls-files --error-unmatch` for an
    unknown path) becomes a `NativeCommandError` ErrorRecord; with the
    script-scope `$ErrorActionPreference = 'Stop'` it becomes
    terminating BEFORE `2>&1` can capture it, aborting the install
    with `git.exe : error: pathspec '…' did not match any file(s)`.
    Fix: function-scope `$ErrorActionPreference = 'Continue'` in those
    three helpers so explicit `$LASTEXITCODE` checks remain the source
    of truth across both runtimes.
  3. **Embedded MCP filter scripts as fallback for the bootstrap
    one-liner / Option A2 install path.** `Install-McpFilter`
    previously failed with `Filter source missing: <tmp>\\mcp-filter\\smudge.sh`
    when `setup-xray.ps1` was executed in-memory by the documented
    `iex (irm …/setup-xray.ps1)` one-liner or downloaded to `%TEMP%`
    by Option A2 (no `mcp-filter/` sibling on disk). The script now
    embeds `$Script:EmbeddedSmudgeSh` / `$Script:EmbeddedCleanSh`
    (single-quoted here-strings, byte-equal to the canonical
    `scripts/mcp-filter/{smudge,clean}.sh`) and `Install-McpFilter`
    prefers on-disk source when present (clone case — local edits to
    the canonical `.sh` files take effect immediately) and falls back
    to the embedded constants otherwise. Trailing-LF normalization
    enforces byte-equality on both branches. Canonical `.sh` files
    are unchanged; embedded copies are a redistribution payload for
    the standalone case. Drift between the two is caught by
    `scripts/mcp-filter/test-embedded-sync.ps1`.
  4. **PS 5.1 `git config` argument-quoting fix.** PS 5.1's native-
    command argument passing strips embedded `"` from
    `git config --local filter.<n>.smudge "bash \"$(…)/smudge.sh\" arg"`,
    which then word-splits and aborts with `error: no action
    specified`. PS 7+ uses `Standard` argument passing and escapes
    correctly. Fix: pre-escape `"` → `\"` ONLY when
    `$PSVersionTable.PSVersion.Major -lt 6`. Stored config value is
    byte-identical across runtimes; smudge filter actually fires on
    `git checkout` post-install.

  Three new tracked PowerShell tests (whitelisted in `.gitignore`)
  guard these fixes:
    * `scripts/test-detect-extensions.ps1` (7 cases) — detection
      correctness + perf-relevant pruning behavior.
    * `scripts/mcp-filter/test-embedded-sync.ps1` (2 cases) —
      AST-extracts the embedded `.sh` constants from `setup-xray.ps1`
      and asserts byte-equality to the canonical disk source.
    * `scripts/mcp-filter/test-standalone-install.ps1` (100 assertions
      across PS 7 + PS 5.1 file-based, in-memory, partial-rerun,
      `.gitignore` negation, and fail-closed cleanup rounds) — stages
      `setup-xray.ps1` to a temp dir with NO `mcp-filter/` sibling,
      runs the production install, asserts filter scripts written
      byte-equal via `[IO.File]::ReadAllBytes`, snapshot.txt written,
      all three filter config keys (`smudge`, `clean`, `required=false`)
      wired, asserts untracked `.vscode/mcp.json` is hidden via
      `.git/info/exclude` with `git status --short` clean, and — critical
      mutation guard for the PS 5.1 quoting fix — forces
      `git checkout HEAD -- .mcp.json` and asserts smudge actually fires
      (xray entry re-injected).

- **`README.md` / `docs/installation.md` — fix the `setup-xray.ps1`
  bootstrap one-liner.** Two field-reported papercuts on Windows
  PowerShell 5.1 (the default `powershell.exe` on Windows): (1) the
  documented A1/A2 `Invoke-WebRequest` calls were missing
  `-UseBasicParsing`, so on 5.1 they fell back to the IE rendering
  engine — which (a) blocks with a "Security Warning: Script Execution
  Risk" prompt and (b) parses the script's `.SYNOPSIS` /
  `.DESCRIPTION` block as HTML and dumps it to the success stream;
  (2) the example `-RepoPath C:\Repos\MyProject` looked like a
  placeholder but was a literal path — users who copy-pasted hit
  `Repository path not found: C:\Repos\MyProject` and an immediate
  exit. Fix: add `-UseBasicParsing` to all four `Invoke-WebRequest`
  call sites (no-op on PowerShell 7+) and drop the broken `-RepoPath`
  example so the script's interactive prompt
  (`Read-Host 'Enter the path to the target repository'`) takes over.
  The trailing-tip block in both files documents `-RepoPath <path>`
  as the way to skip the prompt for non-interactive use.

- **`scripts/setup-xray.ps1` — extend smudge/clean filter to tracked
  `.vscode/mcp.json` (`xray-vscode-mcp`).** The original filter
  migration covered only `.mcp.json` (Copilot CLI). Field deployment
  hit the same `git pull` abort hazard on a shared repo where
  `.vscode/mcp.json` is also tracked upstream — the legacy
  skip-worktree fallback for VS Code masked local edits from
  `git status` but not from the merge engine, so the next upstream
  change to `.vscode/mcp.json` aborted the pull with the same
  confusing "local changes would be overwritten" error. The fix
  installs a second, parallel filter (`xray-vscode-mcp`,
  `<git-common-dir>/xray-vscode-mcp/`) that uses the same
  `smudge.sh`/`clean.sh` source scripts as the Copilot CLI filter,
  parameterized by a positional container-key argument
  (`mcpServers` for `.mcp.json`, `servers` for `.vscode/mcp.json`).
  The bash arg is validated against `/^[A-Za-z_][A-Za-z0-9_]*$/`
  before being spliced into the perl regex; the PowerShell
  `Install-McpFilter` / `Uninstall-McpFilter` helpers
  `[ValidateSet]` the key on the way in. Backward compat: smudge
  with no args defaults to `mcpServers`, so existing
  `.git/config` filter sections written by previous installs keep
  working after the script update. The same fail-closed rollback
  applies to the VS Code branch (a tracked-upstream
  `.vscode/mcp.json` whose filter install fails refuses the legacy
  `ConvertTo-Json` + skip-worktree fallback and aborts the VS Code
  section of the install). The Uninstall flow tears down BOTH
  filters in one pass (each independently exit-code-checked), and
  the post-uninstall stat-cache refresh now covers both files so
  `git status` is clean after `setup-xray.ps1 -Uninstall` on either
  setup. Tests: `test-roundtrip.ps1` extended to 11 cases (5
  Copilot CLI fixtures + 2 VS Code fixtures + CRLF byte-exact
  variants for both shapes + backward-compat path + invalid-key
  passthrough); new `test-vscode-tracked.ps1` (36 assertions)
  reproduces the exact pull-abort scenario and proves the filter
  prevents it through install, upstream pull, stash/pop, reset
  --hard, branch switch, and clean uninstall. `test-e2e.ps1` and
  `test-worktree.ps1` continue to pass unchanged.

- **`README.md` / `docs/installation.md` — bootstrap commands for
  `setup-xray.ps1` without cloning the repo.** Quick Setup now
  documents three launch modes side-by-side: A1 a one-liner that
  fetches and executes the script in-memory via
  `[scriptblock]::Create((Invoke-WebRequest …).Content)`; A2 a
  download-then-run form that saves the script to `%TEMP%` for
  audit before running; A3 the original clone-and-run form.
  All three accept the same parameters and resolve to the same
  raw-content URL; the docs note how to pin a release tag instead
  of `main` for reproducibility and how to skip the interactive
  client prompts via `-EnableCopilotCli` / `-EnableVSCode`.

## v0.2.5 (2026-05-08)

- **`docs/di-support.md` — canonical DI-resolution reference (new file)
  + cross-links from README, architecture, and mcp-guide.** The
  "DI-aware" claim was previously fragmented across five places
  (`architecture.md`, `tradeoffs.md` §10, `mcp-guide.md` `class`
  parameter + Limitations, `use-cases.md`, comparison table) and never
  enumerated which DI containers / which call-site shapes actually
  resolve. The new doc is the single source of truth: explains the four
  resolution mechanisms (`base_types` direct match,
  `expand_interface_callers` sibling expansion at depth 0, fuzzy DI
  candidate-file widening, per-method local-variable type inference)
  with file:line references into the live code, lists the exact
  `extract_csharp_var_declaration_types` patterns that are recognised
  (explicit, `new`, cast, `as`, same-class method return, `await
  Task<T>`, pattern matching), enumerates supported .NET DI containers
  (MEDI, Autofac, Lamar, SimpleInjector, DryIoc, Ninject, Castle
  Windsor, Unity, MEF, StrongInject, Pure.DI, Jab, Scrutor) with a
  works/doesn't-work matrix per pattern, and gives recipes for the
  common DI-shaped queries (find callers of a service method,
  enumerate every implementation, locate registrations via grep, work
  around `GetRequiredService<T>()` chains). Cross-links added: README
  Documentation table + new Features bullet, `architecture.md` after
  the caller-tree-verification bullet list, `mcp-guide.md` `class`
  parameter description + rewritten Limitations item ("not tracked" →
  "partially tracked" with the explicit list of inferred patterns).
  Docs-only; no code change.

- **`README.md` — Quick Start sync with the new MCP-filter installer.**
  The Quick Start "Installation → Option A" block still described
  pre-filter behavior: it claimed the script "creates the MCP config
  for VS Code Copilot (Roo Code is optional, prompted separately)" and
  protected configs only via "`--skip-worktree` / `.git/info/exclude`".
  Both bullets are now stale — the Roo install path is disabled
  (`-EnableRoo` is a documented no-op), the script now prompts for
  Copilot Chat AND Copilot CLI as separate opt-ins, and tracked
  `.mcp.json` is protected via the per-clone smudge/clean filter
  introduced in `feat/mcp-filter-driver` (commit 736dab1). Step 3 now
  names both supported clients and the corresponding
  `-EnableVSCode` / `-EnableCopilotCli` switches; step 4 enumerates
  the three protection paths explicitly (smudge/clean filter for
  tracked `.mcp.json`, `--skip-worktree` for tracked
  `.vscode/mcp.json`, `.git/info/exclude` for untracked); the
  Installation Guide pointer also mentions the smudge/clean filter
  design and the Roo no-op note. Docs-only; no code change.

- **`setup-xray.ps1` + `scripts/mcp-filter/` — strict-reviewer-driven
  hardening of the smudge/clean filter migration.** Two reviewer rounds
  on the filter-migration branch (`feat/mcp-filter-driver`) found a
  total of 4 BLOCKERs and 3 MAJOR/NIT issues. All confirmed findings
  are fixed:
    - **BLOCKER 1 (round 1): filter command non-portable on macOS/Linux.**
      `git config filter.xray-mcp.{smudge,clean}` were stored as bare
      script paths. Git invokes filters via `sh -c <command>`, so the
      bare path requires the executable bit on macOS/Linux. Windows
      filesystems do not carry that bit, the script writes the files via
      `[IO.File]::WriteAllText` (no chmod), and `git update-index
      --chmod=+x` only works on tracked paths — these are in `.git/`.
      Fixed in the round-2 form (see BLOCKER 4 below) by storing the
      filter command with an explicit `bash` interpreter.
    - **BLOCKER 4 (round 2): linked-worktree breakage.** Round 1's first
      attempt at BLOCKER 1 stored `bash .git/xray-mcp/smudge.sh`. That
      works for normal repos but silently fails in LINKED WORKTREES
      (`git worktree add`), where the working-tree-rooted `.git` is a
      *file* (containing `gitdir: /path/to/main/.git/worktrees/<name>`),
      not a directory — `bash .git/xray-mcp/smudge.sh` resolves to a
      non-existent path, the filter degrades to passthrough (because
      `required=false`), and any tracked `.mcp.json` checked out in the
      worktree gets the upstream-only form (no xray entry). The follow-up
      attempt at `bash "$(git rev-parse --git-dir)/xray-mcp/smudge.sh"`
      *also* fails for linked worktrees because `--git-dir` returns the
      per-worktree dir at `.git/worktrees/<name>/`, where the scripts do
      NOT live. Fixed by switching to `--git-common-dir`, which returns
      the SHARED main gitdir for both primary and linked worktrees, so
      the filter command resolves correctly in either case. The
      `$(...)` is single-quoted into git config so PowerShell does not
      expand it; git stores it verbatim, and `sh -c <command>` evaluates
      the substitution at filter-invocation time. Verified by the new
      `scripts/mcp-filter/test-worktree.ps1` (8/8 PASS, including a
      mutation check that re-applies the broken `bash .git/...` form
      and confirms it would NOT inject xray inside a linked worktree —
      proving the test is not documentary).
    - **BLOCKER 2 (round 1): `Set-McpFileWithSnapshot` corrupted
      CRLF-tracked files.** The function unconditionally normalized the
      input to LF (`-replace "\`r\`n", "\`n"`) before re-emitting, so a
      tracked `.mcp.json` whose blob ended each line with CRLF would
      always come back from the smudge filter with LF — the round-trip
      property `clean(smudge(canonical)) == canonical` broke and `git
      status` showed the file as dirty. Fixed by detecting the dominant
      separator (CRLF if any CRLF is present, else LF) at the top of the
      function and emitting via `($newLines -join $sep)`. New files
      still default to LF. Matches the smudge filter's own
      separator-detection.
    - **BLOCKER 3 (round 1): silent fallback to `ConvertTo-Json` +
      skip-worktree when filter install failed.** If `Install-McpFilter`
      returned `$false` for a tracked `.mcp.json`, the script silently
      fell back to the legacy `ConvertTo-Json` + `git update-index
      --skip-worktree` path — re-introducing the exact pull-abort /
      silent-rebase damage class that the filter migration was designed
      to replace. Fixed by failing closed: when filter install fails AND
      `.mcp.json` is tracked, the script rolls back any partial filter
      artifacts (`Uninstall-McpFilter`), warns loudly with the reason
      and remediation, and skips Copilot-CLI configuration for the run.
      Other clients (`.vscode/mcp.json`) still configure normally.
      Untracked plain-JSON installs are unaffected.
    - **MAJOR 1 (round 2): `Uninstall-McpFilter` rollback did not check
      `git config --remove-section` exit code.** A failed removal (e.g.,
      locked `.git/config`, permission error) was silently swallowed:
      the function returned `'removed'` while the filter section
      persisted. Combined with the filter-script directory being deleted
      a step later, every future git checkout would invoke a missing
      command. Fixed by capturing `$LASTEXITCODE` after the
      `--remove-section` call, warning with the exit code, and returning
      `'error'`.
    - **MAJOR 2 (round 1): `git config` writes inside `Install-McpFilter`
      did not check `$LASTEXITCODE`.** A failed write to `.git/config`
      (e.g., file locked, permissions) would be silently swallowed and
      the install would report success. Each `git config` call now
      inspects `$LASTEXITCODE`; on non-zero, the function warns with the
      failing operation and exit code, and returns `$false` so the
      caller can take the BLOCKER 3 fail-closed path.
    - **MAJOR 1 (round 1): no regression test for plain-JSON uninstall.**
      The existing `test-e2e.ps1` exercises only the filter path
      (tracked `.mcp.json`, smudge/clean lifecycle). The legacy
      `ConvertTo-Json` + `Remove-XrayServerEntry` path that fires for
      untracked `.mcp.json` had no automated coverage, even though it
      was where the empty-mcpServers regression (fixed earlier in this
      Unreleased block) had hit. Added
      `scripts/mcp-filter/test-plain-uninstall.ps1` with two scenarios:
      (A) xray-only file → uninstall must not leave an empty
      `mcpServers` shell behind; (B) xray + another server → uninstall
      must remove only xray and preserve the other entry verbatim. Each
      scenario is followed by an explicit mutation check that re-creates
      the bug state and confirms the assertion would fire. 14/14 PASS.
    - **NIT (round 1):** `Remove-GitProtection` matched lifted flags via
      `^[a-z]`, which is technically correct because PowerShell's
      `-match` is case-insensitive by default but reads as a maintenance
      trap. Tightened to `^[Sh] ` (S = skip-worktree, h =
      assume-unchanged) with a comment. Behavior identical.
    - **NIT (round 2):** Stale design comments in
      `docs/mcp-filter-design.md` and `Install-McpFilter`'s docstring
      still mentioned `text eol=lf`, `sed`/`awk`, bare filter paths, and
      executable bits. Updated to match the current perl-based,
      bash-prefixed, `--git-common-dir`-anchored, fail-closed
      implementation so future reviewers do not re-approve a reverted
      threat model.

  Validation (each command run in a terminal, not asserted from
  diagnostics):
    * PowerShell parser: `[Parser]::ParseFile setup-xray.ps1` — no errors.
    * PSScriptAnalyzer: only pre-existing warnings (`Write-Host`,
      unapproved verb names from older code, missing BOM). No new
      warnings introduced by the reviewer-driven changes.
    * `bash -n scripts/mcp-filter/clean.sh` and `… smudge.sh` — both OK.
    * `perl -c` on the embedded perl one-liners extracted from clean.sh
      and smudge.sh — both `syntax OK`.
    * `scripts/mcp-filter/test-roundtrip.ps1` — 6/6 PASS (including
      byte-exact CRLF round-trip).
    * `scripts/mcp-filter/test-e2e.ps1` — 27/27 PASS (full lifecycle:
      install, pull, stash, reset, branch switch, uninstall).
    * `scripts/mcp-filter/test-plain-uninstall.ps1` — 14/14 PASS
      (including 2 mutation checks).
    * `scripts/mcp-filter/test-worktree.ps1` — 8/8 PASS (linked-worktree
      smudge resolution + 1 mutation check that proves the
      `--git-common-dir` fix actually matters).
    * Live re-install on `C:\Repos\Shared` — `git config --local
      filter.xray-mcp.smudge` returns
      `bash "$(git rev-parse --git-common-dir)/xray-mcp/smudge.sh"`,
      `git status` stays clean across `checkout`, `pull`, `stash`.
    * Live install on an external untracked-`.mcp.json` enterprise app repo
      — plain-JSON path still works, no regression.

- **`setup-xray.ps1` — silence noisy `pathspec did not match` leak from
  `Test-IsTrackedFile` on PowerShell 7.3+.** The previous fix in this
  release (`$PSNativeCommandUseErrorActionPreference = $false`) prevented
  the script from *terminating* on the expected non-zero exit of
  `git ls-files --error-unmatch <untracked>`, but did NOT silence the
  stderr write — PowerShell 7.3+ wraps native stderr in a
  `NativeCommandError` `ErrorRecord` *before* the `2>$null` redirect can
  swallow it, so the user saw a red `git.exe : error: pathspec ... did
  not match` block on the console at install time even though the script
  continued normally. Replaced `2>$null` with `2>&1` and discarded the
  merged stream via `$null = …`. The merge happens before the wrapping,
  so nothing reaches the error stream. Verified on PS 7.4 against
  an external enterprise app repo (no `.mcp.json`, install run with `-EnableCopilotCli
  -Force`) — install output is now clean. Other `2>$null` use sites in
  the script are not `--error-unmatch`-style probes (mostly `git config`
  / `git update-index` / `git rev-parse`) and do not write to stderr in
  normal operation; they remain unchanged.

- **`setup-xray.ps1` — Roo Code install path disabled.** The
  `.roo/mcp.json` install/restore/uninstall code paths are commented out
  in the script body (Roo install block wrapped in `<# ... #>`, Roo entry
  removed from the uninstall configs array, `.roo/mcp.json` removed from
  the uninstall git-protect loop, and the `Restore-McpJson` call for
  `.roo/mcp.json` commented out in the `-Restore` block). The
  `-EnableRoo` switch is preserved as a documented no-op for backward
  compatibility with caller scripts; passing it does nothing and emits no
  warning. Re-enable by uncommenting the Roo block in the install body
  (search for `Roo support disabled`) and the matching entries in the
  `-Restore` and `-Uninstall` blocks. Verified live on an external enterprise app repo
  (`-EnableRoo -EnableCopilotCli -Force` → no `.roo/` directory created;
  `-Uninstall` no longer mentions Roo at all) and via the filter E2E
  suite (still PASS).

- **`setup-xray.ps1` — uninstall now correctly auto-deletes empty mcp
  config files.** `Remove-XrayServerEntry` had a `@()`-around-`$null`
  pitfall: `PSObject.Properties.Name` returns `$null` (not an empty
  array) when the property collection is empty, and `@($null).Count`
  evaluates to `1`, so the empty-container detection branch never fired.
  Net effect: after uninstall, files like `.mcp.json` that contained
  only the xray entry would be left on disk as `{"mcpServers": {}}`
  instead of being deleted. Fixed by filtering out `$null` before the
  `.Count` check (`Where-Object { $null -ne $_ }`). Also fixed an
  operator-precedence bug on the early-return guard
  (`-not $container.PSObject.Properties.Name -contains 'xray'` was
  parsed as `(-not Name) -contains 'xray'` and always returned `$false`)
  by adding explicit parentheses. Verified live on
  an external enterprise app repo (plain-JSON path) and via the existing
  E2E suite (filter path) — both still 27/27 PASS.

- **`setup-xray.ps1` — fix PowerShell 7.4+ native-error abort on missing
  files.** PowerShell 7.4+ defaults `$PSNativeCommandUseErrorActionPreference`
  to `$true`, which (combined with the script's `$ErrorActionPreference =
  'Stop'`) turned any non-zero exit from a probe like `git ls-files
  --error-unmatch <missing>` into a terminating error mid-install — even
  though stderr was redirected with `2>$null`. This aborted fresh installs
  on repos that did not yet have `.mcp.json` (the `Test-IsTrackedFile`
  probe legitimately returns exit 1 for an absent path). Fixed by
  explicitly setting `$PSNativeCommandUseErrorActionPreference = $false`
  at the top of the script — the codepath already inspects
  `$LASTEXITCODE` after every native invocation, so opting out of the
  auto-throw is safe.

- **`setup-xray.ps1` — git smudge/clean filter for shared `.mcp.json`.**
  Replaces the legacy `skip-worktree` / `assume-unchanged` strategy when
  the target repo tracks `.mcp.json` upstream. The installer drops
  per-clone `clean.sh` / `smudge.sh` / `snapshot.txt` into
  `.git/xray-mcp/`, registers a `[filter "xray-mcp"]` section in
  `.git/config` (with `required = false` so any future filter failure
  degrades to passthrough rather than aborting git), and appends
  `.mcp.json filter=xray-mcp` to `.git/info/attributes`. The xray entry
  is rendered as a single-line JSON object tagged with a
  `_xrayMcpMarker` field — that single-line shape is the contract the
  filter relies on to strip the entry losslessly with a one-line perl
  regex (`print unless /_xrayMcpMarker/`). Net result: `git status`
  stays clean, `git pull` succeeds silently when upstream touches
  `.mcp.json`, `git add` / `git commit` of the file produces an
  upstream-clean blob, and `git stash` / `git checkout` / `git rebase`
  preserve the entry. `setup-xray.ps1 -Uninstall` tears the whole thing
  down (`-DryRun` previews, `-KeepBinary` / `-KeepBackups` opt-outs).
  Filter scripts use perl with `binmode :raw` for byte-exact CRLF
  preservation on Windows; awk/sed were rejected because Git for Windows
  POSIX utilities silently normalize line endings. Covered by
  `scripts/mcp-filter/test-roundtrip.ps1` (byte-exact `clean → smudge →
  clean` round-trip across 5 JSON shapes + synthetic CRLF) and
  `scripts/mcp-filter/test-e2e.ps1` (full lifecycle in a temp clone:
  install / upstream change / pull / stash-pop / reset --hard / branch
  switch / uninstall — 27/27 PASS). User-facing setup and uninstall
  documentation in [docs/installation.md](docs/installation.md#shared-repo-with-a-tracked-mcpjson-smudgeclean-filter);
  full design rationale and rejected alternatives (skip-worktree,
  assume-unchanged, JSONC comment markers, brace-counting parsers) in
  [docs/mcp-filter-design.md](docs/mcp-filter-design.md).

- **Doc fix-up: T-RECONCILE structural restore.** In
  `docs/e2e/infrastructure-tests.md`, the body of `T-RECONCILE: Watcher
  startup reconciliation — catches stale cache files` was wedged into
  `T-WATCHER-DEBOUNCE` since `47f7f3e` (2026-03-16 audit). Body moved
  back under its own heading; test list re-anchored to the live tests in
  `src/definitions/definitions_tests.rs` (`test_reconcile_adds_new_file`,
  `test_reconcile_removes_deleted_file`, `test_reconcile_detects_modified_file`,
  `test_reconcile_skips_unchanged_files`). Surfaced by the post-Group-B
  adversarial review of commit `1d5431c`.
- **Documentation audit (Group B — `docs/e2e/*.md`).** Full pass over every
  tracked end-to-end test plan in `docs/e2e/`. Same shape as Group A:
  validate every cited unit-test name against `src/**/*.rs`, cross-check
  every behavioural claim against live code, present findings, then apply
  batched edits. Highlights:
  - **cli-tests.md** — `xray find` subcommand reference replaced with
    `xray fast` (the `find` alias was removed in the 2026-03-14 audit
    batch); SQL note clarified ("no `lang-sql` Cargo feature; the SQL
    parser is always compiled, unlike the gated `lang-csharp` /
    `lang-typescript` / `lang-rust` / `lang-xml`"); broken
    `2026-04-23_consolidated-fix-plan.md` link unlinkified (file was
    never tracked).
  - **mcp-grep-tests.md** — `T-COUNTONLY-NO-TOKENS` lifted out of
    `T-US16-PUNCT` (structural corruption); T42 truncation rewritten
    against the actual 7-phase cascade in `utils.rs:856-867` and pinned
    to `DEFAULT_MAX_RESPONSE_BYTES = 16_384`; double `---` separator
    collapsed.
  - **mcp-definitions-tests.md** — duplicate `T28f` / `T28g` headings
    disambiguated; `T-HINT-E` test name corrected to
    `test_hint_e_xml_extension_suggests_on_demand` (xml suggests
    on-demand definitions, not `xray_grep`); 4 XML sandbox-traversal
    tests renamed to their actual functions
    (`test_xml_resolve_rejects_dotdot_escape`,
    `test_xml_resolve_rejects_absolute_outside_workspace`,
    `test_xml_resolve_no_substring_collision`,
    `test_xml_resolve_accepts_relative_inside_workspace`); T52 budget
    wording pinned to live constants.
  - **mcp-callers-tests.md** — `T-MULTI-METHOD` body restored
    (`T-BATCH-PARITY` was structurally wedged inside it); T29 corrected
    re Rust empty-callTree (`extract_rust_call_sites` exists at
    `parser_rust.rs:622`); T29a/T29f budget wording expanded with the
    four response-byte constants
    (`DEFAULT_MAX_RESPONSE_BYTES`, `INCLUDE_BODY_MIN_RESPONSE_BYTES`,
    `MULTI_METHOD_RESPONSE_BYTES_PER`, `MULTI_METHOD_RESPONSE_MAX`).
  - **mcp-fast-edit-tests.md** — `T-FAST-SUBDIR` /
    `T-FAST-DIRTY-FLAG` structural corruption fixed (the SUBDIR body
    had been wedged into `T-GREP-RELDIR`); T-EDIT-17/18/19/21/22/23
    rewritten to match the **2-stage** retry cascade after PR #1 (exact
    + opt-in flex-space gated by `expectedContext`); the prior 4-stage
    cascade documentation (strip-trailing-WS, trim-blank-lines) and the
    `trim_blank_lines` helper reference were removed because both
    silent-retry stages were deliberately removed in PR #1; new
    diagnose-first behaviour ("`Text not found` with categorised
    `Nearest match` hint") now cited with the actual surviving
    `test_no_silent_match_*` and `retry_cascade_tests` test names.
  - **git-tests.md** — `T-GIT-08` retitled and corrected to "Git tools
    always registered (no opt-in flag)" with the explicit 9+6 split
    (`handlers::tool_definitions_with_runtime` + `git::git_tool_definitions`);
    `T-CACHE-FALLBACK` and `T-CACHE-ROUTING` got concrete
    `handlers_tests_git.rs` test references (they were empty before);
    `T-CACHE-BACKGROUND`'s unverifiable "~100ms vs ~59s rebuild"
    timing softened to a behavioural claim plus four anchoring tests;
    `T-NOCACHE` extended with the explicit note that `xray_git_diff`
    deliberately bypasses the cache (patches are never cached);
    `T-CACHE-09` "≤ 48 bytes" annotated with the design target of 38
    bytes; T-CACHE-08 / T-CACHE-16 numbering gap explained.
  - **language-tests.md** — `T-AUDIT` test count corrected (`audit_tests.rs`
    holds **25** tests in 6 PARTs, not 22 in 6 categories); T55 gained a
    concrete `test_mixed_cs_ts_callers_ext_filter` reference; T-LOSSY
    relaxed to mention both stderr summary shapes (`{n} lossy-UTF8 files`
    from the def-audit logger and `{n} lossy-utf8` from the content-index
    logger).
  - **infrastructure-tests.md** — fixed nine broken/wrong test citations:
    `test_serialize_response/tool_result_error_returns_internal_error` →
    `test_safe_to_value_returns_error_on_serialization_failure`;
    `test_enable_debug_log_creates_file` →
    `test_create_debug_log_file_creates_file_with_header`;
    `test_routing_tool_names_exist_in_definitions` →
    `test_routing_critical_tools_have_hints`;
    `test_should_invalidate_file_index_data_change_does_not_invalidate`
    → `..._data_change_invalidates` (semantics flipped per MCP-WCH-001);
    `test_is_path_within_logical_match` /
    `..._through_symlink` / `..._traversal_protection` /
    `test_dir_is_outside_through_symlinked_subdir` → actual symlink test
    set in `lib_tests.rs` and `mcp::handlers::tests_*`. T39d realigned to
    the live `COST REALITY` wording (`3-24x cheaper`) and to the trimmed
    `STRATEGY RECIPES` block (header-only reference, full 7-recipe
    catalog now on-demand via `xray_help`). Stale count claims dropped:
    `T-DYNAMIC-DESCS` "12 tests" → 16, `T-FORMAT-VERSION` "7 tests" →
    list of representative tests across `index_tests.rs` /
    `storage_tests.rs` / `cache_tests.rs`, `T-STALE-CACHE` "8 unit
    tests" → 2.
- **Bug-report hygiene.** Removed three `docs/bug-reports/` files whose
  fixes have already shipped on `main`, leaving `docs/bug-reports/`
  scoped to currently-open issues:
  - `2026-04-26_xml-deeply-nested-tree-sitter-flake.md` — addressed by
    the XML on-demand discovery / indexing work (PRs [#214](https://github.com/pustynsky/xray/pull/214),
    [#266](https://github.com/pustynsky/xray/pull/266)).
  - `bug-report_xray-index-freshness-reindex-cache-and-stale-branch-warning_2026-04-28.md`
    — fixed in PR [#259](https://github.com/pustynsky/xray/pull/259)
    (`fix(mcp): live branch warning + force-rebuild on xray_reindex`).
  - `bug-report_xray-unbounded-work-hot-paths_2026-05-03.md` — fixed in
    PR [#257](https://github.com/pustynsky/xray/pull/257)
    (`fix: bound 5 unbounded-work hot paths in xray_edit + xray_definitions`).
- **Documentation audit (Group A — top-level docs).** Full pass over every
  tracked top-level Markdown doc validated each factual claim against live
  code (`xray_info`, `cargo metadata`, `Select-String` of source) and
  brought the docs back in line with the current binary. Shape: present
  findings table per file → user approval → batched edit. Highlights:
  - **README.md** — Rust toolchain bumped 1.83 → 1.91+, removed references
    to the non-existent `lang-sql` Cargo feature (SQL is regex-based and
    always compiled), added `lang-xml` to the default feature list, test
    count refreshed (1200+ → 2600+, verified via `cargo test --no-run
    --list`), E2E count revised (60+ → ~50 parallel + sequential CLI),
    `Use Cases & Vision` link relabelled to `Use Cases & LLM Workflows`.
  - **docs/architecture.md** — added `XMLOnDemand` to the language pipeline
    Mermaid diagram, removed broken `TODO-relevance-ranking.md` link,
    expanded the `handlers/` listing (`edit.rs`, `xml_on_demand.rs`,
    `arg_validation.rs`, `advisory_hints.rs`, `grep_literal_extract.rs`),
    split the Language Support table into persisted-vs-on-demand rows,
    added the XML row to the AST Parser Status table, dropped all
    `lang-sql` references.
  - **docs/cli-reference.md** — surfaced `--respect-git-exclude` in the
    Index / ContentIndex / Serve flag tables, fixed broken
    `architecture.md#supported-languages` anchor → `#language-support`,
    split the index-size figure into in-memory (~324 MB) + on-disk
    (~103 MB LZ4) numbers, clarified that XML parsing is on-demand-only
    via MCP.
  - **docs/mcp-guide.md** — fixed the broken
    `#search-grep--search-inverted-content-index` anchor →
    `#xray-grep--search-inverted-content-index`.
  - **docs/storage.md** — corrected the `ContentIndex` struct snippet to
    list `file_tokens` + `file_tokens_authoritative` (matches current
    `src/lib.rs`), added an uncompressed-size column to the disk-size
    table and refreshed numbers (ContentIndex 241.7 → 223.7 MB LZ4,
    DefinitionIndex ~324 → ~103.1 MB LZ4), split the index-build
    duration row into content (~7-16 s) / def (~16-32 s), expanded the
    `DefinitionIndex` snippet with `selector_index`, `code_stats`,
    `template_children`, `extension_methods`, added
    `receiver_is_generic` to the `CallSite` snippet.
  - **docs/concurrency.md** — flipped the conformance-table row for
    `handle_xray_definitions + containsLine` from "❌ MAJOR-9, fix planned"
    to "✅ conforms (uses `lock_order::content_read` →
    `lock_order::def_read`)" and rewrote the "Enforcement plan" section
    to describe the now-shipped `src/mcp/lock_order.rs` RAII guard module
    + `// LOCK ORDER:` header convention rather than future work.
  - **docs/tradeoffs.md** — added `XML` and `lang-xml` to the supported-
    languages table (with persistence-mode column), removed the
    fictional `lang-sql` row, refreshed the LZ4 ratio rationale to
    cite the canonical 48,599-file / ~350 MB uncompressed / 223.7 MB
    LZ4 benchmark corpus (matching `benchmarks.md`), aligned the
    "Why we chose tree-sitter" rationale with the now-5-language
    reality.
  - **docs/installation.md** — fixed inconsistency where Roo / Cline
    auto-approve examples included `xray_edit` (they now intentionally
    omit it, matching `setup-xray.ps1`'s safer default, with an explicit
    note explaining the choice); added `--respect-git-exclude` to the
    documented `serve` / `content-index` / `def-index` examples and
    flag list with rationale (skip `bin/`, `obj/`, `node_modules/`,
    etc.); refreshed the cold-build time estimate with thread-count
    sensitivity (~25-50 s combined for ~50K C# files, depending on
    thread count, linking to `benchmarks.md`).
  - **docs/benchmarks.md** — bumped Rust toolchain row 1.83 → 1.91+,
    extended the "Last measured" disclaimer to cover May 2026 refactors
    (lock-order RAII, on-demand XML, doc audit), revised the RAM
    estimate from ~500 MB (not measured) to ~600-800 MB estimated with
    a per-component breakdown.
  - **docs/use-cases.md** — title relabelled `Use Cases & Vision` →
    `Use Cases & LLM Workflows`. The previous "Vision: Future Ideas"
    section (Near-term / Mid-term / Moonshots tiers) was reclassified:
    eight items (developer onboarding, PR impact analysis, auto-arch
    docs, code archaeology, smart code review, AI migration planner,
    "explain this outage", "what if I delete X" simulator) are doable
    *today* via LLM-orchestration of existing MCP tools and now appear
    as "Common LLM Workflows You Can Build Today" with concrete
    `tool1 → tool2 → tool3` chains and a callout that `impactAnalysis=
    true` is a real, supported flag (`src/mcp/handlers/callers.rs`).
    Only items that genuinely require new infrastructure beyond
    LLM-orchestration (interactive Live Architecture Map UI; federated
    Cross-Repo Search across multiple xray workspaces) remain in a
    much smaller "Future Infrastructure" section.
  - **docs/e2e/README.md** — refreshed Test Parallelization section: the
    "16 parallel tests" claim (now ~50 isolated MCP scenarios per
    `Start-Job` count in `e2e-test.ps1`), Test Classification table
    expanded across the actual test categories (callers, definitions,
    edit, sync-reindex, watcher, grep/args, info/serve-help, fast,
    git, instructions/policy) with the original IDs as examples
    pointing at `e2e-test.ps1` for the canonical list, Estimated
    Speedup table reframed as order-of-magnitude rather than fixed
    seconds.
  - **docs/e2e-test-plan.md** — verified as a stub-redirect to
    `docs/e2e/README.md`; all nine target files exist, no edits
    required.
  - No code changes in this audit pass. Validation chain for every
    factual claim is preserved in the audit transcript so the reviewer
    can re-run the same `xray_*` / `Select-String` / `cargo` commands.

- **XML config discovery hints — close the `xray_grep ext=["xml"]` 0-results bypass.** Fixes the user-story scenario where an agent narrowed `xray_grep` by `ext=["xml"]`, got 0 matches because the workspace uses `.manifestxml`/`.config`/`.csproj`/etc., and fell back to PowerShell `[xml]` parsing instead of `xray_definitions` on-demand. Three independent surfaces patched, each with its own regression test:
  - **System-prompt block (`tips.rs::render_language_instruction_blocks`):** the XML on-demand section now lists the full extension whitelist (`.xml`/`.config`/`.csproj`/`.vbproj`/`.fsproj`/`.vcxproj`/`.props`/`.targets`/`.nuspec`/`.vsixmanifest`/`.manifestxml`/`.appxmanifest`/`.resx`), clarifies the path works **regardless of `--ext`**, includes a `xray_fast pattern=["*.<ext>"]` discovery recipe, and explicitly warns that `xray_grep ext=["xml"]` does NOT match `.manifestxml`/`.csproj`/`.props` (different ext tokens — list each ext explicitly OR use `xray_definitions` on-demand).
  - **`xray_grep` zero-result hint (`grep.rs::inject_grep_ext_hint`):** when the request narrows by an XML-shaped `ext=` filter (any extension in the on-demand whitelist) and totalFiles=0, the response now carries a new `summary.xmlOnDemandHint` that points at `xray_definitions file=["<path>"] name=["<element>"] includeBody=true` and the `xray_fast` discovery recipe. The hint is independent of the existing `summary.hint` for non-indexed extensions and coexists with it (existing `inject_grep_ext_hint` tests unchanged).
  - **`xray_definitions` glob detection (`xml_on_demand.rs::try_intercept`):** `file=["*.xml"]`/`file=["q?.xml"]`/`file=["[abc].xml"]` patterns are now rejected with a typed actionable error pointing at `xray_fast pattern=["<glob>"]` BEFORE the Windows `canonicalize()` call. Previously the request bubbled up `os error 123` (ERROR_INVALID_NAME) — opaque and non-recoverable for the agent.

- **`xray_grep` response: actionable rewrite suggestion when auto-switched to phrase mode.** When a substring query is auto-switched to phrase mode because terms carry tokenizer-stripping characters (spaces, punctuation, brackets, generics, namespace separators), the response's `recommendedNextQueries` now leads with a concrete drop-in replacement: re-tokenize the input into clean identifiers and run them in substring `mode="and"`. This is the right answer for the overwhelmingly common case (a pasted method/type signature like `DeleteAsync(IEnumerable<CatalogIndexDocumentBase>` or `commandType: CommandType.StoredProcedure` looking for callers/references) and runs at substring-search cost (typically <1ms) instead of phrase-search cost (~100ms+). Concretely:
  - Tokens come from the same `crate::tokenize` algorithm the content index uses, with `min_len=2` to drop single-character noise (`i`, `T`).
  - Order is preserved (first occurrence wins) and duplicates are removed, so the suggestion is stable across runs and human-readable.
  - `mode="and"` is added only when 2+ tokens survive (AND vs OR is identical for a single token, so the field is omitted to keep the suggestion minimal).
  - The active `ext` scope is propagated verbatim, so the rewritten query targets the same files.
  - The pre-existing `lineRegex=true` suggestion is preserved as a secondary fallback for the case where the punctuation IS the search intent (regex anchors, exact bracket structure, raw operator strings).

- **`xray_edit` response: explicit `writeStatus` + `reindexStatus` fields.** Disambiguates the most common cognitive footgun in the response shape: historically only `skippedReason` appeared next to `applied`/`diff`, which read as "the EDIT was skipped" — but the field has always described the *index-update* outcome, not the write. The write itself always succeeded by the time the field could appear. Real writes (not `dryRun`) now include two new top-level fields:
  - `writeStatus`: always `"committed"` (the bytes are on disk — atomic temp+rename verified).
  - `reindexStatus`: `"completed"` when the in-process index was refreshed, `"skipped"` when the file is out of indexing scope (`outsideServerDir` / `extensionNotIndexed` / `insideGitDir`).
  - `reindexSkipReason`: only emitted when `reindexStatus="skipped"`, mirrors the value previously found in `skippedReason`.
  - `skippedReason` is kept as a deprecated alias — it still carries the same value, so existing consumers continue to work unchanged. New consumers should read `reindexStatus` + `reindexSkipReason` instead. Multi-file responses apply the same shape per file in the `results[]` array.

- **Save-failure hardening: 3 remaining sites covered (commit `e64ed47` follow-up).** The `build → save → drop+reload` anti-pattern that was fixed in `build_or_load_content_index` and `handle_xray_reindex_definitions_inner` (commit `e64ed47`) also lived in three other index-publish call sites. All three now mirror the same fix: when the disk save fails, the freshly-built in-memory index is kept and the drop+reload step is skipped — otherwise the rename-not-atomic semantics on Windows could let a stale on-disk shard be re-read on top of the fresh build.
  - `cross_load_definition_index` ([src/mcp/handlers/mod.rs](src/mcp/handlers/mod.rs)) — workspace-switch background build path. Save failure no longer drops the freshly-built `new_idx`.
  - `load_or_build_content_index` ([src/cli/serve.rs](src/cli/serve.rs)) — cold-start content build path. Save failure no longer drops the freshly-built index; allocator-fragmentation drop+reload is preserved on the success path (~1.5 GB RSS savings retained).
  - `load_or_build_definition_index` ([src/cli/serve.rs](src/cli/serve.rs)) — cold-start definition build path. Same shape: save-success keeps drop+reload for compact memory; save-failure keeps the fresh in-memory index.
  - Three documentary regression tests added (one per site) pin the contract "save fails → fresh data in memory".
  - Exposure pre-fix had two failure modes depending on whether a previous on-disk shard existed:
    1. **No previous shard (clean cold start):** save fails → drop+reload's `load_*_index` fails → rebuild fallback rescues correctness at ~2× build cost, blocking `contentReady` / `definitionsReady`. Perf-only.
    2. **Previous shard exists and is readable (re-cold-start, `cross_load` after switch back, etc.):** save fails (Defender lock, full disk, read-only target file) → drop+reload's `load_*_index` reads the surviving stale shard → stale data silently re-published while the handler reports fresh build counts via `contentReady` / `definitionsReady`. Correctness bug, same shape as the original e64ed47 hazard.
  - The three new tests are documentary smoke tests only (cache short-circuit + rebuild fallback prevent a stale-shard mutation-killer fixture from working on these sites — see each test's doc-comment for the structural analysis). The mutation-killing variant for the same bug class already exists in `test_handle_xray_reindex_definitions_inner_save_failure_does_not_publish_stale_shard` for the sibling reindex path that always rebuilds. See `user-stories/IMPORTANT_user-story_xray-save-failure-drop-reload-pattern_2026-05-03.md` for the full backlog item this closes.

- **Periodic autosave is ~5× faster on large workspaces (W1+W2+W3).**
  On the 78K-file Shared workspace (657 MB content index + 238 MB
  definition index), `Periodic autosave complete` wall-clock dropped
  from ~12.3 s to ~2.4 s. Three independent wins compound:
  - **W1 — parallel content + definition save.** `periodic_autosave` in
    `src/mcp/watcher.rs` now spawns content and definition serializes
    concurrently under `std::thread::scope`. They take separate
    `RwLock`s and write to separate files, so the smaller def-index
    save (~0.7 s) overlaps entirely inside the content-index save
    (~2.1 s). On Shared this collapsed 9.3 s + 2.4 s sequential into
    ~max(2.1 s, 0.7 s) ≈ 2.1 s wall-clock for the save phase. The
    historical hold-read-lock-during-serialize choice is preserved
    per-thread (cloning the index would double peak RSS by ~2 GB and
    risk OOM on 16 GB dev machines per
    `user-stories/user-story_xray-autosave-clone-peak_2026-05-02.md`).
  - **W2 — parallel per-shard serialize+compress.** `save_sharded` in
    `src/index.rs` now runs the four `bincode + lz4_flex` shard encode
    passes in parallel via `std::thread::scope`, mirroring the
    pre-existing parallel-decode path. Shard outputs are reassembled
    in stable `shard_idx` order before the file write. Content-index
    serialize loop dropped from ~4.3 s to ~1.1 s (4 cores × ~150 MB/s).
    The `T: serde::Serialize + Sync` bound is now required on
    `save_sharded`'s entry type — `ContentEntry` and `DefinitionEntry`
    already satisfy it.
  - **W3 — 1 MB BufWriter for the index file write.** The default
    `BufWriter::new` 8 KB buffer issued ~84K `WriteFile` syscalls per
    657 MB index save, each round-tripping through Defender filter
    drivers. `BufWriter::with_capacity(1 << 20, file)` cuts that to
    ~660 syscalls and lets the kernel coalesce writes more
    aggressively. Content-index `fileWrite` dropped from ~4.7 s to
    ~0.75 s on Shared NVMe.
  - **AUTOSAVE intervals reverted to 300 s quiet / 600 s max.** The
    2026-05-05 bump to 900 s / 1800 s — added to keep a 65 s monolithic
    autosave off the steady-state path — is no longer needed; at 2.4 s
    wall-clock the cadence cost is back below 1 % of wall-clock, so
    the original 5 min / 10 min force-kill recovery window is restored.
  - **Per-shard timing instrumentation** stays in `save_sharded` for
    future tuning: `serializeLoopMs` and `fileWriteMs` are added to
    the `indexSave` `PHASE` log line; per-shard breakdown
    (`shard_idx`, `entries`, `serialize_compress_ms`, `compressed_bytes`)
    is emitted at `RUST_LOG=xray::index=debug`.
  - **Periodic rescan also parallelized.** The earlier sequential
    content + definition reconcile in `periodic_rescan_once` now also
    runs both reconcilers concurrently under `std::thread::scope`, and
    `reconcile_content_index_with_disk_files` was extracted so the
    rescan path no longer double-walks the filesystem (one
    `scan_dir_state` reused by both reconcilers).

- **Index-not-ready gate now returns a structured JSON envelope.** When
  `xray_grep` / `xray_definitions` / `xray_callers` are called before the
  required index has finished building, the dispatch gate no longer
  returns a plain-text `"Content index is currently being built ...
  Please retry in a few seconds."` string. The new envelope
  ```json
  {
    "error": "INDEX_BUILDING",
    "phase": "content" | "definition",
    "message": "<phase> index is being built in the background.",
    "filesIndexedSoFar": <usize>,
    "hint": "Poll xray_info — wait until the matching indexes[] entry has no 'status' field..."
  }
  ```
  lets agents distinguish content vs definition phase, see partial-build
  progress (`filesIndexedSoFar`), and follow a deterministic
  polling target (`xray_info.indexes[].status`). The pipeline metadata
  (`policyReminder`, `totalTimeMs`) is still injected by `finalize_response`,
  so the JSON body remains valid after the optional guidance prefix is
  promoted to a leading text block.
  Implemented in `build_index_not_ready_response` in
  `src/mcp/handlers/mod.rs`; gate sites at the dispatch readiness check
  switched from the old `INDEX_BUILDING_MSG` / `DEF_INDEX_BUILDING_MSG`
  constants (now removed) to the builder. Three new regression tests in
  `handlers_tests.rs` lock the envelope shape per phase, and
  `handlers_tests_misc.rs::test_index_building_gate_carries_pipeline_metadata`
  now asserts on the structured tag rather than the legacy substring.

- **`unknownArgsWarning` is now mirrored into the guidance prefix.** Agents
  that previously surfaced an unknown-argument hint only inside
  `summary.unknownArgsWarning` (e.g. when `topN=15` was passed and
  silently downgraded to `top=10`) routinely missed the warning when they
  scanned only top-level fields, then reported wrong-scope answers as if
  the original argument had been honored. `render_guidance_prefix_if_enabled`
  in `src/mcp/handlers/utils.rs` now also promotes a non-empty
  `summary.unknownArgsWarning` into the prefix as a `⚠ ...` line, so the
  warning appears BEFORE the JSON body. The summary copy is preserved
  unchanged for programmatic clients (and existing tests). The prefix is
  emitted whenever ANY of `nextStepHint` / `policyReminder` /
  `unknownArgsWarning` is present (previously only the first two
  triggered the prefix). One new regression test in `utils_tests.rs`
  covers the unknown-args-only case; the existing
  `test_guidance_prefix_moves_fields_and_recomputes_metrics` was
  extended to assert the new prefix line is emitted.

- **`topN` / `topn` / `topCount` aliased to `top` for `xray_git_authors`.**
  The alias table in `src/mcp/handlers/arg_validation.rs` previously had
  no entry for these LLM-typical synonyms of the `top` argument, so the
  hint fell back to the generic Jaro-Winkler line
  ("Did you mean 'top'? (similarity 94%)"). Combined with the
  warning-buried-in-summary problem above, this turned a routine typo
  into a silently-wrong "top 1 author" report. The alias now emits the
  explicit "Use 'top' instead." form, which the prefix promotion
  surfaces directly to the agent. Three new regression tests in
  `arg_validation.rs` lock the alias entries.

- **`scripts/setup-xray.ps1`: handle locked `xray.exe` on overwrite.**
  `Move-Item` previously failed with `Cannot create a file when that file
  already exists` when the existing `xray.exe` was running as an MCP
  server in another VS Code / Roo instance. The download flow now catches
  the `IOException`, lists the offending PIDs (`Get-Process xray`), and
  either prompts the user to terminate them or kills them silently when
  the new `-KillRunning` switch (or `-Force`) is passed, then retries the
  move. Aborts with an actionable hint if the user declines or no xray
  process is actually running.

## v0.2.4 (2026-05-04)

- **Default `XRAY_GUIDANCE_PREFIX` to ON.** The text-prefix presentation
  mode for `policyReminder` / `nextStepHint` (raw text before the JSON
  suffix) is now the default for all users — previously you had to set
  `XRAY_GUIDANCE_PREFIX=1` explicitly. Set
  `XRAY_GUIDANCE_PREFIX=0|false|no|off` to opt back into the legacy
  behaviour where guidance fields stay inside `summary` of the JSON
  body. Implemented in `guidance_prefix_enabled()`
  (`src/mcp/handlers/utils.rs`); env-parser semantics unchanged.

## v0.2.3 (2026-05-04)

- **Feat: `xray_git_history` gains `firstCommit: true` for "who created this
  file?".** Previously the only way to find a file's creation commit was
  `xray_git_history maxResults: 0` (pull entire history) and grab the last
  entry — wasteful on long-lived files, and incorrect for renamed files
  because cache-derived ordering doesn't reconstruct the rename graph.
  The new flag short-circuits to
  `git log --follow --diff-filter=A --max-count=1 -- <file>` (with a
  no-follow fallback for files deleted from HEAD), returning a single
  envelope `{firstCommit: {hash,date,author,email,message} | null,
  summary: {...}}`. Correct across renames, works on deleted files,
  bypasses cache and other filters (date/author/message/maxResults are
  ignored in firstCommit mode). `xray_git_diff` rejects the flag (no
  patch is returned). Side fix: `parse_commit_record` no longer leaks
  the trailing `␞` FIELD_SEP into commit messages — pre-existing
  artifact exposed by exact-match assertions in the new tests. Five
  unit tests in `git_tests.rs` (creation / rename traversal /
  deleted-file fallback / nonexistent-file None / renamed-then-deleted
  composes correctly) plus three handler tests in
  `handlers_tests_git.rs` (envelope shape / cache bypass /
  `xray_git_diff` rejection).

- **Fix MCP dispatcher 5-minute stall on `xray_definitions` (lock re-entry).**
  `inject_index_degraded` in `src/mcp/handlers/utils.rs` previously took the
  `HandlerContext` and re-acquired `ctx.def_index.read()` to fetch
  `worker_panics`, while every caller already held an outer
  `def_arc.read()` guard. On Windows, `std::sync::RwLock` wraps SRWLOCK,
  where recursive read acquisition is undefined — when the file watcher
  acquired the writer between the two read attempts, the second `read()`
  blocked for multiple minutes (observed `searchTimeMs: 68 ms` but
  `totalTimeMs: 321 650 ms` on a Shared workspace dispatch). Helper
  signature changed to `(summary, worker_panics: usize)`; the seven
  call sites in `definitions.rs` and `callers.rs` now pass the value
  read from the guard they already hold. Doc comment cites the
  2026-05-03 incident as a guardrail for future refactors.

- **Perf: `xray_definitions file=[…]` 1.5–2.3 s → ~70–130 ms on large
  workspaces (file-only fast path).** When `file=` was the sole filter
  (no `kind`/`name`/`parent`/`attribute`/`baseType`), `collect_candidates`
  in `src/mcp/handlers/definitions.rs` fell through to the "no filter"
  branch and collected all active definitions (~846 k on the Shared
  workspace) before `apply_entry_filters` linearly scanned them with
  per-iteration path normalization. Added a prefilter that walks
  `index.files.iter().enumerate()`, normalizes each path once
  (`replace('\\', "/").to_lowercase()`, matching `apply_entry_filters`
  exactly), and gathers matching files' definitions via
  `index.file_index.get(file_id)`. Three new tests in
  `definitions_tests.rs` (`test_file_only_filter_*`) lock in single-file,
  multi-file union, and no-match semantics for the new branch.
  Measured on Shared (4 file probes): IB2BStoredProcedures.cs 1913 → 130 ms
  (~15×), B2BConfiguration.cs 1491 → 71 ms (~21×), IB2BWorkflowsManager.cs
  2103 → 74 ms (~28×), B2BUtils.cs 2290 → 74 ms (~31×).

- **Bug-report 2026-04-28: stale `xray_reindex` cache + stale `branchWarning`
  (`docs/bug-reports/bug-report_xray-index-freshness-reindex-cache-and-stale-branch-warning_2026-04-28.md`).**
  Two correctness fixes plus one collateral safety improvement, all behind
  feature flag `live_branch_probe_enabled` so tests stay deterministic.
  - **`branch_warning` now reflects the live branch.** A new
    `current_branch_resolved` helper in `src/mcp/handlers/utils.rs` runs
    `git rev-parse --abbrev-ref HEAD` against the current workspace dir,
    cached per-dir for 5 s in `HandlerContext.current_branch_cache`. Falls
    back to `ctx.current_branch` (startup snapshot) on probe failure.
    Detached `HEAD` no longer triggers a warning. Production `cmd_serve`
    sets `live_branch_probe_enabled = true`; `HandlerContext::default()`
    keeps it `false` so unit tests are not coupled to the host repo's git
    state.
  - **`xray_reindex` for the current workspace force-rebuilds from disk
    by default.** `build_or_load_content_index` gained a `force_rebuild:
    bool` parameter; `handle_xray_reindex_inner` derives it as
    `!workspace_changed && !user_wants_cache`, where `useCache: bool`
    (new optional MCP arg, default `false`) is the legacy opt-in that
    preserves the cache fast-path for callers who prefer cold-rebuild
    latency over freshness. Workspace switches keep the cache fast-path
    unchanged. Response gains diagnostic fields `rebuiltFromDisk` and
    `forceRebuild`. The `xray_reindex` tool description and schema
    document the new behaviour.
  - **Workspace-switch invalidates the live-branch cache entry** for the
    outgoing workspace inside `handle_xray_reindex_inner`, so a switch +
    switch-back inside the 5 s TTL cannot serve a pre-switch value.
  - **Save-failure no longer publishes stale data.** `build_or_load_content_index`
    and `handle_xray_reindex_definitions_inner` previously dropped the
    freshly-built in-memory index after a failed `save_*_index`, then
    reloaded from disk — silently re-publishing whatever stale shard
    survived the failed atomic-rename. Both paths now keep the in-memory
    index when save fails, skipping the compact-memory drop+reload. New
    regression tests cover both content and definition handlers,
    including a Windows-only stale-shard test that proves the published
    index contains fresh symbols and not the stale-only marker on the
    read-only on-disk shard.
  - Follow-up flagged for a separate PR: the same drop+reload
    save-failure pattern still exists in `cross_load_definition_index`
    (workspace-switch path) and the startup `load_or_build_definition_index`
    in `src/cli/serve.rs`. Both have narrower exposure than the explicit
    user-triggered handlers fixed here.


- **Perf-regression test guards for the unbounded-work helpers fixed in
  v0.2.2.** Two new tests in `src/mcp/handlers/definitions_tests.rs` lock
  in wall-clock SLAs for `hint_file_fuzzy_match` (bug #4) and
  `hint_nearest_name` (bug #5 worst case) on synthetic large indexes
  (10 000 deeply-nested paths and 50 000 unique definition names
  respectively). Bugs #1–#3 were already covered by perf tests in
  `edit_tests.rs` from PR #257. Test-only change — no behavior change.
  Catches future regressions that re-introduce O(D³) windowed scans or
  per-name allocations inside the inner loops.


## v0.2.2 (2026-05-02)

- **Bounded 5 unbounded-work hot paths in `xray_edit` + `xray_definitions`
  (single-threaded MCP stdin loop).** Five paths could spend O(M·N) or
  unbounded time on adversarial input and block all unrelated MCP tool
  calls (the server processes stdin FIFO):
  1. `find_nearest_match` ran `similar::TextDiff::from_chars` (Myers DP) on
     every line of every scanned file when an `xray_edit` search string was
     not found. Fix: byte-histogram intersection prefilter (40% char-ratio
     gate, formal upper bound on char-LCS — see
     `NEAREST_MATCH_PREFILTER_RATIO` doc) + 10M work-cell hard budget.
     Multi-line branch reuses one preallocated window buffer instead of
     `lines.join("\n")` per iteration.
  2. `generate_unified_diff` rendered the full unified diff for files of
     any size (Vec<u8> + String alloc + JSON encoding + MCP roundtrip).
     Fix: 2 000-line + 256 KB caps. Truncation markers are now actionable
     for LLM consumers — they explicitly state it is a FILE-SIZE cap, not
     an edit-size cap, point at `linesAdded` / `linesRemoved` /
     `newLineCount` for authoritative counts, and recommend re-running
     with `dryRun:true` on a narrower `startLine`/`endLine` range.
  3. `hint_file_fuzzy_match` did a cubic windowed scan over path segments
     (O(D³)). Fix: linear single-segment scan (O(D)) — the windowed scan
     never produced different matches in practice.
  4. `try_name_correction` now runs the length-ratio guard *before*
     `name_similarity` (jaro_winkler) instead of after. Pure perf
     refactor, no behavior change. (`hint_nearest_name` reverted —
     observability path + Jaro-Winkler false-negative risk;
     `suggested_name_matches` deferred per bug report.)
  Tests: 2 557 passed, 0 failed (full `--bin xray --no-fail-fast`).
  Includes 8 new tests covering work-cell budget, prefilter math (ASCII
  length-skew + Unicode emoji counterexamples for char-vs-byte soundness),
  and unified-diff caps. See
  `docs/bug-reports/bug-report_xray-unbounded-work-hot-paths_2026-05-03.md`.
- **Periodic-autosave RAM peak fix.** `periodic_autosave` no longer
  `idx.clone()`s the content/definition indexes before serialization.
  Serialization now runs under the existing read lock (concurrent
  readers unaffected; watcher writers wait ~4 s every 5 min instead).
  Measured on a 76K-file workspace: peak `workingSet` during autosave
  ~6164 MB → ~2520 MB (−2 GB peak, eliminates OOM risk on 16 GB dev
  machines). Telemetry: `cloneMs=` field removed from
  `Periodic autosave complete` log line; `serializeMs=` retained.
  See `user-stories/user-story_xray-autosave-clone-peak_2026-05-02.md`.
- **`xray_info` posting-length histogram.** `memoryEstimate.contentIndex`
  now includes `postingLengthHistogram = {len1, len2, len3to4, len5to8,
  len9plus}` to drive future `SmallVec` inline-capacity sizing for
  `Posting.lines`. Single full pass replaces the previous separate
  posting-count loop — no extra cost. See
  `user-stories/user-story_xray-content-index-ram-investigation_2026-05-02.md`.

- **First-edit pause fix for watch mode.** MCP `serve --watch` now schedules
  `ContentIndex.file_tokens` reverse-map rebuild in a background thread as
  soon as a content index enters watch mode. This moves the unavoidable
  one-time O(total_postings) rebuild out of the first user edit's exclusive
  watcher write-lock window. On the 76K-file Shared workspace, the observed
  first-edit `update_content_index` pause was ~2656 ms; expected post-fix
  first-edit `update_ms` is ≤200 ms when the background warmer finishes first.
  The existing lazy guard remains as a safety net. See
  `user-stories/user-story_xray-first-edit-pause_2026-05-02.md`.

- **First-grep pause fix on cold start (dirty-aware trigram warm-up).** The
  background trigram warm-up scheduled by `cmd_serve` after a cache load now
  rebuilds the trigram structure when the persisted `trigram_dirty` flag is
  set, instead of only paging cold pages in. Previously the cached `dirty=true`
  bit was carried into the running server unchanged, so the first wide
  `xray_grep` paid the full O(token_count) rebuild plus a transient peak-RSS
  spike. Observed on the 76K-file Shared workspace cold-start log
  (2026-05-02): first wide grep latency ~3.3 s, working-set peaked at
  3987 MB vs ~3194 MB pre-grep (≈+800 MB transient). With the fix the
  rebuild runs during warm-up under single-flight semantics shared with the
  `xray_edit` path, so the first user grep is cheap and the peak-RSS spike
  no longer crosses the warm-up baseline. The cache-miss / background-build
  warm-up path was also moved to the same helper to keep ordering safe
  against an `xray_edit` racing the build's tail.

- **Trigram warm-up / file_tokens spawn order swapped.** On the cache-load
  path of `cmd_serve`, the trigram warm-up thread is now spawned **before**
  `schedule_rebuild_file_tokens`. Both run in parallel, but `file_tokens`
  rebuild holds the `ContentIndex` write lock for ~2.7 s on a 76K-file
  workspace, while trigram warm-up only needs two brief write-lock grabs
  (read tokens → build offline → swap). With the previous order, the brief
  trigram grabs queued behind the long file_tokens hold, serializing what
  should have been parallel work. Measured 2026-05-02 (Shared, 76K files,
  cache-load): `trigramWarmupReady` at startup+8.8 s pre-swap; expected
  post-swap drop is ~2.7 s, which in turn unblocks the first wide
  `xray_grep` (was blocking on `waiting for in-flight trigram rebuild`).

- **Trigram warm-up phase-1 made synchronous on caller thread.** Even after
  swapping spawn order, `trigramWarmupReady` stayed at startup+7.0 s on
  the 76K-file Shared workspace, because the warm-up bg thread had to do
  a `log_phase` write-to-disk before its first `index.write()`, leaving a
  ~5–10 ms window for `schedule_rebuild_file_tokens` to latch the long
  write hold first; warm-up then serialized behind it as before.
  `cmd_serve` cache-load path now calls a new `start_warm_trigram_index`
  helper that performs phase-1 (snapshot tokens + clear `trigram_dirty`)
  under a brief write-lock grab **on the caller thread, before spawning
  the bg thread**. This guarantees trigram phase-1 wins the race; the
  offline trigram build then runs in parallel with the file_tokens
  rebuild, and the swap waits at most one write-lock queue position
  behind it. Measured 2026-05-03 (Shared, cache-load): `trigramWarmupMs`
  7053 → 3663 (−48%); first directory-scoped `xray_grep` after
  `trigramWarmupReady` 1812 ms → 44 ms (−98%).

Performance and correctness improvements for hot-start and cold-start of the
MCP server. Highlights since v0.2.1:

- **Sharded LZ4 layout for content / definition indexes (PR #255).** The heavy
  `ContentIndex.index` HashMap and `DefinitionIndex.definitions` Vec are now
  persisted as N independent LZ4 frames decoded in parallel during hot-start.
  Measured on a 76K-file workspace: content `indexDecodeMs` 4468 ms → 504 ms,
  definitions `indexDecodeMs` 1366 ms → 178 ms, `primaryTerminalAtMs` 4510 ms
  → 1830 ms (−60% hot-start). New telemetry fields on `indexLoad`:
  `indexShardCount`, `indexShardDecodeMaxMs`, `indexMergeMs`, `indexHeaderMs`,
  `indexHeadReadMs`, `indexHeadDecodeMs`, `indexHeadBytes`, `indexEntries`.
- **Cold-start double-build fix.** A too-tight `head_size` sanity check (100
  MB) in `load_sharded` was rejecting valid sharded indexes with large heads,
  causing the server to fall back to a full second build. Bound raised to 2 GB
  (matches the bincode `with_limit`); cold `primaryTerminalAtMs` 246 s → 99 s
  in the same 76K-file workspace.
- **Format version bumps:** `CONTENT_INDEX_VERSION 3 → 4`,
  `DEFINITION_INDEX_VERSION 3 → 4`. First launch after upgrade rebuilds caches
  once because the on-disk magic and field layout changed; subsequent
  hot-starts use the new sharded format.
- **Hot-start load parallelization (PR #254).** Watcher reverse-token map
  rebuild deferred to first mutation; content and definition cache hot-loads
  now run in parallel; background cross-loads guarded by workspace identity.
- **Watcher reconcile extension filter fix.** Definition reconcile no longer
  receives content-only extensions (`json`, `md`, `xml`, ...) on cold start.
- **Pinned reindex workspace handling.** Windows path spelling differences no
  longer trigger a spurious workspace switch in `xray_reindex` /
  `xray_reindex_definitions`.
- **Sync reindex watch-mode preservation.** Sync reindex paths can mutate a
  plain content index without flipping it into watch reverse-map mode.
- **MCP result completeness contract.** `xray_grep`, `xray_definitions`, and
  `xray_callers` now return top-level `resultStatus` metadata describing
  completeness, exactness safety, evidence level, and reasons; `xray_grep`
  also exposes execution metadata.
- **Grep phrase missing-token diagnostics.** `xray_grep phrase=true`
  short-circuits with a `phraseDetail.missingTokens` entry and a
  `searchModeNote` instead of an ambiguous zero-result response.

See the unreleased section history below for the full per-change record.



## Hot-start parallel index decode

- **Decode large content/definition indexes in parallel.** Hot-start now
  loads the heavy entries payload of `ContentIndex` and `DefinitionIndex`
  as N independent LZ4 frames decoded on per-shard OS threads, with shard
  byte offsets recorded up front so each thread can `seek` directly to
  its slice. Measured on the Shared workspace: content `indexDecodeMs`
  4468 ms → 504 ms (4 shards), definitions `indexDecodeMs` 1366 ms → 178
  ms, `primaryTerminalAtMs` 4510 ms → 1830 ms.
- **Bump `CONTENT_INDEX_VERSION 3 → 4` and `DEFINITION_INDEX_VERSION 3
  → 4`.** First launch after upgrade rebuilds caches once because the
  on-disk magic and field layout changed; subsequent hot-starts use the
  new sharded format.
- **Add per-shard telemetry.** New debug-log fields on `indexLoad`:
  `indexShardCount`, `indexShardDecodeMaxMs`, `indexMergeMs`,
  `indexHeaderMs`, `indexHeadReadMs`, `indexHeadDecodeMs`,
  `indexHeadBytes`, `indexEntries`. Lets the next perf iteration
  attribute remaining wall time between shard decode and header decode
  (the latter still single-threaded because it carries the
  `TrigramIndex`).
- **Preserve definition order across shards.** `DefinitionIndex.definitions`
  is split into sequential chunks and merged in shard order so `def_idx`
  values stored in the secondary `*_index` HashMaps still point at the
  right entries after a save→load round-trip.


## Hot-start index load performance

- **Defer watch reverse-token map rebuild during warm serve startup.** Watch-enabled content indexes now keep the path lookup ready but rebuild the expensive token-to-file reverse map lazily on the first mutable content update, removing the large `contentWatchIndexMs` startup tax while preserving incremental update behavior.
- **Overlap content and definition cache hot-load.** `xray serve --definitions` now starts definition index loading in parallel with content index loading and reports debug-log startup timing for post-load, shrink, publish, and readiness phases.
- **Guard background content cross-loads by workspace identity.** Workspace-switch content builds now verify generation and path identity before publishing, so stale in-flight builds cannot mark a newer workspace ready or install the wrong index.

## Fix watcher reconcile extension filters

- **Separate content and definition extension sets during watcher reconciliation.** The startup reconcile, periodic rescan, and workspace restart paths now carry two distinct extension vectors — one for content indexing (the full `--ext` list) and one for definition indexing (the intersection of `--ext` with supported parsers). Previously, definition reconcile received the full content extension list and incorrectly added content-only files (`.json`, `.md`, `.xml`, etc.) into the definition index; on a large repo this produced thousands of false additions on every cold start.
- **Align `scan_dir_state` with content-build discovery semantics.** The watcher's directory scanner now skips hidden files and respects global gitignore, matching the behavior of the content-build walker and eliminating a secondary class of false-positive reconcile events.


## Pinned reindex workspace handling

- **Treat Windows path spellings as the same pinned workspace.** Pinned `xray_reindex` and `xray_reindex_definitions` requests no longer report a workspace switch when the same Windows path is passed with different separators or an extended-path prefix.
- **Guide pinned reindex callers to omit `dir`.** Reindex tool descriptions, schemas, and pinned-workspace errors now tell MCP callers to omit `dir` when rebuilding the current pinned `--dir` workspace and to use another server or CLI for a different workspace.

## Sync reindex watch-mode preservation

- **Keep sync mutations live on plain content indexes.** Sync reindex/edit paths can now initialize a path lookup for targeted file updates without turning the index into watch reverse-map mode.
- **Preserve watch reverse maps across handler reindex paths.** `xray_reindex` and content-index cache cross-load now preserve watcher-authoritative indexes when replacing the in-memory content index.
- **Avoid accidental watch-mode memory growth.** A runtime-only `file_tokens_authoritative` flag distinguishes real watcher indexes from plain indexes that only need `path_to_id` for sync mutation.
- **Keep MCP serve logs readable in VS Code.** Stderr tracing disables ANSI escape sequences so Output panel logs remain plain text.

## MCP result completeness contract

- **Expose machine-readable result status.** `xray_grep`, `xray_definitions`, and `xray_callers` now return top-level `resultStatus` metadata describing completeness, exactness safety, evidence level, reasons, and collection accounting.
- **Report execution and scope decisions.** `xray_grep` includes top-level execution metadata, `xray_definitions` supports explicit exact-name and auto-correction controls, and `xray_callers` can mark production-only scope with node kinds.
- **Preserve result metadata during truncation.** Oversized responses now keep handler-specific `resultStatus` details such as definition requests, auto-correction data, and caller scope while marking the response as partial.

## Grep phrase missing-token diagnostics

- **Explain phrase short-circuits on missing index tokens.** `xray_grep phrase=true` now records missing phrase tokens in `summary.phraseDetail.missingTokens`, keeps a `perToken` entry with zero postings, and adds a `searchModeNote` that suggests `substring=true` or `lineRegex=true` instead of returning an ambiguous zero-result response.
- **Preserve multi-phrase missing-token context.** Multi-phrase searches now keep compact `summary.phraseWarnings` for phrases that stopped before file reads, so diagnostics from an earlier phrase are not hidden by the last phrase's `phraseDetail`.
- **Bound diagnostic payload growth.** Multi-phrase warnings are capped and report `summary.phraseWarningsOmitted` when more warnings were suppressed, preserving the fast token-index short-circuit path without adding fallback scans or unbounded summary JSON.

## MCP startup protocol observability

- **Trace MCP startup and tool discovery.** When `--debug-log` is enabled, the MCP stdio loop now records `PROTO` lifecycle events for `initialize`, `notifications/initialized`, `tools/list`, `tools/call`, and `ping` before handler dispatch, including roots capabilities and requested tool names.
- **Capture invalid protocol paths.** Malformed JSON, invalid request shapes, unsupported JSON-RPC versions, unknown message shapes, EOF, and shutdown reasons now appear in the protocol trace to distinguish host-side startup races from requests that reached xray.
- **Preserve stdout purity.** Protocol diagnostics are emitted only to stderr/debug logs, keeping stdout reserved for JSON-RPC responses.

## Language-aware xray guidance

- **Render guidance from active language capabilities.** MCP initialize instructions now distinguish content-indexed extensions from definition-parser extensions, so SQL, TypeScript/Angular, C#, Rust, and XML-on-demand guidance only appears when the corresponding runtime capability is available.
- **Guide known-symbol reads toward `xray_definitions`.** `xray_help` and initialize instructions now include an investigation decision tree and known-symbol shortcuts that prefer `xray_definitions includeBody=true` over raw file reads once a class, method, function, or stored procedure is known.
- **Make follow-up hints contextual.** Shared MCP response guidance now uses result paths, parser-active extensions, and invocation args to suggest scoped `xray_definitions` reads, SQL stored-procedure validation, and Angular selector parent lookups without overwriting handler-specific `nextStepHint` values.
- **Expose per-file readability metadata in `xray_info`.** File metadata now reports `definitionParserActive`, `xmlOnDemandActive`, and `symbolReadableViaDefinitions`, with hints for parser-backed source files and XML-on-demand files.
- **Clarify `xray_edit` tool choice.** `xray_help tool="xray_edit"` now includes a decision card for when to use `xray_edit` versus built-in whole-file writes.

## Debug-log startup diagnostics

- **Report debug-log initialization failures explicitly.** `xray serve --debug-log` now creates the `.debug.log` file before index build/load, reports filesystem failures to stderr with the target path and source error, and leaves debug logging disabled instead of claiming success when the file was not created.
- **Keep MCP startup best-effort for debug logging.** If the debug-log file cannot be created, the server continues normal MCP startup without polluting JSON-RPC stdout.

## SQL procedure/function signature parameters

- **Scope SQL signature params to declarations.** `xray_definitions` now builds stored procedure and function signatures from declaration headers only, preserving comma-leading and multiline params while excluding body locals and `EXEC` arguments.
- **Ignore comments and string defaults while detecting SQL headers.** Commented-out DDL no longer wins `CREATE` dispatch or signature starts, header comments do not add fake params, and defaults containing `--` or `/*` remain intact.
- **Harden inline and multiline signature formatting.** Inline typed params, CRLF headers, open-paren multiline functions, and partial first-line params no longer emit duplicate or malformed parameter lists.

## Guidance prefix for MCP responses

- **Add opt-in agent guidance prefix.** When `XRAY_GUIDANCE_PREFIX` is truthy, MCP tool responses move `summary.nextStepHint` and `summary.policyReminder` into a compact text prefix before the JSON payload, while default output remains JSON-only.
- **Apply prefix uniformly across all JSON-producing tools.** Prefix rendering covers every tool that injects guidance fields, including `xray_info`, `xray_help`, `xray_reindex`, and `xray_reindex_definitions`. Automation that consumes responses with `XRAY_GUIDANCE_PREFIX=1` must split the prefix from the JSON suffix before parsing.
- **Preserve response post-processing contracts.** Prefix rendering runs after guidance injection, unknown-argument warnings, metrics, and truncation, and recomputes final `responseBytes` and `estimatedTokens` for the actual response text.

## Angular context hints

- **Surface Angular navigation guidance in existing `summary.nextStepHint`.** `xray_definitions` now suggests selector-based parent lookups and class-based child lookups when component selector/template metadata is present, while `xray_callers` template-navigation responses clarify that nodes are component parents/children rather than method callers.
- **Preserve handler-specific MCP guidance.** Shared response guidance now keeps a handler-provided `nextStepHint` instead of replacing it with generic tool text.
- **Harden template-navigation follow-ups.** `xray_callers direction="up"` accepts known Angular selectors even when they do not contain `-`, and source hints resolve to repo-relative paths to avoid ambiguous basename-only `file=[...]` suggestions.

## Serve background build failure handling

- **Unblock startup waiters after detached index build failure or panic.**
  Background content/definition builds now mark a terminal build state when
  they fail or unwind, so the primary build lock and deferred git-cache rebuild
  do not wait forever on `*_building=true` with `*_ready=false`.
- **Keep `ready` reserved for usable indexes.** Failure and panic paths clear
  the building flag and mark terminal completion without setting
  `content_ready`/`def_ready`, preventing empty placeholder indexes from being
  served or persisted.

## Parallel trigram index build

- **Parallelize trigram index construction during cold build.** The trigram
  index (used for substring search) is now built using multiple threads via
  `std::thread::scope`. Tokens are split into chunks, each thread builds a
  local trigram map, and the results are merged. On large repos (3.8M tokens)
  this reduces trigram build time from ~8s to ~2-3s.
- Small indexes (<2000 tokens) use the serial path to avoid thread overhead.
- The same parallel path benefits `rebuild_trigram_index_singleflight` (lazy
  rebuild after watcher mutations).
- Deterministic output: tokens are sorted before chunking, and chunk indices
  are monotonically increasing, so merged posting lists remain sorted without
  an extra sort pass.

## Thread budget for serve cold start

- **Prevent oversubscription during cold start.** When `xray serve` needs to
  cold-build both content and definition indexes simultaneously, the combined
  worker thread count is now capped at `available_parallelism()` instead of
  each build independently taking the full core count (previously 2×N threads
  on an N-core machine).
- Default split: content build gets N/2 threads, definition build gets the
  remainder. Content walk is I/O-bound and benefits less from extra CPU;
  definition parsing is CPU-bound.
- Standalone CLI commands (`xray content-index --threads`, `xray def-index
  --threads`) are not affected — only the `serve` cold-start path.
- New env overrides for diagnostics: `XRAY_CONTENT_THREADS` and
  `XRAY_DEFINITION_THREADS` set explicit thread counts (≥1), bypassing the
  automatic split.
- New `threadBudget` phase in debug telemetry shows chosen thread counts,
  available parallelism, and env override status.
- 12 new unit tests for budget computation.


## 2026-04-28

### Diagnostics
- **lineRegex phase telemetry** — `xray_grep` now reports phase-level
  `summary.lineRegexScan` timings for candidate filtering, scope filtering,
  match bookkeeping, merge, sort/dedup, rank/truncate, response build,
  response finalization, and residual scan work. `perfHint` now names the
  measured bottleneck phase when phase telemetry is available.

### Performance
- **Autosave interval raised to 5 minutes** — prevents continuous autosave
  serialization on large repositories (>500 MB index) where a single
  autosave cycle exceeds the 30-second quiet interval. Reduces RwLock
  contention from ~70-80% to ~30-40% of active time. Trade-off: up to
  5 minutes of incremental index state may be lost on force-kill
  (recovered via 10-30s reconciliation on next startup).
- **Lock-free autosave serialization** — `periodic_autosave` now clones
  the index snapshot under a brief read lock (~1-2s) and serializes
  without any lock held. Previously, serialization of a 593 MB
  content-index held the read lock for 79-102 seconds, blocking all
  writers (edit sync-reindex, watcher batch, reconciliation) for the
  entire duration. Combined with the 30-second autosave interval, this
  caused near-continuous lock contention (~70-80% of active time) on
  large repositories. After this fix, read lock is held for ~1-2s
  regardless of index size. Peak memory increases by ~600 MB during
  autosave (snapshot lifetime).
- **Cross-thread autosave dirty flag** — `xray_edit` now signals the
  watcher thread when indexes are mutated via `reindex_paths_sync`.
  Prevents the watcher from clearing its `have_unsaved` flag when the
  just-saved snapshot is already stale from a concurrent edit.
- **Targeted content-index purge in watcher updates** — mutable watcher paths now
  maintain a derived per-file token reverse index (`file_id -> tokens`) so
  single-file edit/reindex purge touches only that file's token posting lists
  instead of scanning the entire inverted index. The reverse map is skipped on
  disk and rebuilt only for watch-mode mutation paths, while autosave snapshots
  deliberately omit it to avoid cloning hundreds of MB of derived state. Dirty
  files that fail retokenization now keep their old postings/counts until a later
  successful update, preserving index consistency.

### Performance
- **Skip trigram rebuild for narrow-scope grep** — after `xray_edit` sets
  `trigram_dirty=true`, scoped grep (`file=` or auto-phrase) no longer
  triggers a full trigram rebuild (~40-70s on large repos). Substring and
  lineRegex fall back to direct token/file scan when trigram is stale.
  Phrase: 43s→0.6s, lineRegex with `file=`: 68s→0.4s, memory stable.
- **Async trigram rebuild after `xray_edit`** — content-index updates now
  schedule trigram rebuild on a single-flight background thread. Wide
  trigram-dependent grep waits for an in-flight rebuild, while narrow grep
  keeps immediate correctness through the stale-safe direct scan path.

### Diagnostics
- **Sub-timing breakdown in `reindexElapsedMs`** — `xray_edit` response
  now includes `reindexDetail` with `tokenizeMs`, `contentLockWaitMs`,
  `contentUpdateMs`, `defLockWaitMs`, `defUpdateMs` for instant diagnosis
  of lock contention vs. actual reindex work.
- **`searchTimeMs` for `xray_edit`** — now reflects edit operation time
  (read + apply + diff + write + verify) instead of total wall-time
  including reindex. `totalTimeMs` remains the full dispatch-to-response
  time.
- **`xray_grep lineRegex` scan telemetry** — successful `lineRegex=true` summaries
  now include `lineRegexScan` with compile, literal-prefilter, scope-count, read,
  whole-file precheck, per-line evaluation, and scan-loop counters/timings for
  diagnosing wide-scope latency without changing search semantics.

## 2026-04-27

### Dispatch-level error pipeline — Phase 2 (BREAKING: dispatch gate errors now JSON-wrapped)

- **Refactor**: `dispatch_tool` split into `dispatch_tool` (3-line public wrapper) + `dispatch_inner` (all gate checks + handler dispatch) + `finalize_response` (guidance → unknown-args warning → metrics/truncation). `dispatch_inner` may `return` early from any gate — `finalize_response` always runs.
- **Fix**: 6 dispatch-level early-return sites (workspace unresolved/reindexing, content/def index not ready, `XRAY_STRICT_ARGS=1`, unknown tool) previously bypassed `inject_response_guidance` and `inject_metrics`. Now all gate errors carry `policyReminder`, `serverDir`, `workspaceStatus` (unconditional) and `totalTimeMs` (with `--metrics`). Plain-text gate errors are wrapped into `{"error": "...", "summary": {}}` by `inject_response_guidance`.
- **Bonus fix**: `truncate_response_if_needed` (utils.rs) now preserves `is_error` flag. Previously, truncation of oversized error responses silently flipped them to success (pre-existing bug, increased exposure from Phase 2 gate routing).
- **Tests**: 6 new tests in `handlers_tests_misc.rs` (4 gate-type coverage + metrics-off guidance + truncation `is_error` regression). Full suite: 2382 passed / 0 failed.


### MCP error responses — now JSON-wrapped + carry timing/policy metadata (BREAKING for raw text parsers)

Every **handler-level** error response from any xray MCP tool (`xray_grep`, `xray_edit`, `xray_definitions`, `xray_fast`, `xray_callers`, `xray_git_*`, ...) now flows through the same response pipeline as success responses: `inject_response_guidance` (wrap plain-text into JSON envelope + add `policyReminder` + workspace metadata) → `inject_metrics` (add `totalTimeMs` / `responseBytes` / `estimatedTokens` / `indexFiles` / `indexTokens`, **when `--metrics` is enabled**). The `policyReminder` and workspace metadata (`serverDir`, `workspaceStatus`) are injected unconditionally; `totalTimeMs` and other numeric counters require `--metrics` (the same flag that controls them on success responses).

- **Motivation**: a real-world 5–10 minute hang in `xray_edit` on a 140KB file was indistinguishable from "transport hang / dead pipe" because no timing reached the caller — the per-handler `ToolCallResult::error(plain_text)` skipped `inject_response_guidance` (not JSON), and `dispatch_tool` short-circuited on `is_error` before `inject_metrics`. Net effect: no `totalTimeMs`, no `policyReminder`, no `serverDir` on errors. Callers had no signal whether the server spent N ms on CPU or never received the request.
- **Fix — 3 small changes**:
  - [`inject_response_guidance`](src/mcp/handlers/utils.rs ): if the input text is not JSON AND `is_error == true`, wrap into `{"error": "<original-text>", "summary": {}}` so the rest of the pipeline can inject diagnostics. Plain-text **success** responses still pass through unchanged (no current tool emits them).
  - [`inject_metrics`](src/mcp/handlers/utils.rs ): preserve the `is_error` flag through JSON re-serialization (was always producing `ToolCallResult::success`).
  - [`dispatch_tool`](src/mcp/handlers/mod.rs ): removed the `if result.is_error { return result; }` short-circuit so metrics + response-size truncation run on errors too.
- **Caller-visible shape change** (BREAKING for one narrow class of clients):
  - Before: `result.content[0].text == "File 'X': Text not found: ..."` (plain string).
  - After: `result.content[0].text == r#"{"error":"File 'X': Text not found: ...","summary":{"totalTimeMs":591.4,"policyReminder":"...","serverDir":"...",...}}"#` (JSON envelope).
  - `is_error: true` at the MCP `ToolCallResult` layer is **preserved** — standard MCP clients (Claude Desktop, Claude Code, anything that checks `isError` first) are unaffected.
  - **At-risk**: custom tooling that does `text.contains(...)` / regex on the raw error string. Those need to either (a) check `isError` first then JSON-parse `text` and read `.error`, or (b) keep `text.contains(...)` style — the original error string is preserved verbatim under `.error`, so `text.contains("Text not found")` still works.
- **Out of scope** — none remaining for this PR. The original entry listed 6 dispatch-level early returns (`Unknown tool: X`, `WORKSPACE_UNRESOLVED`, `WORKSPACE_REINDEXING`, `INDEX_BUILDING_MSG`, `DEF_INDEX_BUILDING_MSG`, `XRAY_STRICT_ARGS=1` violation) as still bypassing the pipeline; that statement was already partially stale when written — per-handler error returns had been wrapped into a JSON envelope by `inject_response_guidance` in this same Phase 1 work — and is now fully stale: `dispatch_tool` always feeds every result returned by `dispatch_inner` through `finalize_response`, so each of those gates carries `policyReminder` + `totalTimeMs` in its summary (regression-tested in `handlers_tests_misc.rs`). The follow-up note in [`docs/user-stories/todo_2026-04-27_dispatch-error-pipeline-bypass.md`](docs/user-stories/todo_2026-04-27_dispatch-error-pipeline-bypass.md) is historical for this concrete bypass scope; any broader architectural cleanup (typed errors / preventing future direct-constructor misuse / JSON-RPC layer errors outside `dispatch_tool`) is tracked there independently.
- **Tests**: `test_metrics_not_injected_on_error` → `test_metrics_injected_on_error` (inverted contract). New per-tool error-path coverage: `test_metrics_injected_on_xray_edit_error`, `test_metrics_injected_on_xray_definitions_error`. All three assert `is_error` preserved + envelope parses + carries `totalTimeMs` + `policyReminder` + `serverDir`.

### `xray_edit` Phase 1 — error-feedback ergonomics & alias normalization

Implements items 1, 2, 5 (partial) and 6 of [`docs/user-stories/todo_2026-04-26_xray-edit-error-feedback-and-swap-detection.md`](docs/user-stories/todo_2026-04-26_xray-edit-error-feedback-and-swap-detection.md). Each change is purely additive on the response shape and behaviour; no schema break.

- **Silent alias normalization (AC-1b)**: `oldText` / `newText` / `oldString` / `newString` / `old_str` / `new_str` / `find` / `with` / `pattern` / `replacement` / `after` / `before` / `text` / etc. — every entry in `EDIT_FIELD_SYNONYMS` is now silently rewritten to its canonical name (`search`, `replace`, `insertAfter`, `insertBefore`, `content`, …) inside each `edits[]` item before validation runs. The previous "reject with hint" contract cost a round-trip on every cross-tool muscle-memory misfire (most common with agents trained on built-in `replace_string_in_file` style tools); silent acceptance turns those into successful edits while a real conflict (alias AND canonical present in the same item, e.g. `{ "search": "x", "oldText": "y", "replace": "z" }`) is still rejected with a precise diagnostic so user data is never silently dropped. Six previously-passing rejection tests in `edit_tests.rs` were flipped to assert silent acceptance.
- **Swap-or-already-applied hint (AC-1a)**: `Text not found` and `Pattern not found` errors now include a hint when the text the caller put in `replace` already appears verbatim in the file (length ≥ 8 chars to suppress noise on trivial substrings) — the textbook signal that either (a) `search` and `replace` are inverted, or (b) the edit was already applied in a previous batch. The hint also points the caller at `skipIfNotFound: true` for the idempotent-retry case. **Note**: the initial implementation used a fuzzy `find_nearest_match` scan (≥ 0.97 similarity) which added ~7s per failed edit on 100KB+ files; switched to O(N+L) `str::contains` after a real-world 15s stall on a 140KB edit. Near-miss cases (1–2 char drift) are still surfaced by the broader `nearest_match_hint` diagnostic on the same path, so no diagnostic surface is lost — only the targeted swap phrasing is suppressed in those edge cases.
- **Unified diff for structural mismatches (AC-2)**: when the nearest-match candidate has ≥ 3 lines, search text exceeds 80 bytes, and similarity is in `[0.80, 1.0)`, the hint now emits a 1-context-radius unified diff (capped at 20 lines) instead of the single-byte `First difference at byte N` marker. Backed by `similar::TextDiff::from_lines(...).unified_diff()` (`similar = "2"` already in `Cargo.toml`). Single-line, tiny, and exact-match cases keep the existing terser format — no regression on the 261-test pre-existing edit suite.
- **`editResults[]` always present (AC-5, partial)**: every successful edit response now carries `editResults: [{ "idx": <0-based>, "matchCount": <usize> }]` — one entry per input edit, in input order. Lets callers detect a single edit that hit more sites than intended (`occurrence: 0` over-match) without re-running the batch. Mode A line operations report `1` per successful op and `0` per skipped op; Mode B literal/regex/insert reports the actual replacement count (skipped via `skipIfNotFound` reports `0`). The `expectedMatches` enforcement half of AC-5 is deferred to a future Phase to keep this PR small.
- **Mixed-mode rejection (AC-6)**: was already implemented under [`check_unknown_edit_object_fields`](src/mcp/handlers/edit.rs ) — confirmed by the existing `test_edits_item_after_alias_*` family. Phase 1 documents the AC as already met.
- **Refactor**: extracted [`find_nearest_match`](src/mcp/handlers/edit.rs ) as a pure scan returning `Option<NearestMatch>`. After the substring-only swap detection switch, [`swap_or_already_applied_hint`](src/mcp/handlers/edit.rs ) no longer uses it; [`nearest_match_hint`](src/mcp/handlers/edit.rs ) and [`format_nearest_match_hint`](src/mcp/handlers/edit.rs ) remain as pure scan + pure formatter respectively. The dead alias → hint branch in [`check_unknown_edit_object_fields`](src/mcp/handlers/edit.rs ) was removed (aliases are now normalized BEFORE this validator runs). The `xray_edit` schema description in [`mod.rs`](src/mcp/handlers/mod.rs ) gained a `FIELD-NAME ALIASES` and `EDIT RESULTS` section.
- **Tests**: 13 new tests in `edit_tests.rs` (3 alias acceptance, 1 alias collision, 2 swap detection ± negative, 1 swap perf-regression guard on 70KB file, 1 swap min-length guard, 3 unified diff trigger ± boundary, 2 `editResults[]` shape & semantics). Full suite: 2373 passed / 0 failed (was 2363 / 0 — +10 net new + 6 rejection tests flipped in place to assert silent acceptance).
- **Out of scope for this PR** (Phase 2+): whitespace-tolerant auto-apply (story #4), batch `validateAll` mode (#3), `expectedMatches` enforcement (#5 second half), unified diff on the `Anchor text not found` path. Tracked in the same user-story.

## 2026-04-27

### Observability — `xray_grep` `lineRegex` `summary.literalPrefilter` scope-aware counters

- **New optional fields `totalFilesAfterScope` and `candidateFilesAfterScope`** in `summary.literalPrefilter`. Emitted only when the request carries any scope filter (`dir` / `file` / `ext` / `excludeDir` / `exclude`). Address the cognitive trap exposed during PR #222 cross-validation: a `dir`-scoped query and its unscoped sibling reported the **same** `candidateFiles` / `totalFiles` (because the trigram prefilter operates on the indexed corpus pre-scope, then `passes_file_filters` is applied per file inside the scan loop), masking the fact that scope had already done the heavy lifting and the prefilter was no longer the bottleneck. Now callers can compare `candidateFilesAfterScope` / `totalFilesAfterScope` to judge per-query selectivity.
- **`candidateFilesAfterScope`** is omitted when the prefilter did not produce a candidate set (`used: false`, e.g. ratio-guard short-circuit) — there is nothing to intersect with the scope.
- **Backward compatible**: existing fields (`used`, `candidateFiles`, `totalFiles`, `extractedFragments`, `reason`, `shortCircuited`, `extractedFragmentsTruncated`) keep their semantics; the JSON shape for unscoped queries is unchanged. Cost: one extra O(N) pass over `index.files` per scoped `lineRegex` call (microseconds even on 60k-file indices), gated by a single `params_have_scope_filter` check.
- **Tests**: 3 new integration tests in `handlers_tests_grep.rs` cover (a) `dir`-scope path with explicit candidate-vs-scope arithmetic, (b) `ext`-only scope path (the most common real-world shape), and (c) negative case asserting the new fields are omitted when no scope filter is set.
- **Documentation**: new "`literalPrefilter` scope-aware vs. global counters" subsection in `docs/mcp-guide.md` explains the pre-scope vs. post-scope distinction.

## 2026-04-26

### Reverted — `xray_grep` `lineRegex` alternation-split advisory (PR #222)

- **Reverted the advisory hint and the `summary.literalPrefilter.hasTopLevelAlternation` field added in PR #222.** Live cross-validation on a 66 743-file C# repo (2026-04-26) followed by a synthetic distributivity proof (`test_xray_grep_prefilter_distributive_over_top_level_or_pure_literal`, `test_xray_grep_prefilter_distributive_over_top_level_or_dotstar_blocked` in `handlers_tests_grep.rs`) showed that **the recommended `terms[]` split does not change the prefilter candidate set in our pipeline**. The advisory's central claim — *"splitting lets each branch be analysed independently, often yielding a much more selective fragment set"* — is false by construction: `compute_literal_prefilter` is **distributive over top-level OR**. For one term `"A|B"` the per-pattern path computes `posting(a) ∪ posting(b)`; for split `terms=["A","B"]` in OR mode the cross-pattern composition computes the same `posting(a) ∪ posting(b)`. Both forms yield identical `candidateFiles` and identical `extractedFragments`. The headline ~45× speedup originally cited came from a non-semantics-preserving rewrite (dropping `.*` from one branch), and the modest ~2.9× speedup from the genuine split traces to simpler per-line regex compilation, not to prefilter selectivity.
- **Detector retained**: `regex_has_top_level_alternation` in `grep_literal_extract.rs` (and its 11 unit tests) is preserved unchanged. It is a correct, low-cost building block that is likely to be useful for a future, properly-scoped advisory (see follow-up stories).
- **Distributivity tests added**: two new integration tests in `handlers_tests_grep.rs` build a synthetic content index, dispatch `xray_grep` with both forms (`["A|B"]` and `["A","B"]`), and assert `candidateFiles` and `extractedFragments` are equal. Lock-in protection: if the prefilter composition is ever refactored such that split *does* unlock new selectivity, these tests will fail and prompt re-evaluation of the advisory.
- **Follow-ups tracked outside the repo** (working notes): a per-line regex complexity advisory (the actual ~2.9× win observed in cross-validation came from per-line regex simplification, not from prefilter narrowing — a properly-scoped advisory would target *that* axis), and a scope-aware `literalPrefilter` counters proposal (when `dir=` / `file=` scopes a query, `candidateFiles` / `totalFiles` still report the **global** indexed-corpus counts, which is cognitively misleading).
- **Original story is left as-is**: `user-story_xray-grep-alternation-split-hint_2026-04-26.md` remains in the tree as a historical record of the spec that turned out to rest on a false premise; this CHANGELOG entry is the authoritative correction.

### Performance — `xray_grep` `lineRegex` literal-trigram prefilter (AC-4)

- **`xray_grep` `lineRegex` mode now extracts fixed-substring literals from each regex pattern via `regex-syntax` HIR `Extractor` and uses them as a trigram-prefilter pre-pass against the content index.** Files that cannot possibly contain any required literal are dropped before the per-file content read + per-line scan that previously dominated cold-cache cost (the user-story-cited 76 362 ms / 60k-file Shared-repo call set). Pure-substring searches still run through the existing trigram path with no change; the prefilter only kicks in on the `lineRegex=true regex=true` path that previously did a full corpus scan.
- **Eligibility**: per-pattern, only patterns whose AST exposes at least one literal of `MIN_LITERAL_LEN = 3` UTF-8 chars (Unicode-safe count, NOT bytes — important for Cyrillic / CJK identifiers). For OR composition (`mode='or'`) the prefilter unions candidate sets across patterns; for AND (`mode='and'`) it intersects. If any single OR pattern is unprefilterable (`\d+`, `.*`, `\w+`, `[a-z]+` etc.), the whole call falls back to no-prefilter (cannot soundly drop files for an OR'd unprefilterable branch).
- **Short-circuit guard**: if the candidate set still covers `> LITERAL_PREFILTER_MAX_RATIO = 50%` of the indexed corpus, the prefilter is discarded — the fixed cost of the trigram lookup + set-arithmetic outweighs the saved per-file work when most files survive anyway. Threshold chosen so the most degenerate case (universal trigram like `App` in a C# repo) gracefully degrades to today's behaviour with at most one extra <1ms trigram lookup added to the elapsed time.
- **Observability — new `summary.literalPrefilter` field** on every `lineRegex` response. Always emits `used`, `candidateFiles`, `totalFiles`, `extractedFragments` (the lowercased word fragments that were actually fed to the trigram lookup, **not** the raw `regex-syntax` literals — `"pub fn"` becomes `["pub"]` because `"fn"` is below the 3-char trigram floor). `extractedFragmentsTruncated` is added when there are more than 5 fragments. `shortCircuited` is added only when the ratio guard tripped. `reason` is added only when the prefilter did NOT run (or short-circuited) — it explains why (`"no pattern has extractable literals"`, `"OR mode contains an unprefilterable pattern"`, `"candidate set covers N/M files (>50% threshold)"`, etc.). Two example shapes:
  ```json
  // applied:
  "literalPrefilter": {
    "used": true,
    "candidateFiles": 142,
    "totalFiles": 60314,
    "extractedFragments": ["orgapptypeid", "apptype"]
  }
  // skipped (no extractable literal):
  "literalPrefilter": {
    "used": false,
    "candidateFiles": 0,
    "totalFiles": 60314,
    "extractedFragments": [],
    "reason": "no pattern has extractable literals"
  }
  ```
  The pre-existing `perfHint` copy is updated to acknowledge the prefilter when fired (`"... even with the literal-trigram prefilter applied ..."`) vs. not (`"... could not narrow the search ..."`). A structured `code` discriminator (so callers don't have to parse `reason` text) is intentionally deferred to a follow-up — the current `reason` string is best-effort prose, not API contract.
- **Differential test guarantees parity, not just speed**: `test_xray_grep_line_regex_prefilter_differential_parity` runs a 6-file fixture, dispatches the same `xray_grep` call twice — once with the prefilter, once with `set_line_regex_prefilter_disabled_for_test(true)` — normalises occurrences (basename + line numbers) and asserts equality. The toggle is `#[cfg(test)]`-only via thread-local `Cell<bool>`; the production path has no runtime branch.
- **Bench coverage**: `benches/search_benchmarks.rs` adds `bench_line_regex_literal_extraction` with 5 representative patterns (constant_name `App\s*=\s*\d+`, anchored_word `^\s*pub\s+fn\s+\w+`, or_alternation `OrgAppTypeId|AppType\d+`, unprefilterable `\d+`, long_or_chain) — measures the dominant primitive cost (regex-syntax HIR walk + literal extraction), which is the only new per-call work added on the production hot path. Existing trigram benchmarks in the same file already cover the candidate-set lookup side.
- **End-to-end measurement**: `scripts/measure-ac4-shared.ps1` replays the 3 canonical user-story calls (`OrgAppTypeId\s*=\s*\d+`, `App\s*=\s*[0-9]+`, `OrgApp.*TypeId|App.*TypeId\s*=\s*\d`) against any repo via MCP JSON-RPC, runs each call N times (default 3), drops the cold-cache run, reports the median of the warm runs together with `summary.searchTimeMs`, `totalFiles`, `literalPrefilter.used`, `candidateFiles`, and `perfHint` presence. Fails loudly if the response lacks `summary.literalPrefilter` (so a stale binary cannot be silently mis-measured). Compare two binaries (baseline `main` vs feature branch) by running once with each `-XrayBin` and diffing the medians; numbers belong in [docs/measurements/ac4-literal-extraction-bench.md](docs/measurements/ac4-literal-extraction-bench.md).
- **Files**: new `src/mcp/handlers/grep_literal_extract.rs` (~143 LOC) + `grep_literal_extract_tests.rs` (22 unit tests covering basic / multi-byte / OR/AND / unprefilterable / anchored / character-class / nested groups). Wired into `src/mcp/handlers/grep.rs` via `compute_literal_prefilter` + `apply_literal_prefilter_summary`. 4 integration tests in `src/mcp/handlers/handlers_tests_grep.rs` cover OR-union, AND-intersect, short-circuit guard, and "summary field always present". `regex-syntax = "0.8"` added as an explicit dep (was already a transitive dep via `regex`).
- **Test delta**: `cargo test --bin xray grep` 275 / 275 passing; `cargo clippy --bin xray --tests` clean. Bench harness compiles via `cargo bench --bench search_benchmarks --no-run`.
- **Story**: [`user-story_xray-grep-lineRegex-perf-hints_2026-04-26.md`](user-story_xray-grep-lineRegex-perf-hints_2026-04-26.md) §AC-4. AC-1..AC-3 (perfHint copy & gating, lineRegex anchor CRLF fix, count-only summary) shipped 2026-04-25; AC-4 was deferred pending a measurable design.


## 2026-04-25

### Rename — `appendIdiom` → `appendRangeHint` in `xray_edit` response (2026-04-25)

- Renamed the `appendIdiom` response field to `appendRangeHint` for clarity. The field contains `{startLine, endLine}` for an INSERT-after-EOF follow-up call. Old name was confusing (`start > end` looked like a bug) and didn't convey its purpose.

### BREAKING (MCP single-string params: strict typing — step 2 of 2026-04-25 strict-typing migration)

- **Single-string MCP parameters now hard-reject wrong-type input (`array`, `number`, `bool`, `object`) and empty/whitespace-only strings.** Closes the asymmetry left over after the 2026-04-25 list-params migration: every list-shaped param (`terms`, `name`, `kind`, `file`, `parent`, `method`, `pattern`, `ext`) was strictified through `read_string_array`, but the matching single-value siblings (`class`, `attribute`, `baseType`, `from`, `to`, `date`, `author`, `message`, `path`, `repo`, `file` in git tools, `direction`, `mode`, `sortBy`) were still parsed by hand-rolled `args.get(K).and_then(|v| v.as_str())`. Wrong-type input on the OPTIONAL filter half (`class=["X"]`, `attribute=42`, etc.) silently dropped the filter and let the query proceed against the unfiltered superset — a real correctness regression, exhibited by [`scripts/test-r3-class-array.ps1`](scripts/test-r3-class-array.ps1) which produced a 21-node call tree from `xray_callers method=["dispatch_tool"] class=["OrderService"]` instead of an error. Wrong-type input on the REQUIRED half (`repo`, `file`) collapsed to a misleading `"Missing required parameter"` error. Empty strings (`baseType=""`, `class=""`) silently fell through to no-filter.
- **Migration recipe** for callers (LLMs, scripts, custom MCP clients):
  - single value: `"class": ["UserService"]` -> `"class": "UserService"`
  - empty (was `"baseType": ""`): omit the key entirely
  - enum: `"direction": ["up"]` -> `"direction": "up"`
- **Validator surface**: four new helpers in `src/mcp/handlers/utils.rs`, symmetric to the existing `read_string_array`:
  - `read_string(args, key) -> Result<Option<String>, String>` — optional. `Ok(None)` on missing/null; `Err` on wrong type, empty string, or whitespace-only string. Internal whitespace is preserved (regex-significant, mirror of `read_string_array` element-skip semantics).
  - `read_required_string(args, key) -> Result<String, String>` — required. Distinguishes `"Missing required parameter: '<key>'."` (missing/null) from the wrong-type message; the legacy pattern collapsed both into the misleading "missing" error.
  - `read_enum_string_with_default(args, key, allowed, default)` — closed-set + default. Used for `direction` (default `"up"`) and `mode` (default `"or"`). Case-insensitive membership, returns the user-supplied casing.
  - `read_enum_string_opt(args, key, allowed)` — closed-set, no default (returns `None` when absent). Used for `sortBy` where unset means "do not sort".
  Error messages cite the key in single quotes, name the offending JSON type, and reference the `2026-04-25` migration plus a usage example — mirror of the `read_string_array` diagnostic shape pinned in `read_string_array_rejects_string_form_with_actionable_message`.
- **Drift-guards for the bare-string enum domains.** `direction`, `mode`, `sortBy` are not backed by Rust enums (they are JSON strings), so the compile-time exhaustive-match guard used for `kind`/`ALL_KINDS` is not available. Three `pub(crate)` const slices were added next to their consumers — `ALL_DIRECTIONS = &["up","down"]` (in `callers.rs`), `ALL_GREP_MODES = &["or","and"]` (in `grep.rs`), `ALL_SORT_FIELDS = &["cyclomaticComplexity","cognitiveComplexity","maxNestingDepth","paramCount","returnCount","callCount","lambdaCount","lines"]` (in `definitions.rs`). Drift-guard tests in `src/mcp/handlers/utils_tests.rs::drift_guards` pin the slice contents AND assert that every entry in `ALL_SORT_FIELDS` round-trips through `read_enum_string_opt` while a non-member produces an error enumerating the full slice — if a developer adds a variant without wiring up the consumer (or vice versa), the test fires.
- **Tier-1 + Tier-2 in this PR; Tier-3 deferred.** The 24 sites where wrong-type input actually changes user-visible behaviour are migrated:
  - High-severity optional filters (silently-dropped before): `callers.rs::class` x1, `definitions.rs::{attribute, baseType}` x2, `git.rs::{from, to, date, author, message, path}` x14.
  - Medium-severity enum defaults (silently-coerced before): `callers.rs::direction` x2, `grep.rs::mode` x1, `definitions.rs::sortBy` x1.
  - REQUIRED params (`git.rs::{repo x5, file x2}`) also migrated to `read_required_string` because they share the helper and benefit from the wrong-type-vs-missing distinction.
  Deferred to a hypothetical step 3: `fast.rs::dir` x2, `mod.rs::dir` x2, `grep.rs::dir` x1, `edit.rs::path` x1 (all have a default-from-server-dir fallback that masks wrong-type as "user wanted default" — net win is error-message clarity only). Numeric/bool params (`maxResults`, `dryRun`, etc.) also out of scope.
- **CLI is unaffected.** All CLI subcommands continue to accept the same input shapes; the migration is exclusively at the MCP JSON-RPC boundary.
- **`xray_definitions` `sortBy` validation consolidated.** The inline `if let Some(ref sort_field) = sort_by { let valid = ["cyclomaticComplexity", ...]; if !valid.contains(&sort_field.as_str()) { return Err("Invalid sortBy value '...'") } }` block in `parse_definition_args` was deleted in favour of the single `read_enum_string_opt(args, "sortBy", ALL_SORT_FIELDS)?` call. Behaviour is preserved (same closed set of 8 valid values); the only user-visible change is the unified error shape `'sortBy' must be one of [...]` instead of the bespoke `Invalid sortBy value '...'`.
- **Test coverage delta**: full `cargo test --bin xray --features lang-csharp,lang-typescript,lang-rust` **2 293 passed** (was 2 264 pre-PR; +29 net new tests). Coverage focus: `read_string` happy-path/null/wrong-type/empty/whitespace; `read_required_string` missing-vs-wrong-type distinction; `read_enum_string_*` member/non-member/wrong-type/case-insensitivity; one e2e in [`e2e-test.ps1`](e2e-test.ps1) (`T-CLASS-ARRAY-REJECT`) asserting `class=["..."]` is hard-rejected with `isError=true` plus `'class'` and `2026-04-25` in the hint. In addition to the +29 new tests, 1 existing test was deleted (`test_base_type_empty_string_treated_as_no_filter` — its premise ("silent None") is now contradicted by the strict contract) and 2 were renamed/updated to assert the new behaviour (`test_parse_args_base_type_empty_string_is_none` → `_rejected`; `test_parse_args_sort_by_invalid_rejected` switched its assertion from `Invalid sortBy value 'X'` to `'sortBy' must be one of [...]`). `cargo clippy --tests --bin xray -- -D warnings` clean.
- **Provenance**: surfaced during Tier-3/Tier-5 cross-validation of the 2026-04-25 list-params migration (session 2026-04-25). Story [`docs/user-stories/todo_2026-04-25_strict-string-params-step2.md`](docs/user-stories/todo_2026-04-25_strict-string-params-step2.md) §8 documents the validation findings (real bug; inventory accurate; severity tiering; recommended scope cut to Tier-1+2 for first PR). Two cross-LLM-review adjustments from the validation pass were applied during implementation: (1) `read_string` returns `Err` on empty/whitespace (not `Ok(None)`) — silently treating empty as absent would re-introduce the same "silent filter dropped" failure mode the migration is closing; (2) drift-guard tests are direct unit tests on the helpers + const slices, not live JSON-RPC dispatch — the e2e dispatch surface is already covered by [`scripts/test-r3-class-array.ps1`](scripts/test-r3-class-array.ps1).


### UX (xray_definitions XML on-demand: partial-path resolution — 2026-04-25)

- **`xray_definitions` XML on-demand now resolves basename / path-suffix inputs against the indexed file list when the verbatim path does not exist on disk.** Previously, `file=["app.config"] name=["X"]` failed with `"Failed to resolve XML file 'app.config': ..."` even when exactly one indexed XML file ended in `app.config` — callers were forced to round-trip through `xray_fast` to discover the canonical path before re-issuing `xray_definitions`. After this change, the unique indexed match is silently re-resolved through the same `resolve_xml_file_path` sandbox check, so basename and path-suffix inputs (e.g. `configs/app.config`) work transparently without weakening the workspace boundary.
- **The fallback uses path-component-aligned suffix matching, not substring.** The 2026-04-17 security review explicitly forbade `web.config` resolving to `webapp.config` (different basename component, but a substring match would silently leak data from the wrong file). The new `resolve_via_index_suffix` helper splits both input and indexed paths on `/` (after `\\` → `/` normalisation), then requires the **last N components** of the indexed path to be byte-equal (case-insensitive) to the input components. `web.config` therefore does NOT match `site/webapp.config` because the basenames differ — the existing `test_xml_resolve_no_substring_collision` regression test stays green.
- **Ambiguity is reported, never silently merged.** When two or more indexed files end with the same path-component suffix, the handler returns an error listing up to 5 candidates plus the array-form `xray_fast pattern=["..."]` remediation hint. No silent pick, no merge across files. (`xray_fast` requires array `pattern` post-2026-04-25 list-params migration; the hint reflects that.)
- **Sandbox contract preserved (MAJOR-2 from the 2026-04-17 review).** The fallback is **gated to plain workspace-relative inputs**: absolute paths (`/etc/app.config`, `C:\\etc\\app.config`), Windows drive prefixes, and inputs containing `..` segments fall through to the original `resolve_xml_file_path` error unchanged. Without this gate, an explicit outside-workspace input could be silently reinterpreted as a suffix query against an unrelated indexed file with the same trailing components — downgrading the explicit-rejection contract to "reinterpret if it happens to match". Caught by the commit-reviewer subagent in the first iteration of this fix.
- **Performance: zero regression on exact-path requests.** The suffix lookup runs ONLY on the not-found error path. The matcher is `O(F * C)` where `F = indexed_files.len()` and `C = input.components().len()` — a linear scan over file paths with a short component-equality check per file, well below the cost of the canonicalisation that just failed.
- **Internal mechanism**: `try_intercept` in `src/mcp/handlers/xml_on_demand.rs` gained an `indexed_files: &[String]` parameter, threaded from `&index.files` at the single call site in `handle_xray_definitions`. New `pub(crate) enum SuffixResolution { Unique(String), Ambiguous(Vec<String>), None }` and `pub(crate) fn resolve_via_index_suffix(input, indexed_files) -> SuffixResolution` encapsulate the matching logic and are unit-testable without filesystem fixtures.
- **Provenance**: surfaced during the 2026-04-25 LLM-agent cross-repo session that produced `docs/user-stories/todo_2026-04-25_definitions-file-suffix-matching.md`. The original story complained about silent zero-results for `file=["Foo.cs"]`, but code validation showed the index-based path already does substring resolution via `apply_entry_filters` — the real gap was the XML on-demand branch's exact-path requirement, narrowed and addressed here. Story §6 documents the validation findings and the closed acceptance criteria.
- **Tests** (`src/mcp/handlers/definitions_tests.rs`):
  - 4 integration tests via `handle_xray_definitions`: basename resolves to unique nested file; path-suffix (`configs/app.config`) resolves; ambiguous basename returns error with array-form hint; `web.config` does NOT resolve to `webapp.config` (security regression mirror).
  - 2 sandbox regression tests: absolute outside-workspace input (Unix `/etc/...` or Windows `C:\\etc\\...`) does NOT use fallback even when the trailing components match an in-workspace indexed file; `..` segments do NOT use fallback.
  - 8 unit tests on `resolve_via_index_suffix`: basename-unique, path-suffix-unique, ambiguous-lists-all, no-substring-collision, case-insensitive, normalises-backslashes, empty-input-is-none, input-longer-than-path-is-none.
  - All `#[cfg(feature = "lang-xml")]`. Full bin suite **2267 / 2267 passing**, clippy `-D warnings --all-features` clean. Reviewed by `commit-reviewer` subagent twice; both rounds caught real issues (sandbox-contract regression in absolute-path branch + stale single-quoted `xray_fast` hint shape) addressed before commit.


### Tooling (xray_info per-file metadata mode + xray_edit insert-idiom hint + xray_grep lineRegex CRLF anchor fix — 2026-04-25)

- **`xray_info` now accepts `file=["path", …]` and returns per-file metadata WITHOUT loading file contents into the response.** Closes the policy-violation escape hatch where agents fell back to `Get-Content | Measure-Object` (or `wc -l`) to discover line counts before composing an `xray_edit` call. Response shape: `{files: [{path, resolvedPath, lineCount, byteSize, extension, indexed, lineEnding}], summary: {requested, returned}}`. `lineCount` mirrors `edit::count_lines` exactly (trailing `\n` is a terminator, not a line) so the value can be fed straight back into `xray_edit` ranges — e.g. the append-EOF idiom `startLine: lineCount+1, endLine: lineCount`. Per-file errors (missing path, outside workspace, file > `MAX_INDEX_FILE_BYTES`) are reported in-band as `{path, resolvedPath, error}` so a single bad path in a batched request never aborts the rest. Workspace-boundary check uses `is_path_within` against BOTH raw `server_dir` and the canonicalised form (handles symlinks consistently with the rest of the path-security surface). `file=[]` (empty array) preserves the existing index-summary path — no shape change for the no-arg call. Schema published via `tools/list` declares `file` as `array<string>` and is automatically picked up by `arg_validation::known_args()` (no separate validator wiring).
- **`xray_edit` schema now teaches both insert-mode forms.** The `startLine` description spells out the append-EOF idiom (`startLine = lineCount+1, endLine = lineCount`); the `endLine` description (already shipped) documents the insert-before-line idiom (`endLine = startLine-1`). The `tips.rs` INTENT → TOOL MAPPING gets one new line `"INSERT lines (no replace)" -> xray_edit Mode A empty range: startLine:N,endLine:N-1 | startLine:lineCount+1,endLine:lineCount` so agents stop sending `startLine:N, endLine:N` (= REPLACE line N) when they meant to INSERT. Lock-in test `test_xray_edit_schema_teaches_insert_and_append_idioms` (`src/tips_tests.rs`) prevents regression of either schema string.
- **`xray_grep lineRegex=true` no longer silently misses anchored matches on Windows-edited (CRLF) files.** Root cause: `handle_line_regex_search` ran a fast-rejection pre-check `re.is_match(&content)` on whole-file content with `RegexBuilder::multi_line(true)` only. Under `multi_line` alone, `$` anchors before `\n` exclusively — on CRLF input the byte preceding `\n` is `\r`, so `\}$` against `}\r\n…` fails the whole-file pre-check and the file is dropped before per-line scanning ever runs. Symptom in transcripts: `xray_grep terms=["\}$"] lineRegex=true` returned 0 hits where `Select-String -Pattern '\}$'` returned thousands. **Fix**: add `.crlf(true)` to the `RegexBuilder` chain so `^` and `$` treat `\r\n` as a single line terminator, matching the `str::lines()` semantics already used by the per-line scan. `^`-anchored patterns were not affected (the per-line scan strips trailing `\r`, and `^` matches at every `\n`-bounded position regardless), so this is a `$`-anchor-on-CRLF-only fix — pure-LF behaviour is byte-identical to before. Schema description for `lineRegex` and the corresponding tip text both updated to spell out the new `crlf=true` contract, default case-sensitivity, and the `(?i)` opt-in.
- **UTF-16 line-ending detection (reviewer-caught MEDIUM, same change).** Initial `detect_line_ending` helper for the new `xray_info` file mode scanned at byte granularity — it correctly classified UTF-8 CRLF/LF/MIXED but misclassified UTF-16 LE/BE CRLF as `LF` because the on-disk byte preceding `0x0A` in UTF-16 is `0x00`, not `0x0D`. **Fix**: `detect_line_ending` now BOM-detects UTF-16 LE (`FF FE`) and UTF-16 BE (`FE FF`) and dispatches to a new helper `detect_line_ending_utf16(body, big_endian)` that scans at u16-code-unit granularity. The non-UTF-16 byte path is unchanged. Two regression tests in `handlers_tests_misc.rs` (`test_xray_info_file_mode_detects_crlf_in_utf16le_with_bom`, `..._utf16be_with_bom`) write BOM-prefixed UTF-16 files containing `a\r\nb\r\n` and assert `lineEnding == "CRLF"`.
- **Visibility wiring**: `tips.rs` fallback line in INTENT → TOOL MAPPING now reads `"If uncertain about file type/lines/encoding, call xray_info first (file=[\"X\"] -> lineCount/byteSize/lineEnding; not Get-Content/wc -l). Do not default to raw file reading."` — makes the new mode discoverable to LLM agents at tool-discovery time without bloating the instructions token budget (still under the 2250 ceiling enforced by `test_instructions_token_budget`).
- **Tests**: full bin suite **2253 / 2253 passing** (= 2244 pre-PR + 3 lineRegex CRLF + 9 xray_info file-mode + 1 schema lock-in − 0 deletions). Reviewed by `commit-reviewer` subagent twice; one MEDIUM finding (UTF-16 misclassification) addressed before commit. Bridge with the existing `appendIdiom` work in PR #212: the latter teaches the agent what to send next from a successful `xray_edit` response; this PR teaches it where to look BEFORE the first `xray_edit` call (file metadata, schema-level idiom hints) so the bursty-edit-followed-by-out-of-range cycle is broken at both ends.
- **Provenance**: surfaced during the 2026-04-25 LLM-agent debugging session that produced `docs/user-stories/todo_2026-04-25_xray-edit-append-and-line-staleness.md` §2.2 (CRLF anchor bug) and §2.3 (per-file metadata mode), plus a follow-up insert-idiom hint discussed mid-session. Closes both items + the open question §5.2 ("should `xray_info file` accept an array? — YES").



### BREAKING follow-up (file_filter_raw multi-file reject — 2026-04-25)

- **`xray_definitions` now hard-rejects multi-file `file=[A,B,...]` requests in two single-file-only code paths**: XML on-demand parsing (when the request shape is on-demand-eligible — has `name` or `containsLine` AND at least one entry has an XML-family extension) and `containsLine` substring lookup. Both paths are conceptually single-file (open one document; locate one line in one document) and previously degraded silently when given a multi-file array because the array was joined to a comma-string bridge (`"a.xml,b.xml"`) before reaching them. Symptoms before the fix: `file=["A.config","B.config"]` produced a cryptic "file not found" after a slow `fs::metadata` stat (XML on-demand tried to open the literal joined path); `file=["A.cs","B.cs"], containsLine=10` silently returned an empty result set (substring scan against the bridge string never matched any indexed file path).
- **Reject is gated on on-demand-eligibility, NOT on "array contains XML extension"**: requests that pass an XML-looking multi-file array WITHOUT `name`/`containsLine` (e.g. `file=["foo.xml","bar.xml"]` with no other filter) FALL THROUGH to the index path so its existing Hint E ("XML extension not indexed; use `containsLine` or `name`") can fire. Without this gate, the multi-file reject would preempt Hint E and suggest `file=["foo.xml"]` — but a one-element XML array without name/containsLine STILL would not activate on-demand parsing, so the suggestion would lead nowhere. (Caught by the commit-reviewer subagent in the first iteration of this fix.)
- **New error shape** (single-file-required diagnostic, raised before any filesystem access):
  - XML on-demand: `"XML on-demand requires a single file path, but `file` has 2 entries: [\"A.cs\",\"B.xml\"]. Run xray_definitions once per file (suggested first call: file=[\"B.xml\"]). XML on-demand opens and parses one file at a time; multi-file batching is not supported."` — the suggestion always points at the FIRST XML-looking entry in the array (B.xml in mixed-extension example), not at literal index 0.
  - `containsLine`: `"containsLine requires a single file in 'file' (got 2 entries: [\"A.cs\",\"B.cs\"]). Run xray_definitions once per file: file=[\"A.cs\"], containsLine=10."`
- **Internal mechanism**: a new `pub file_filter_raw: Vec<String>` field on `DefinitionSearchArgs` carries the un-normalized array straight from `read_string_array` (no lowercasing, no `\` → `/` rewrite). The legacy `file_filter: Option<String>` (comma-joined bridge) and `file_filter_terms: Option<Vec<String>>` (lowercased, slash-normalized for index-side substring matching) are retained for the hint paths and `file_matches_filter` that already split internally. The case-preserving `file_filter_raw` is mandatory for filesystem-touching code paths because case-sensitive filesystems (Linux/macOS) reject the lowercased path.
- **Provenance**: surfaced during cross-repo Tier 4.6 validation of the 2026-04-25 list-params migration in a C#/SQL/XML repository. The user observation `file=["Directory.Build.props","NuGet.Config"]` produced a cryptic single-file error, which led to the audit of all seven `args.file_filter` consumer sites and the severity classification (2 Important, 2 Low UX, 3 OK because they already split the joined bridge string internally).
- **Single-file array unaffected**: `file=["only.xml"]` (one element) continues to hit XML on-demand and `containsLine` exactly as before. The reject is keyed on `len > 1`, not on "is array".
- **Tests** (`src/mcp/handlers/definitions_tests.rs`):
  - `test_parse_args_populates_file_filter_raw` — pins the bridge-vs-raw contract.
  - `test_parse_args_file_filter_raw_empty_when_no_filter` — empty-when-absent invariant.
  - `test_parse_args_file_filter_raw_preserves_case` — critical regression guard for case-sensitive FS.
  - `test_contains_line_rejects_multi_file_array` — multi-file containsLine errors with `'single file'` + both filenames + `containsLine=N` echoed for actionability.
  - `test_contains_line_single_file_array_still_works` — single-element array still returns the containing class (regression guard so the new reject does not shadow legitimate calls).
  - `test_xml_on_demand_rejects_multi_file_array` — multi-file XML errors before any filesystem touch.
  - `test_xml_on_demand_single_file_array_still_works` — single-element XML on-demand still hits the XML parser (`summary.xmlOnDemand == true`).
  - `test_xml_on_demand_rejects_mixed_extensions_with_xml` — `file=["A.cs","B.xml"]` with `name` set rejects, echoes both filenames, and the suggested retry points at the XML-looking entry (`B.xml`) — not at the literal first slot.
  - `test_xml_on_demand_mixed_ext_falls_through_when_not_eligible` — `file=["A.cs","B.xml"]` WITHOUT `name`/`containsLine` does NOT error (the multi-file reject is gated on the on-demand-eligibility check, not on "array contains XML"). Pins the regression that the commit-reviewer subagent caught in the first iteration of this fix.
  - `test_hint_e_comma_separated_file_filter_with_name_rejects` — split from the previous `test_hint_e_comma_separated_file_filter`. Asserts the new error contract for the on-demand-eligible shape (multi-XML + `name`).
  - `test_hint_e_comma_separated_file_filter_without_name_falls_through_to_hint` — split from the previous `test_hint_e_comma_separated_file_filter`. Restores hint-path coverage for the file-only multi-XML shape (no `name`, no `containsLine`) — the multi-file reject must NOT preempt Hint E here.
- Full suite: **2 227 unit tests pass** (was 2 222 in the bin target before this follow-up; +5 net = 9 new tests added, 1 pre-existing test split into 2). All previously-passing tests still pass; only the renamed/split `test_hint_e_comma_separated_file_filter_*` pair changes contract from "asserts hint" to two distinct assertions tied to the new eligibility-gated reject.


### BREAKING (MCP list params: comma-strings → arrays — 2026-04-25)

- **MCP list-style parameters now require JSON arrays. Comma-separated strings are hard-rejected** with an error citing the param name, the date `2026-04-25`, and the word `array`. The migration covers every list-shaped MCP arg across the indexable surface:
  - `xray_grep`: `terms`, `file`, `ext`
  - `xray_definitions`: `name`, `kind`, `file`, `parent`
  - `xray_callers`: `method`, `ext`
  - `xray_fast`: `pattern`, `ext`
  - `xray_reindex`, `xray_reindex_definitions`: `ext`
  Single-string parameters were **not** touched: `class`, `dir`, `repo`, `path`, `xray_git_*.file` (single-file by design — `git --follow` semantics require one starting path).
- **Migration recipe** for callers (LLMs, scripts, custom MCP clients):
  - single value: `"terms": "foo"` → `"terms": ["foo"]`
  - multi-value: `"ext": "rs,toml"` → `"ext": ["rs", "toml"]` (note: split on commas — do NOT keep them inside a single element)
  - empty (was `"ext": ""`): `"ext": []` (or omit the key)
- **Why now**: the prior comma-string contract had two real defects. (a) Stringified arrays from JSON.stringify() — common when a caller naively passed a JS array to an MCP transport that didn't validate — became literal substring queries (`[\"foo\"]` searched for the bracket characters); auto-switch to phrase mode then masked the mistake with a misleading `searchModeNote`. (b) Values containing literal commas (path fragments, regex alternation) had to be escaped or carried in `phrase=true`. Closed-form arrays remove both ambiguity surfaces.
- **Validator surface**: a new helper `read_string_array` in `src/mcp/handlers/utils.rs` accepts JSON `array<string>` (and treats missing/`null` as the empty array), rejects every other shape — bare strings, numbers, objects, booleans — with the message `"'{key}' must be an array of strings (got {type}). The string-with-comma form was removed in the 2026-04-25 migration. Example: '{key}': ["a","b"]."`, and on a non-string array element returns the element-specific variant `"'{key}' must be an array of strings; element [{i}] is {type} (got {value}). Example: '{key}': ["a","b"]."`. Each handler dispatches through this helper at the boundary; downstream code paths that historically used `String + .split(',')` either consume the array directly (`xray_grep.terms`, `xray_callers.method`, `xray_fast.ext`) or take a `.join(",")` bridge for backward-compatible call sites (`xray_definitions.{name,kind,file,parent}`, `xray_callers.ext`, `xray_fast.pattern`, `xray_reindex(_definitions).ext`).
- **Drift-guard**: a new constant `ALL_KINDS: &[DefinitionKind]` next to the enum + an exhaustive-match unit test prevents the `kind` value list from drifting away from the source-of-truth enum (the previous schema-description list lagged the real enum by one variant — `xmlElement`).
- **CLI is unaffected**. `xray serve --ext rs,md` and all other CLI subcommands continue to accept comma-separated values; the migration is exclusively at the MCP JSON-RPC boundary. CLI users see no behavior change.
- **Tests**: helper-level coverage in `src/mcp/handlers/utils_tests.rs::read_string_array_rejects_string_form_with_actionable_message` pins the canonical rejection shape for the helper. Dispatcher-level coverage is split: a new table-driven test `test_all_migrated_keys_reject_bare_string_form` (in `src/mcp/handlers/handlers_tests_misc.rs`) exercises 9 `(tool, key)` pairs from steps 2–4 (`xray_grep.{terms,file,ext}`, `xray_definitions.{name,kind,file,parent}`, `xray_callers.{method,ext}`) via the actual `tools/call` dispatcher — a future regression that re-introduces bare-string parsing in any of these handlers hard-fails; `xray_fast.{pattern,ext}` and `xray_reindex(_definitions).ext` are covered by per-handler regression-pair tests inline in their own test modules (added in steps 5/6). Positive-side regression tests assert array-form succeeds with discriminating output assertions (e.g., `files >= 1` for `ext=["rs"]` against a default `--ext cs` server, where bridge regressions would silently yield 0). End-to-end (`e2e-test.ps1`) rewrote 20 surviving string-form payloads to array form across xray_definitions, xray_grep, and xray_fast; full e2e suite passes 92/0.
- **Schema/`tools/list`**: the input schemas published via `tools/list` now declare these fields as `{"type": "array", "items": {"type": "string"}}`. MCP clients that introspect the schema and validate before dispatch will surface the change at request time rather than as a runtime error.



### Reliability (PR-B: quiet-interval autosave — close the bursty-edit data-loss window)

- **`start_watcher`'s autosave gate is now two-tier: `AUTOSAVE_QUIET_INTERVAL` (30s) flushes after a recent burst, `AUTOSAVE_MAX_INTERVAL` (10 min, the legacy value, renamed for clarity) is the unconditional ceiling.** Closes Hole #2 from `user-stories/meta-checkpoint-durability.md`. Pre-PR-B the only autosave gate was `last_autosave.elapsed() >= AUTOSAVE_INTERVAL` (10 min). A user could delete 50 files (events processed by `process_batch`, in-RAM index updated), be idle for 9m59s, and force-kill the process — losing the entire 50-file delta because `periodic_autosave` had not yet fired. PR-A (post-reconcile checkpoint) didn't help because reconciliation only runs at startup, not on subsequent watcher events. PR-B adds a `have_unsaved: bool` flag set after every successful `process_batch` and cleared after every save; the new gate `autosave_due(have_unsaved, since_last_save)` returns `(have_unsaved && since_last_save >= AUTOSAVE_QUIET_INTERVAL) || since_last_save >= AUTOSAVE_MAX_INTERVAL`. Bounded data loss is now ~30s of unflushed activity instead of up to ~10 min.
- **Why this design**: bound expressed in seconds (user-meaningful) rather than in events (`notify` emits multiple events per file save — an event-count threshold is ambiguous). Single `bool`, not a counter — no `process_batch` signature change. Idle workspaces still write at most once per 10 min (`have_unsaved` stays false). Bursty workspaces write at most once per 30s of activity instead of unbounded amplification — the trade-off the user-story analyzed in detail.
- **Where the gate fires**: all three existing autosave check sites in `start_watcher` (force-flush after `MAX_ACCUMULATE`, idle-timeout in the empty-pending branch, opportunistic post-batch in the non-empty branch). The `have_unsaved=true` write happens immediately after each `process_batch` returns success on a non-empty input — by definition the in-RAM index has changes that haven't hit disk yet. Cleared after every successful save so the next 30s window starts fresh.
- **Helper extracted for testability**: `autosave_due(have_unsaved: bool, since_last_save: Duration) -> bool` is a pure function with no `Instant` / no I/O. Constants `AUTOSAVE_QUIET_INTERVAL` and `AUTOSAVE_MAX_INTERVAL` are `pub(crate)` so test code can reference them without hard-coded duplicates.
- **Tests**: `src/mcp/watcher_tests.rs` adds 5 unit tests:
  - `test_autosave_due_skipped_when_idle_and_below_max` — 0/29/120s and `MAX-1s` with `have_unsaved=false` all return false (steady-state idle).
  - `test_autosave_due_skipped_when_unsaved_but_below_quiet` — 0/15s and `QUIET-1s` with `have_unsaved=true` return false (avoids per-event amplification during a sustained burst).
  - `test_autosave_due_fires_on_quiet_interval_with_unsaved` — `QUIET`, `QUIET+1s`, 120s with `have_unsaved=true` all return true (the bursty-then-idle case PR-B closes).
  - `test_autosave_due_fires_on_max_interval_even_when_idle` — `MAX` and `MAX+1s` with `have_unsaved=false` return true (defensive ceiling preserves legacy behavior).
  - `test_autosave_due_constants_have_expected_values` — pins 30s / 600s budgets and the invariant `QUIET < MAX`.
  Full `cargo test --bin xray --features lang-csharp,lang-typescript,lang-rust` 2197 passed; `cargo clippy --tests -- -D warnings` clean.
- **Reviewer-caught MEDIUM (commit-reviewer subagent, second pass)**: the post-reconcile checkpoint callsite at the top of `start_watcher` still dropped the new `bool` return value via `let _ = periodic_autosave(...)`, so a failed startup save would leave `have_unsaved=false` and the comment's promise that "the next quiet-interval tick will retry" was a lie — the retry could not happen until `AUTOSAVE_MAX_INTERVAL`. **Fix**: capture `saved_ok`, still bump `last_autosave` to throttle, and `if !saved_ok { have_unsaved = true; }` so a failed cold-start save propagates into the loop and the first quiet-interval tick after the watcher starts retries the durability.
- **Reviewer-caught MEDIUM (commit-reviewer subagent, first pass)**: two `start_watcher` exit paths — generation-change and the `Disconnected` channel branch — called `process_batch` and then `break`-ed without saving, so the final batch of dirty files lived only in RAM and was lost on a force-kill timed at the same moment as the watcher tear-down. **Fix**: both exit paths now set `have_unsaved=true` after the best-effort `process_batch` and call `periodic_autosave` once before `break` (best-effort `let _ = ...` because the thread is exiting and there's no retry surface). The 4 in-loop callsites unchanged in placement but now use the conditional-clear pattern below.
- **Reviewer-caught LOW (same first pass)**: `periodic_autosave` returned `()`, so callers cleared `have_unsaved=false` even when the save actually failed (poisoned lock, write error). The next retry would only happen after `AUTOSAVE_MAX_INTERVAL` (10 min), masking the failure for up to 10 minutes — exactly the data-loss window PR-B was supposed to close. **Fix**: `periodic_autosave -> bool` (true = durably consistent / no-op, false = ≥1 save or read failure). Callers always bump `last_autosave = now` (throttle next retry to one `QUIET_INTERVAL` instead of busy-looping) but only `if saved_ok { have_unsaved = false; }` so a transient failure keeps the dirty flag and the next quiet-interval tick retries. New unit tests: `test_periodic_autosave_returns_true_on_success`, `test_periodic_autosave_returns_true_on_empty_indexes`, `test_periodic_autosave_returns_false_on_poisoned_lock` (latter spawns a thread that takes the write lock and panics, then asserts `periodic_autosave` returns false on the poisoned `RwLock`).



### Fix (post-reconcile checkpoint — close the durability window after PR #208)

- **`start_watcher` now persists the new baseline to disk immediately when startup reconciliation actually changed the indexed content or definition state.** PR #208 stopped `xray_info` from *reporting* stale post-removal counters via `live_file_count()`, but the on-disk `.meta` was still only refreshed every `AUTOSAVE_INTERVAL` (10 minutes) by `periodic_autosave` or by graceful shutdown. A forced kill (`Stop-Process -Force`, `cargo install --force` overwriting the binary mid-flight, OS crash, power loss) within that window resurrected the pre-reconcile counter on next start — exactly the ratchet PR #208 fixed at the API layer. **Fix shape (Hole #1 from `user-stories/meta-checkpoint-durability.md`)**: `reconcile_content_index` now returns `(added, modified, removed): (usize, usize, usize)` (mirroring the existing `reconcile_definition_index_nonblocking` signature); `start_watcher` captures both tuples and calls `periodic_autosave` exactly when something actually changed. New helper `post_reconcile_checkpoint_needed(content_added, content_modified, content_removed, def_changed) -> bool` keeps the decision pure and testable. `last_autosave` is bumped after the save so the 10-minute periodic timer doesn't fire a duplicate save shortly after for no reason. Steady-state startups (in-sync workspace) pay zero — the gate evaluates false and no write happens. Out-of-sync startups pay one full `periodic_autosave` (~1.6-3.2s on a 48K-file repo per `docs/benchmarks.md` extrapolation, well under the cost of losing the ratchet fix to a force-kill).
- **Reviewer-caught HIGH (commit-reviewer subagent, 2026-04-25, first pass)**: initial implementation gated on `content_before != content_after` (net live-count delta). That missed the offline-replace case — delete A.cs + add B.cs with no def change keeps `live_file_count` constant but still mutates `idx.files[]` and the inverted index, so a force-kill of session B would let session C load a stale on-disk content index (removed file present, added file missing). **Fix**: gate on add/remove **counts** (`content_added > 0 || content_removed > 0 || def_changed`) instead of net delta. New regression test `test_post_reconcile_checkpoint_needed_triggers_on_content_replace` pins the contract.
- **Reviewer-caught MEDIUM #1 (same first pass)**: e2e `T-CHECKPOINT-AFTER-RECONCILE` originally killed session B as soon as stderr matched `Post-reconcile checkpoint`, but that log is emitted *before* the save call — on a slow box the kill could land mid-save, causing flakes even when product code is correct. **Fix**: wait for `Periodic autosave complete` (emitted after the atomic tmp+rename in `save_compressed`) before killing. Failure-message branches distinguish "never triggered checkpoint" from "triggered but save didn't complete in 8s".
- **Reviewer-caught MEDIUM #2 (commit-reviewer subagent, 2026-04-25, second pass)**: post-HIGH-fix gate `(content_added > 0 || content_removed > 0 || def_changed)` still excluded **modify-only** reconciles. When startup reconciliation finds a file whose content changed offline (mtime > `idx.created_at - 2s`) but the file set is otherwise stable, `reconcile_content_index` rewrites that file's postings in RAM without touching `idx.files[]`. Without a post-reconcile save, force-kill of session B would let session C load the **pre-modify** postings from disk and serve outdated `xray_grep` results until the next periodic autosave (up to 10 minutes). The bug is silent — `xray_info` `files` count is correct, but search results are stale. **Fix**: helper now takes `content_modified` as a fourth argument; gate is `content_added > 0 || content_modified > 0 || content_removed > 0 || def_changed`. New unit test `test_post_reconcile_checkpoint_needed_triggers_on_content_modify` pins the gate; new end-to-end test `test_post_reconcile_checkpoint_writes_postings_after_modify_only` builds an index, saves it, modifies one file's content offline, runs the post-reconcile sequence, reloads the on-disk index, and asserts the new tokens are present in the on-disk inverted index (pre-fix would still serve old tokens).
- **Tests**: `src/mcp/watcher_tests.rs` adds 6 helper unit tests (`test_post_reconcile_checkpoint_needed_triggers_on_content_add`, `..._on_content_removal`, `..._on_content_modify`, `..._on_content_replace`, `..._on_def_change`, `..._skipped_on_noop`) and 2 end-to-end durability tests (`test_post_reconcile_checkpoint_writes_meta_after_removal` — counter durability after offline removal; `test_post_reconcile_checkpoint_writes_postings_after_modify_only` — posting-list durability after offline modify). **End-to-end** regression added in `e2e-test.ps1::T-CHECKPOINT-AFTER-RECONCILE`: build with 3 files → delete 1 file → start `serve --watch` → wait for both `Post-reconcile checkpoint` AND `Periodic autosave complete` log lines → **force-kill** the process → start a fresh `serve` (without `--watch`) → assert `xray_info` content `files=2` purely from the on-disk state the killed session left behind. Pre-fix this scenario would report `files=3`. Full `cargo test --bin xray --features lang-csharp,lang-typescript,lang-rust` 2189 passed; `cargo clippy --tests -- -D warnings` clean.


### Fix (stale `idx.files` counter — cross-session ratchet in `xray_info`)


- **`xray_info`, `IndexMeta`, and audit logs no longer report stale file counts after deletions for either content or definition indexes.** Root cause: `idx.files: Vec<String>` is an append-only file_id allocator (slot 0 = first ever indexed file, slot N = N+1th, never reused — see `src/lib.rs::ContentIndex` and `src/definitions/types.rs::DefinitionIndex`). Removal paths (`reconcile_content_index` Phase 4, `update_content_index` Phase 3, `reconcile_definition_index_nonblocking` Phase 4, `remove_file_from_def_index`) decremented `path_to_id` and `file_token_counts[fid] = 0` but left `idx.files[fid]` untouched. Reporting callsites that used `idx.files.len()` (`handle_xray_info`, `content_index_meta`, `definition_index_meta`, `estimate_*_memory`, `summary["indexFiles"]`, `serve` startup logs, `periodic_autosave`, shutdown log) thus reported allocator capacity, not live count. The drift was persisted across sessions via `IndexMeta.files` in the `.meta` files, ratcheting upward every reconcile cycle (observed `files=770` for ~166 live files). See `user-stories/stale-content-index-files-counter.md`.
- **Fix shape**: keep `idx.files` strictly append-only (file_id stability is depended on by `idx.files[fid]` lookups in callers/grep formatting and by serialized indexes), but now **tombstone the slot via `String::clear()`** at every removal site so `idx.files[fid]` of a removed file becomes `""`. Add `live_file_count()` as the **single source of truth** for user-visible counts: `ContentIndex` returns `path_to_id.len()` when present, falling back to `files.iter().filter(|s| !s.is_empty()).count()` for cold-loaded indexes; `DefinitionIndex` returns `path_to_id.len()`. Replace every reporting callsite. `build_watch_index_from` filters empty paths defensively so a legacy on-disk index loaded into the new code doesn't resurrect tombstones into `path_to_id`. **`CONTENT_INDEX_VERSION` / `DEFINITION_INDEX_VERSION` NOT bumped** — `IndexMeta.files` is informational, not consulted during index reconstruction; first save after fix overwrites the stale meta with the correct count.
- **Reviewer-caught regressions, fixed in same change** (commit-reviewer subagent, 2026-04-24): (a) `periodic_autosave` originally gated on `live_file_count() > 0` — that **skipped** checkpointing an index whose final file had just been removed, allowing the previous on-disk snapshot to resurrect on forced kill. Reverted gate to `!idx.files.is_empty()` (allocator-capacity semantic = "has this index ever held a file"). New regression test `test_periodic_autosave_checkpoints_post_removal_empty_index` pins the contract. (b) `estimate_content_index_memory` / `estimate_definition_index_memory` originally multiplied `live_files` by per-file bytes — but `String::clear()` keeps the heap capacity, so tombstoned slots still consume the original bytes. Switched `files_mb` math to `idx.files.len()` (allocator capacity, reflects actual heap residency); `fileCount` in the JSON output stays as `live_files` (user-visible count).
- **Tests**: `src/mcp/watcher_tests.rs` adds `live_file_count_matches_path_to_id_after_removal`, `live_file_count_falls_back_to_files_when_no_path_to_id`, `build_watch_index_skips_tombstoned_slots`, `content_index_meta_uses_live_count_after_removal`, `test_periodic_autosave_checkpoints_post_removal_empty_index`. `src/definitions/definitions_tests.rs` adds `def_live_file_count_matches_path_to_id_after_removal`, `def_live_file_count_falls_back_to_path_to_id`, `def_index_meta_uses_live_count_after_removal` (lang-csharp gated where applicable). `src/index_tests.rs` adds `estimate_content_index_memory_uses_live_count_with_tombstones`, `estimate_definition_index_memory_uses_live_count_with_tombstones`. **End-to-end** regression added in `e2e-test.ps1::T-INFO-NO-STALE-FILES-AFTER-REMOVAL`: two-session scenario (build with 3 files → save+exit → delete 1 file between sessions → restart with `--watch` → assert `xray_info` content `files=2` AND stderr proves the index was loaded from disk, not silently rebuilt from FS — the rebuild-fallback would have masked the bug). Two pre-existing tests had fixtures that relied on the buggy `files.len()` semantic (empty `path_to_id` + populated `files`) — fixed by populating `path_to_id` to match. Full `cargo test --bin xray --features lang-csharp,lang-typescript,lang-rust` 2181 passed; `cargo clippy --tests -- -D warnings` clean; `cargo check --workspace --no-default-features --locked` clean.


### Documentation/Bench (PERF-AUDIT-2026-04-24 follow-ups: FIX-7/8/9 — representativeness + clarity)

- **`bench_resolve_parent_substring` (benches/search_benchmarks.rs) renamed to `callers_resolve_substring_memo_shape` and clearly scoped.** PERF-AUDIT FIX-7: the bench's inner substring scan is `for k in idx2.index.keys() { if k.contains(cls) }` — a linear key walk, not the trigram-intersection path production's `collect_substring_file_ids` (`src/mcp/handlers/callers.rs` ~lines 1483/1495/1508) actually uses. As written, the bench correctly demonstrates the *memoisation* speed-up (the PERF-07 win) but does NOT measure real lookup latency. Renamed the criterion group and added a multi-paragraph doc comment that (a) calls out what the bench is measuring (memoisation shape) and (b) explicitly warns the numbers are an upper bound, with a TODO to add a separate naive-vs-trigram bench in a follow-up. **No code change** — measurement scope hygiene only.
- **`docs/architecture.md` trigram pipeline diagram clarified.** PERF-AUDIT FIX-8 / DOC-01: the mermaid edge label `sort + dedup posting lists` was ambiguous — read literally it suggested file-level work deduplication. Renamed to `sort + dedup token-idx lists` and added a paragraph explaining that the dedup removes duplicate token indices arising from sliding-window overlap within a single token (e.g. `"abcabc"` produces trigram `"abc"` twice via the sliding window). The dedup is correctness-of-posting-list (no duplicate token-idx entries), not file-level work-saving — each surviving token-idx still resolves to its full posting list downstream.
- **`scripts/bench-git-perf.ps1` PERF-04 + PERF-09 bench shapes corrected.** PERF-AUDIT FIX-9: (1) PERF-04 used `--format=%H` which measures hash-listing cost — production `top_authors` parses `%an|%ae` lines, so the prior bench under-reported real cold cost. Switched to `--format='%an|%ae'` and renamed the row. (2) PERF-09 measures `git blame --porcelain` subprocess cost only — the actual `parse_blame_porcelain` parser is in Rust and cannot be exercised from a PS harness. Renamed the row to `PERF-09 git blame --porcelain subprocess only (parser excluded)` with a comment explaining the bench is an upper bound on what xray could ever achieve for that file (parser cost is added on top, not subtracted). Smoke-tested both with `-Iterations 3` against a fresh tempdir repo.


### Fix (PERF-00 follow-up: bench-git-perf median + Iterations guard)


- **`scripts/bench-git-perf.ps1` `Measure-Cmd` now reports the classical median and rejects non-positive `Iterations`.** Two PERF-AUDIT-2026-04-24 review findings: (1) `$sorted[[int]($sorted.Count / 2)]` always picked the upper-middle element — for an even-N sample (e.g. 4 iterations) it returned `sorted[2]` (the 3rd value) instead of `(sorted[1] + sorted[2]) / 2`. This biased reported medians upward and made `-Iterations 4` (the obvious sweet-spot for fast smoke runs) silently produce a different statistic than `-Iterations 5`. (2) `-Iterations 0` was accepted, the for-loop ran zero times, `$sorted` was empty, and the median index lookup returned `$null` formatted as `0` — a meaningless measurement that could be mistaken for sub-millisecond performance. **Fix**: classical median (average of two middles for even N, single middle for odd N) + a `[ValidateRange(1, [int]::MaxValue)]` attribute on the `-Iterations` script parameter (rejects 0 / negative at param binding) + a defensive `if ($Iterations -lt 1) { throw }` inside `Measure-Cmd` for callers that import the function. Smoke-tested with `-Iterations 4` (real measurement) and `-Iterations 0` (rejected before any work). No production code change — measurement script only.


### Fix (PERF-02 follow-up: drop negative cache to enable self-healing)


- **`detect_main_branch_name` no longer caches `None` results.** PERF-02 originally cached `Some(None)` for paths where the probe found neither `main` nor `master`, intending to skip re-spawning git on a known-hopeless path. **Bug**: this permanently poisoned any path probed before its repo existed. A handler that runs `detect_main_branch_name` against an empty workspace, then the user `git init`-s the directory and creates a `main` branch, would forever return None until server restart — a real recovery scenario, not a corner case (LSP attach to an empty folder, then user opens a terminal and inits the repo). **Fix**: only insert into `branch_name_cache` when `resolved.is_some()`. Cost: a repeated probe of a still-bad path now spawns one `git for-each-ref` per request (≈5-20 ms on Windows) — paid only by the rare bad-path case; the common positive path remains zero-spawn on warm calls. Updated `branch_name_cache` field doc to spell out the new contract. **Tests in `src/mcp/handlers/git_handler_tests.rs`**: renamed `test_detect_main_branch_name_caches_negative_result` → `test_detect_main_branch_name_does_not_cache_negative_result` (asserts the bad path is **absent** from the cache map); new `test_detect_main_branch_name_self_heals_after_git_init` (tempdir, probes pre-init → None + no cache entry, runs `git init -b main` + commit, probes again → `Some("main")` — pre-fix this would have stayed None forever); rewrote `test_detect_main_branch_name_keys_by_repo_path` to use two real tempdir repos (the old test relied on negative caching of a fake path to get to count=2). Full bin suite 2170 tests + clippy `--all-targets -D warnings` clean.


### Fix (PERF-04 follow-up: deterministic tie-break + coverage gaps closed)


- **`top_authors` ranking is now fully deterministic on tied commit counts.** PERF-04 (commit `490b036`) changed the aggregation HashMap key from `format!("{} <{}>", name, email)` String to `(String, String)` tuple. The sort was `sort_by_key(|b| Reverse(b.count))` — stable but with no secondary key, so authors with equal commit counts came out in HashMap iteration order. Iteration order depends on the hash of the key type, so the key swap silently flipped tie ordering between callers (snapshot tests / paginated UIs / golden output). **Fix**: replace the single-key sort with a fully-specified comparator: `Reverse(count) → name asc → email asc`. Also closes the FIX-10 test-coverage gap from the same review: 3 new tempdir-based regression tests cover (a) tie-break ordering with two authors at 1 commit each (Alice before Bob), (b) same-name-different-email counted as 2 distinct authors with email-asc tie-break, (c) different-name-same-email counted as 2 distinct authors. Required new test helper `commit_as` because the existing `run_git` hardcodes `GIT_AUTHOR_*` env vars to a single test identity (incompatible with multi-author scenarios). Existing 3 PERF-04 tests pass unchanged. Full bin suite 2169 tests + clippy `--all-targets -D warnings` clean.


### Fix (PERF-03 follow-up: --first-parent for merge commits in get_commit_diff)


- **`get_commit_diff` now passes `--first-parent` to `git show` so merge commits emit a non-empty patch.** PERF-03 (commit `bcaf44f`) collapsed the parent-probe + diff sequence into a single `git show <hash> --format= --patch -- <file>`. For non-merge commits this is byte-identical to the legacy `git diff <hash>^..<hash>`, but for **merge commits** `git show` defaults to a *combined diff* that prunes paths uninteresting against AT LEAST ONE parent. A typical feature→main merge that takes the feature side produces an EMPTY patch under combined-diff (the merge result equals one parent's tree on every touched file), while `git diff <hash>^..<hash>` always followed first-parent and emitted the trunk-vs-merge diff. Net effect on `xray_git_history file=… includeDiff=true`: merge commits returned in the no-follow fallback path (deleted files, or any callsite that disables follow) silently dropped their patch text. Verified empirically with a temp repo (`merge --strategy-option=theirs` + manual resolution): default `git show` returned 0 lines, `git show --first-parent` matched `git diff HEAD^..HEAD` exactly. **Fix**: add `--first-parent` to the `git show` invocation. For non-merge commits the flag is a no-op (only one parent exists); for merges it restores the legacy single-parent diff. **Test**: new regression `test_get_commit_diff_merge_commit_uses_first_parent` builds a real tempdir repo with a manually-resolved merge (resolution distinct from both parents to bypass `git log` history simplification), grabs the merge SHA via `git rev-parse HEAD`, and calls `get_commit_diff` directly — asserting the patch contains both `-v2-main` and `+v2-merged`. Pre-fix this assertion would have triggered with an empty patch. Existing 3 PERF-03 tests pass unchanged. Full bin suite 2166 tests + clippy `--all-targets -D warnings` clean.


### Fix (PERF-08 follow-up: preserve mid-build watcher invalidation)


- **`ensure_file_index` no longer loses watcher signals that arrive while a build is in flight.** PERF-08 (commit `b551f2f`) cleared `file_index_dirty` *after* publishing the new index via an unconditional `store(false)` at the end of the build path. If a watcher set `dirty=true` *during* the in-flight build, the builder's tail `store(false)` overwrote that signal in the same AtomicBool slot — the next `xray_fast` caller observed `dirty=false, file_index=Some` and **skipped the rebuild**, serving the now-stale snapshot until the next watcher event after the build finished. **Fix**: swap `dirty=false` *before* running `build_fn` (not after). Mid-build watcher signals re-arm `dirty=true` and the next caller correctly rebuilds. Two RAII guards keep the invariant tight: `BuildSlotGuard` (already there) clears `building=false` on every exit, and the new `DirtyRestoreGuard` puts `dirty=true` back if the build does NOT complete successfully (early `?` return, panic), so a transient build error doesn't permanently lose the invalidation it would otherwise have re-triggered. **Tests** in `src/mcp/handlers/utils_tests.rs::ensure_file_index_tests`: `test_ensure_file_index_preserves_mid_build_dirty_signal` (build closure sets `dirty=true` mid-build → asserts dirty observable as true after first call AND second call rebuilds, total `build_count == 2`); `test_ensure_file_index_restores_dirty_on_build_error` (build returns `Err` → asserts `dirty` restored to its pre-build value via `DirtyRestoreGuard`, index still `None`). Existing 4 PERF-08 tests pass unchanged. Full bin suite 2165 tests + clippy `--all-targets -D warnings` clean.


### Fix (PERF-02 follow-up: explicit priority order for main-branch detection)


- **`probe_main_branch_name` no longer trusts `git for-each-ref` to emit refs in argument order.** PERF-02 (commit `b751f78`) collapsed the cold probe into one `git for-each-ref refs/heads/main refs/heads/master refs/remotes/origin/main refs/remotes/origin/master` call and `return`-ed on the **first** matching line, on the (false) assumption that git emits hits in the order the refs were listed. `for-each-ref` actually sorts its output by refname, so a repo with `refs/heads/master` + `refs/remotes/origin/main` (and no local `main`) emitted `master` *before* `origin/main` and `detect_main_branch_name` returned `"master"` — flipping `behindMain` / `aheadOfMain` in `handle_branch_status` onto the wrong upstream for that (common) layout. Legacy 4-probe semantics always preferred `main` (local-or-remote) over `master` (local-or-remote). **Fix**: enumerate which of the four candidates `for-each-ref` returned, then apply explicit priority `main → master`, restoring legacy semantics in one spawn instead of four. Misleading docstring (claimed arg-ordered output) corrected at the same time. **Test**: new regression `test_detect_main_branch_name_prefers_main_over_local_master` builds a real tempdir repo via `git init -b master` + `git update-ref refs/remotes/origin/main HEAD`, then asserts `detect_main_branch_name` returns `Some("main")` — pre-fix this test would have asserted `Some("master")` (verified by reproducing the git output manually before writing the fix). Existing 4 PERF-02 cache tests still pass; full bin suite 2163 tests + lib 105 tests + clippy `--all-targets -D warnings` clean.


### Performance (PERF-08: single-flight guard for xray_fast file-index rebuild)

- **`xray_fast` lazy file-index rebuild now serialises through a single-flight gate (`Mutex<bool> + Condvar`).** Pre-PERF-08 the handler did `if needs_rebuild { build_index(...); store(...); }` with no mutual exclusion. Under N concurrent `xray_fast` calls on a cold or watcher-invalidated context, every thread observed `needs_rebuild=true` (because the others hadn't finished writing yet) and **each one ran a full filesystem walk + ~8 MB allocation + on-disk save in parallel**. On a 100k-file repo with 4-8 concurrent LLM tool calls this multiplied cold-start cost by ~N (~5-15 s stall instead of one 2-5 s build), plus N redundant disk writes that each clobbered the previous result. **Fix**: extracted the rebuild into `mcp::handlers::utils::ensure_file_index(ctx, build_fn)` which takes a tiny mutex around state inspection only — exactly one thread owns the build slot and runs `build_fn` lock-free, while other waiters block on a `Condvar` and wake to re-check (returning immediately if the in-flight build succeeded, or taking over the slot if it failed). The expensive `build_index` call runs **outside** the mutex, so unrelated `xray_fast` requests against an already-built non-dirty index never touch the gate at all. **Reset semantics** (the explicit reason `tokio::sync::OnceCell` was rejected): the gate is a transient guard, not the index owner — after each build the `building` flag returns to `false` and the next watcher signal (`file_index_dirty=true`) re-triggers exactly one rebuild with the same single-flight guarantee. **Panic safety**: the build slot is held via a `BuildSlotGuard` RAII type whose `Drop` clears `building=false` and `notify_all`s waiters even on unwind, so a panic inside `build_index` cannot strand waiters forever — they wake, see `file_index` still `None`, and one of them takes over. **Tests** in `src/mcp/handlers/utils_tests.rs::ensure_file_index_tests`: (1) `test_ensure_file_index_single_flight_cold_start_16_threads` — 16 threads barrier-synced into a brand-new `HandlerContext` with a 50 ms build closure; asserts `build_count == 1`, `file_index.is_some()`, `dirty == false`. (2) `test_ensure_file_index_single_flight_after_dirty_signal` — cold race + watcher invalidation + second 16-thread race; asserts total build count == 2 (1 cold + 1 rebuild), proving reset semantics. (3) `test_ensure_file_index_recovers_after_builder_panic` — first call panics inside the build closure, caught via `catch_unwind`; asserts gate is released (`building == false`), index is still `None`, and a second call succeeds (proving the RAII guard prevented permanent deadlock). (4) `test_ensure_file_index_skips_build_when_fresh` — with a pre-populated non-dirty index, the build closure must NOT run (defensive fast-path guard). All 4 pass; full suite 2162 binary tests + 105 lib tests + 1 doctest zero regressions; clippy `--all-targets -D warnings` clean. Wiring: new field `HandlerContext.file_index_build_gate: Arc<utils::FileIndexBuildGate>` plumbed through all 3 construction sites (`Default` impl in `src/mcp/handlers/mod.rs`, production init in `src/cli/serve.rs`, test init in `src/mcp/handlers/handlers_tests.rs`).


### Performance (PERF-05: ASCII fast-path for generate_trigrams)

- **`generate_trigrams` skips the intermediate `Vec<char>` allocation for ASCII tokens.** The vast majority of tokens fed into the trigram index are ASCII identifiers (code symbols, log lines, English text). Pre-PERF-05 every call paid for `chars().collect::<Vec<char>>()` (a heap `Vec` of 4-byte `char` per code unit, e.g. 56 bytes for a 14-char identifier like `HandlerContext`) plus a per-window `iter().collect::<String>()` (heap `String` per trigram). The `Vec<char>` step is pure overhead for ASCII because each byte == one char by definition. **Fix**: front-load `if token.is_ascii() { … }` and slide directly over `token.as_bytes().windows(3)`, with `std::str::from_utf8(w).unwrap().to_string()` per trigram (the validation walk on 3 bytes is negligible vs. the heap allocation that follows it; staying with safe code rather than `from_utf8_unchecked` to avoid an `unsafe` block for marginal gain). Non-ASCII tokens (Cyrillic, CJK, emoji) keep the original char-based path verbatim — code-unit windows would split multi-byte UTF-8 sequences mid-codepoint, so the slow path is mandatory there. **Tests**: `test_generate_trigrams_ascii_fast_path_parity` (in `src/lib_tests.rs`) builds the expected trigram list manually for an ASCII identifier and asserts byte-for-byte equality with `generate_trigrams("HandlerContext")` — including order, which the index relies on. The same test then runs `generate_trigrams("abПривет")` (mixed ASCII + Cyrillic, must take the slow path) and asserts (a) result length matches the char-count formula `chars-2`, (b) first two trigrams are `"abП"` and `"bПр"` (proves char-aligned, not byte-aligned), (c) every trigram is exactly 3 codepoints (would fail if the fast-path mistakenly fired on multi-byte input). Existing 12 trigram tests + Greek `αβγδ` test + 2158 binary tests + 105 lib tests all pass unchanged. Clippy clean. The `bench_generate_trigrams` group from PERF-00 (`benches/search_benchmarks.rs`) is the perf measurement instrument — run before/after to quantify the speedup on `ascii_short_17`, `ascii_medium_45`, `ascii_long_120`, `vocab_18k_tokens` (ASCII paths) and confirm `cyrillic_18chars` / `cjk_7chars` (Unicode paths) are unchanged.


### Performance (PERF-04: top_authors tuple key)

- **`top_authors` author-aggregation map keyed on `(String, String)` instead of a `format!`-built display string.** Pre-PERF-04 each commit in the input stream paid a `format!("{} <{}>", commit.author_name, commit.author_email)` String allocation just to build a HashMap key — but the formatted display string was never used after the lookup (it was only consumed by `entry(key)`, then `InternalStats.name` / `.email` carried the unformatted parts forward). On a 50k-commit / 50-author repo (the realistic upper bound under the 50000 `--max-count` cap) that's ~49,950 redundant String allocations + format calls per `top_authors` invocation, all wasted work. **Fix**: switch the HashMap key to the tuple `(commit.author_name.clone(), commit.author_email.clone())` — same uniqueness semantics (both fields disambiguate authors) but no format step, and the display string never needs to exist. `InternalStats` already stored `name` and `email` as separate fields so no information is lost. **Tests**: zero new assertions needed — the existing `top_authors` test triplet (`test_top_authors_returns_ranked`, `test_top_authors_with_filter`, `test_top_authors_with_path`) already asserts post-aggregation correctness (count, ranking, fields), and they all pass unchanged. Clippy clean.


### Performance (PERF-03: get_commit_diff via git show)

- **`get_commit_diff` collapses parent-probe + diff into a single `git show` spawn (and stops hard-coding the magic empty-tree SHA).** Pre-PERF-03 each per-commit patch fetch on `xray_git_history file=… includeDiff=true` cost two git spawns: (1) `git rev-parse --verify <hash>^` to detect whether the commit had a parent, then (2) either `git diff <hash>^..<hash>` (normal) or `git diff 4b825dc6…<empty-tree>… <hash>` (initial commit). On 200-commit history fetches that's 400 spawns ≈ 1–4 s wasted on Windows process-creation. Worse, the empty-tree SHA `4b825dc642cb6eb9a060e54bf899d69f7cb0cb10` is **not always present** in a clone — it only resolves when the empty tree object is reachable from a ref, so freshly-init'd repos with a single initial commit could fail with `bad object 4b825dc6…` even on perfectly valid input (verified by reproducing on the xray repo before the fix). **Fix**: replace the whole branch with `git show <hash> --format= --patch -- <file>`, which (a) handles the no-parent case natively (diff against `/dev/null`, no parent required, no magic SHA), (b) collapses parent-probe + diff into one spawn, (c) produces patch-section output that is **byte-identical** to `git diff <hash>^..<hash>` for non-initial commits — verified pre-merge by walking real history on the xray repo (length + content matched on 3 sample commits, see `bench-git-perf.ps1` for the harness). Truncation at `MAX_PATCH_LINES` is preserved verbatim. **Tests** in `src/git/git_tests.rs`: `test_file_history_with_diff_includes_initial_commit_patch` builds a tempdir repo with exactly one commit and asserts the returned patch contains `new file mode` + `--- /dev/null` (proves git show handled the no-parent case without the empty-tree SHA — pre-PERF-03 code path could fail here in some repo states); `test_file_history_with_diff_normal_commit_patch_shape` builds a 2-commit tempdir repo and asserts the v2 commit's patch contains `-v1` + `+v2` and does NOT contain `new file mode` (regression guard against any future refactor that accidentally emits new-file headers for normal modifications). Existing `test_file_history_with_diff` still passes. Full git module suite (221 tests) zero regressions, clippy clean.


### Performance (PERF-02: cached + collapsed main-branch detection)

- **`xray_branch_status` no longer pays 4 sequential `git rev-parse` per request — combined into one `git for-each-ref` and the result is cached per repo path.** `detect_main_branch_name` previously spawned up to 4 sequential `git rev-parse --verify` invocations (`main`, `refs/remotes/origin/main`, `master`, `refs/remotes/origin/master`) on every `xray_branch_status` call — ~5–20 ms per spawn on Windows process-creation = ~20–80 ms wasted per request, and the answer is invariant for the lifetime of the repo. **Fix**: (a) collapse the cold probe into a single `git for-each-ref --format=%(refname:short) refs/heads/main refs/heads/master refs/remotes/origin/main refs/remotes/origin/master` call (one spawn instead of up to four; legacy 4-probe sequence kept as a fallback if `for-each-ref` ever fails for any reason — very old git, hardened sandbox — so resolution behaviour is byte-identical to pre-PERF-02); (b) cache the result on `HandlerContext.branch_name_cache: Arc<RwLock<HashMap<String, Option<String>>>>` keyed by the raw repo string the caller passed (no canonicalisation — that would itself be a syscall on Windows). Negative results (`Some(None)`) are cached too so a known-hopeless path doesn't keep re-spawning git on every request. **Invalidation contract**: keyed by repo path, so workspace switches naturally miss-then-repopulate. Known limitation documented on the cache field: a long-running session that does `git branch -d main` after the cache populated will still report `mainBranch=\"main\"` until the server restarts — acceptable trade-off because the destructive rename is a manual one-shot action and the previous behaviour was 4× spawn cost indefinitely. **Tests** in `src/mcp/handlers/git_handler_tests.rs`: `test_detect_main_branch_name_populates_cache_on_first_call` (pins single-entry cache state after first call), `test_detect_main_branch_name_returns_cached_value_without_reprobe` (fakes a `\"trunk\"` cache entry and asserts the function returns it instead of probing — guards against a future refactor silently bypassing the cache lookup), `test_detect_main_branch_name_caches_negative_result` (asserts bad-repo `None` is stored as `Some(None)` so warm-path lookups short-circuit), `test_detect_main_branch_name_keys_by_repo_path` (per-repo isolation pin = workspace-switch invalidation contract). Existing 6 `branch_status` integration tests + full 2156-test unit suite zero regressions.


### Documentation (DOC-01: trigram rebuild locking discipline)

- **`docs/architecture.md` — trigram lazy-rebuild section now matches the actual `ensure_trigram_index` implementation.** Pre-edit the doc claimed "rebuilt from scratch (~200ms)" with no mention of the locking strategy, which made it look like the rebuild blocks all readers under a write-lock for the duration. The current code (`src/mcp/handlers/grep.rs::ensure_trigram_index`, landed earlier this year) builds the new `TrigramIndex` under the **read** lock (concurrent `xray_grep` / `xray_callers` queries continue without contention), then takes the write-lock only to swap the pointer and flip the dirty flag (microseconds), with a double-checked `trigram_dirty` re-test inside the write critical section to drop duplicate work if two readers raced into rebuild. Updated the "Watcher Integration (Lazy Rebuild)" subsection to spell this out, added a small ASCII diagram of the read-lock / write-lock / read-lock sequence, and updated the "Lazy / On-Demand Rebuild" table row so it no longer carries the misleading "~200ms" absolute. The rebuild itself is still the dominant cost of the request that triggers it; what changed (and what the doc now reflects) is that other readers are no longer stalled by it. No code change.


### Performance (PERF-AUDIT-2026-04-24 baseline harness)

- **PERF-00 — extend benchmarks for the perf-audit story (no production code change).** Added four micro-bench groups in `benches/search_benchmarks.rs` covering the hot paths targeted by the PERF-AUDIT-2026-04-24 story: `generate_trigrams` (PERF-05, ASCII fast-path candidate + Cyrillic/CJK regression guards + 18k-vocab build), `regex_compile` (PERF-01, per-request `Regex::new` cost across the TV/PH/LR sites vs cached match-only reference), `top_authors_aggregation` (PERF-04, `format!` per-commit key vs tuple key over 50k synthetic commits), and `callers_resolve_substring` (PERF-07, naïve per-node lookup + substring scan vs memoised resolution over 100 simulated tree nodes). Spawn-bound git paths (PERF-02 `detect_main_branch_name`, PERF-03 `get_commit_diff`, PERF-09 `parse_blame_porcelain`, PERF-04 raw `git log` cost) are deliberately measured outside criterion via the new `scripts/bench-git-perf.ps1` harness — criterion + `git` subprocess produces high-variance numbers and bakes in repo-state coupling we don't want in the harness. `docs/benchmarks.md` gains a "PERF-AUDIT-2026-04-24 baselines" section documenting how to capture and diff against the `pre-perf-audit` baseline plus a bench-to-task mapping. End-to-end MCP handler latency is intentionally out of scope (would require a `bench-internals` feature flag exposing `HandlerContext` — deferred to a follow-up so this PR stays additive and zero-API-surface).


### Bug Fixes (advisory + edit correctness ripple-grep 2026-04-24)

Cross-review follow-ups to the `three-correctness-followups` and `hardening` bundles below — each item is a sibling/nested case the original fix did not enumerate, caught by re-walking the contract surfaces (predicates, hint strings, line-count semantics, error-priority order). All four ship in one commit because they touch the same two files (`advisory_hints.rs`, `edit.rs`) and share the same root cause: narrow-spec trap (the original story described one shape of the bug; the same predicate can be reached through one more path).

- **`xray_callers` `interface_vias_caveat` — no longer merges interface facts across unrelated same-short-name concrete types** (closes Problem 1 of `user-stories/xray-advisory-hints-namespace-collision-and-yml-gap.md`). Pre-fix, `interface_vias_caveat(class=Foo, …)` resolved `class` through `name_index.get("foo")` and aggregated `base_types` across **every** matching `Class | Struct | Record` entry — so a codebase with `A.Foo : IFoo` and `B.Foo : IBar` got a hint claiming the targeted `Foo` "implements interface(s): `IFoo`, `IBar`" and recommending `class=IFoo` (which may belong to the OTHER `Foo`). That presented merged facts as if they apply to the selected class. **Fix**: collect the matching concrete defs first; the single-match path keeps the original wording verbatim; the N>1 path switches to ambiguity-aware wording that (a) explicitly announces "{N} types named `Foo` exist", (b) lists each candidate as `Parent.Name (file)` so the caller can disambiguate by inspection, (c) reports the *union* of interfaces with an explicit "some may not apply to the type you targeted" caveat, (d) drops the concrete `class={Iface}` recipe (the suggested interface might belong to a different `Foo` than the user targeted). N>1 with no interfaces returns `None` (nothing useful to suggest). **Tests** in `src/mcp/handlers/advisory_hints.rs`: `interface_vias_emits_ambiguity_notice_for_duplicate_short_name` (two `Foo` in different namespaces → hint contains "2 types named `Foo`", lists both `Ns.A.Foo (a/Foo.cs)` / `Ns.B.Foo (b/Foo.cs)`, surfaces `IFoo` + `IBar` as union, contains "some may not apply", does NOT contain `class=IFoo` / `class=IBar`), `interface_vias_returns_none_when_ambiguous_and_no_interfaces` (N>1 + zero interfaces → no hint). New test helper `build_index_with_parents` (with `DefSpec` type alias to satisfy `clippy::type_complexity`) populates `parent` and per-def `file_id` so the `Parent.Name (file)` candidate strings can be asserted.

- **`value_source_hint` — suggested grep extension list now includes `yml`** (closes Problem 2 of the same story). The hint emits `xray_grep terms='…' ext='xml,json,config,yaml,manifestxml'` as a ready-to-paste command. Helm charts, GitLab CI, GitHub Actions workflows, k8s manifests, Azure Pipelines, and Ansible playbooks all use `.yml` (NOT `.yaml`) routinely — so the omission caused silent false negatives in exactly the scenario the hint exists to help with. **Fix**: one-line change to `ext='xml,json,config,yaml,yml,manifestxml'`. The existing `value_source_hint_fires_for_property_with_attribute_literal` test was updated to pin the new ext list (`ext='xml,json,config,yaml,yml,manifestxml'`) with a comment noting why `yml` is mandatory.

- **`xray_edit` Mode A — blank-line-only files no longer have a phantom addressable second line; line-count semantics now agree with `count_lines()` across all files** (closes `user-stories/xray-edit-blank-line-only-file-line-count-drift.md`). The 2026-04-23 hardening bundle added a carve-out for the empty-file case (`if lines == [""] { 0 } else { lines.len() }`) but left the adjacent blank-line-only case (`"\n"` → `["", ""]`, len 2) reporting `originalLineCount: 1` while Mode A range validation saw 2 addressable lines — REPLACE 1..2 / DELETE 2 silently succeeded against a phantom slot. The same off-by-one applied to every file ending in `\n` (e.g. `"a\n"` → `["a", ""]`, len 2 → Mode A allowed REPLACE on phantom line 2, while `count_lines` and the response said "1 line"). The earlier carve-out closed only the `""` corner; this generalization closes the whole class. **Fix**: replace `let line_count = if lines == [""] { 0 } else { lines.len() }` with `let line_count = if lines.last() == Some(&"") { lines.len().saturating_sub(1) } else { lines.len() }` — same rule as `count_lines()` (drop trailing-empty sentinel from `split('\n')`). INSERT mode (`startLine: 1, endLine: 0`) is unaffected and remains the canonical write-into-empty path. **Test update**: `test_mode_a_insert_at_end_of_file` previously documented the OLD off-by-one explicitly (passed `startLine: 4, endLine: 3` against `"line1\nline2\n"` because `split('\n')` had 3 elements); rewritten to use the human-aligned coordinates (`startLine: 3, endLine: 2`) with a comment explaining why the phantom slot is gone. **New tests** in `src/mcp/handlers/edit_tests.rs`: `test_blank_line_only_file_lf_treated_as_one_line` (`"\n"`: REPLACE 1..2 errors with "out of range"), `test_blank_line_only_file_crlf_treated_as_one_line` (`"\r\n"`: same), `test_blank_line_only_file_round_trip_line_counts_agree` (`expectedLineCount: 1` + REPLACE 1..1 succeeds — addresses the only legitimate addressable line).

- **`xray_edit` — out-of-range `occurrence` now reports the canonical "found only N time(s)" diagnostic BEFORE `expectedContext` validation runs** (closes `user-stories/xray-edit-expected-context-masks-occurrence-out-of-range.md`). Pre-fix `apply_literal_replace` clamped `target_idx` to 0 for out-of-range `occurrence` "so the context check doesn't panic before the canonical error fires below" (per the inline comment) — but then immediately ran `check_expected_context(positions[0], …)`. If the supplied context disagreed with the *first* match's surroundings, the user got `Expected context …` for a match they never targeted, masking the more fundamental "you targeted occurrence 99 but only 2 matches exist" error. Code contradicted its own comment. **Fix**: hoist the `if edit.occurrence > count → Err("Occurrence N requested …")` check out of the per-mode (flex_re vs. literal) match arms and place it BEFORE the `expectedContext` block. Both the flex-regex and the literal branches now share the same single guard, and the inline `target_idx` calc inside the context block becomes infallible (`if occurrence == 0 { 0 } else { occurrence - 1 }` — out-of-range cannot reach here). **Test** in `src/mcp/handlers/edit_tests.rs::test_occurrence_out_of_range_reported_before_expected_context_mismatch` (file with 2 `Foo` matches, `occurrence: 99 + expectedContext: "context that does not exist anywhere"` → asserts the response contains `Occurrence 99 requested` AND `found only 2 time(s)` AND does NOT contain `Expected context`, file unchanged on disk).


### Bug Fixes (three-correctness-followups bundle 2026-04-24)

- **`xray_git_activity` includeDeleted CLI — `summary.totalEntries` matches the filtered `activity[].commitCount` sum, not the unfiltered baseline** (closes follow-up `docs/user-stories/todo_approved_2026-04-24_git-activity-includeDeleted-cli-summary-count-mismatch.md`). Pre-fix, `handle_git_activity` derived `total_entries` from the in-memory `file_map: HashMap<PathBuf, Vec<...>>` BEFORE the deleted-files filter ran, but `files_array` (what the response actually returns) was filtered down to deleted paths only when `includeDeleted=true`. Result: a CLI-path call with `includeDeleted=true` over a repo with 5 commits across 5 files (3 deleted) returned `activity[].length == 3`, the per-file `commitCount` summed to 3, but `summary.totalEntries == 5` — visibly inconsistent and indistinguishable from a true "5 commits" answer downstream. Cache-path callers were unaffected because `pruned_total_commits` is recomputed from the post-filter set after pruning. **Fix**: compute `total_entries` from `files_array.iter().map(|f| f["commitCount"].as_u64().unwrap_or(0) as usize).sum()` so CLI and cache paths agree. **Test** in `src/mcp/handlers/handlers_tests_git.rs::test_git_activity_cli_include_deleted_total_entries_matches_filtered_activity` builds a real tempdir repo with 1 surviving file (2 commits, in HEAD) + 1 deleted file (3 commits), forces the CLI path via `noCache=true` + `make_empty_ctx()`, baselines the unfiltered activity at 2 files / 5 entries, then asserts the `includeDeleted=true` response has exactly 1 file in `activity` AND `summary.totalEntries == 3` (the filtered legacy commit count, not 5).

- **`xray_grep dir=<file>` auto-convert — uses exact-basename match, not substring (no more sibling leak)** (closes follow-up `docs/user-stories/todo_approved_2026-04-24_grep-dir-file-autoconvert-substring-sibling-leak.md`). Pre-fix, when a caller passed `dir=path/to/Service.cs` (a single file), `parse_grep_args` auto-converted to `dir=path/to + file=Service.cs` via `dirAutoConverted`, but `passes_file_filters` interpreted `file=Service.cs` as a substring against the full path AND basename — so any sibling matching the substring (`MyService.cs`, `OldService.cs`, …) was returned alongside the user's intended single file. Callers shaping a query as "search inside this one file" got a wider scope than they specified, with no warning. The substring semantics are intentional for explicit `file=` queries (comma-OR + partial matches); the auto-converted case is the only path where the caller's intent is unambiguously "this exact file". **Fix**: `GrepSearchParams` and `ParsedGrepArgs` gain a `file_filter_exact: bool`. `parse_grep_args` sets it to `true` ONLY in the auto-convert branch (`file_filter.is_none() && !filename.is_empty()` after splitting `dir`). `passes_file_filters` branches on the flag: exact mode requires `basename_lower == file_sub.to_lowercase()`; substring mode preserves the original comma-OR behavior against full path + basename. The `dirAutoConverted` advisory note is still emitted so callers see the rewrite happened. **Tests** in `src/mcp/handlers/handlers_tests_grep.rs`: `test_grep_dir_as_file_auto_convert_uses_exact_basename_not_substring_siblings` (3 .cs files all containing the marker, `dir=tmp/Service.cs` returns exactly 1 match, `dirAutoConverted` note still present), `test_grep_explicit_file_filter_keeps_substring_semantics` (`file='Service'` against the same fixture returns all 3 — substring back-compat guard, `dirAutoConverted` not set).

- **`xray_callers impactAnalysis` — bounded-collection truncation/starvation contract pinned by tests** (closes follow-up `docs/user-stories/todo_approved_2026-04-24_bounded-impact-analysis-test-starvation-and-truncation-contract.md`). The bounded-collection cap (`max_callers_per_level * 20`, capped at 5000) guards against latency blow-up on popular method tokens, but it can silently starve test callers that appear LATER in posting order than the cap allows. No test pinned this contract before, so a future refactor could (a) drop the `impact_analysis_truncated` flag without breaking any test — turning every "no tests found" answer into a definitive false-negative — or (b) accidentally "fix" the starvation case without updating the documented degraded behavior. Pure test additions, no production code change. **Tests** in `src/mcp/handlers/callers_tests.rs` (helper `build_impact_starvation_fixture` builds 50 prod callers + 5 test callers with xUnit `[Fact]` attributes so `is_test_method` recognises them, postings ordered prod-then-test, `method_calls` populated so `verify_call_site_target` accepts them under a `class=` filter): `test_impact_analysis_cap_sets_truncation_flag_when_collection_capped` (cap=40, asserts `impact_analysis_truncated == true`), `test_impact_analysis_bounded_collection_starves_late_test_callers` (degraded path: with cap filled by prod callers, `tests_found.is_empty()` AND truncation flag set — if this assertion later FAILS because tests surface, a fairness fix landed and the test must be updated to assert the new contract), `test_impact_analysis_with_class_filter_avoids_starvation` (recommended path: class= filter narrows via `parent_file_ids` BEFORE the cap, all 5 test callers visible AND truncation flag clear). The actual fairness fix (separate test-caller budget or second pass over remaining postings) is intentionally out of scope of this story and tracked separately.




### Bug Fixes (edit-correctness bundle 2026-04-24)

- **`xray_edit` — `expectedContext` validates the *targeted* `occurrence`, not always the first match** (closes follow-up `docs/user-stories/todo_approved_2026-04-24_flex-expected-context-occurrence-safety-gap.md`). Pre-fix, `apply_literal_replace` ran `check_expected_context(result, search_result.positions[0], first_len, ctx_text)` unconditionally — even when the user explicitly passed `occurrence: 2` to target the second match with disambiguating context. Two failure modes: (a) caller's intended replacement at occurrence N would be REJECTED by the gate failing on occurrence 1's surroundings (false-negative, "expected context not found" with the wrong line number); (b) symmetric false-positive — caller targeting `occurrence: 2` with WRONG context (matching occurrence 1) would silently PASS the gate and replace the second match anyway, since the gate never looked at the targeted match. **Fix**: derive `target_idx` from `edit.occurrence` (`0 → 0` for replace-all preserves historical first-match contract; `n → n-1` for 1-indexed nth-match; out-of-range clamps to 0 so the canonical "found only N time(s)" error fires below). Use `flex_match_lens[target_idx]` when present, otherwise `match_len`. **Tests** in `src/mcp/handlers/edit_tests.rs`: `test_expected_context_validates_targeted_occurrence_not_first` (occurrence 2 + 2nd-match context succeeds, only 2nd `Foo` replaced), `test_expected_context_rejects_targeted_occurrence_with_wrong_context` (occurrence 2 + 1st-match context rejected, file unchanged), `test_expected_context_occurrence_zero_replace_all_uses_first_match_context` (back-compat guard for replace-all). Test bodies use >5 lines between the two matches because `check_expected_context` searches a ±5-line window — same-window matches can't be disambiguated and aren't the bug being fixed.

- **`xray_edit` multi-file — per-file `contentIndexUpdated` mirrors actual batch outcome instead of "always true"** (closes follow-up `docs/user-stories/todo_approved_2026-04-24_sync-reindex-multifile-poisoned-lock-response-integrity.md`). Pre-fix, `handle_multi_file_edit`'s response-build loop set `file_result["contentIndexUpdated"] = json!(true)` UNCONDITIONALLY for every non-skipped file. When `reindex_paths_sync` returned `content_lock_poisoned = true` and `content_updated = 0`, the batch-level `summary.reindexWarning` correctly told the caller "the index lock was poisoned, FS watcher will reconcile within 500 ms" — but the per-file `contentIndexUpdated: true` told the opposite. Caller-side staleness checks (e.g. an immediate follow-up `xray_grep` looking for the just-edited symbol) trust per-file telemetry over batch warnings, so the warning was effectively dead. The single-file path already derives this from `stats.content_updated > 0` — multi-file diverged. **Fix**: mirror the single-file derivation: `contentIndexUpdated = batch_stats.as_ref().is_some_and(|s| s.content_updated > 0)`. `defIndexUpdated` and `fileListInvalidated` were already correctly derived. **Tests** in `src/mcp/handlers/edit_tests.rs`: `test_sync_reindex_multi_file_poisoned_content_lock_reports_false` (poisons the content lock via `panic!()` inside a write guard — same recipe as `watcher_tests.rs::test_process_batch_returns_false_on_poisoned_content_lock` — then asserts every per-file `contentIndexUpdated: false` AND `summary.reindexWarning` present), `test_sync_reindex_multi_file_dry_run_omits_index_telemetry` (regression guard: `dryRun: true` must NOT emit `contentIndexUpdated`/`defIndexUpdated`/`fileListInvalidated` at all). All 2129 unit tests + 102 integration tests pass; `cargo clippy --all-targets -- -D warnings` clean.


### Bug Fixes (boundary-and-line-regex-followups bundle 2026-04-24)

- **`docs/e2e/git-tests.md` — fix stale `tools/list` count in T-GIT-08** (closes follow-up `docs/user-stories/todo_approved_2026-04-24_docs-tool-count-cleanup-missed-git-tests.md`). The previous `xray serve --git` removal pass updated the unified-startup tool-count assertion in the main e2e doc but missed the dedicated git-tests doc, which still asserted "16 tools" (the pre-merge total) for the `--definitions`-less smoke test. Test author re-running this section against the merged binary would see a "15 != 16" diff and waste cycles re-checking the binary instead of the doc. Pure docs change; corrected to "15 tools including 6 git tools" to match the actual `tools/list` payload.

- **`xray_fast` — relative `..` boundary tests for `dir=` parameter** (closes follow-up `docs/user-stories/todo_approved_2026-04-24_fast-outside-dir-boundary-edge-cases.md`). The MAJOR-14 boundary check has a single regression test (`test_xray_fast_rejects_outside_server_dir`) covering only the absolute-outside-path shape. Adds 4 sibling tests guarding the relative-path attack surface: `test_xray_fast_rejects_relative_parent_escape` (`dir: "..\\.."` resolved against server_dir, lands outside), `test_xray_fast_rejects_normalized_outside_equivalent` (`<workspace>/sub/../../outside-xyz` — textually rooted at workspace but logically escapes), `test_xray_fast_in_workspace_relative_subdir_still_accepted` (regression guard: in-workspace relative subdir with nonexistent leaf must NOT be rejected as outside), and `test_xray_fast_relative_dotdot_resolving_inside_accepted` (`<workspace>/sub/..` resolves back to workspace, must be accepted). Pure test additions, exercising the new logical-traversal branch of `is_path_within` (see story 5 below).

- **`is_path_within` — accept in-workspace `..` paths whose leaf does not exist** (closes pt.2 of `docs/user-stories/todo_approved_2026-04-24_logical-first-empty-root-and-dotdot-nonexistent-paths.md`; pt.1 was already shipped as LIB-013 fail-closed). Pre-fix, equivalent in-workspace paths produced different verdicts only because of how they were written: `nonexistent/dir` was accepted via the no-traversal logical branch, but `src/../nonexistent/dir` was rejected — the `has_traversal=true` flag forced the canonical-fallback branch, which fails on the missing leaf. Added new helper `resolve_dotdot_logical(path, root)` that performs purely textual `..` resolution against the root (joins with root if relative, walks `Components`, pops on `ParentDir`, returns `None` when `..` would pop past the root prefix). The `has_traversal` branch now logical-resolves first and re-checks `inside`; only falls through to canonicalize when the resolution yields a path that's still NOT textually inside root (where canonicalize is needed for symlink-aware verdicts). Genuine escapes (`../outside`, `<root>/../outside`, `<root>/sub/../../outside`) are still rejected — `resolve_dotdot_logical` returns `None` (pop past root) or a path outside `root` (fails `inside`). Symlink-escape risk is no worse than the pre-existing no-traversal logical branch, which already trusts textual containment for `WalkBuilder` parity. 2 new lib tests in `src/lib_tests.rs`: `test_is_path_within_relative_dotdot_resolving_inside_accepted`, `test_is_path_within_relative_dotdot_escape_still_rejected`. The empty-root pt.1 was independently shipped earlier (LIB-013) — its test `test_lib013_is_path_within_empty_root_refuses` is unchanged.

- **`xray_grep` — `linePatterns` array for literal-comma-safe lineRegex patterns** (closes follow-up `docs/user-stories/todo_approved_2026-04-24_line-regex-literal-comma-separator-gap.md`). The `lineRegex=true` mode unconditionally splits `terms` on `,` to support multi-pattern OR/AND, which makes literal `,` inside a single pattern impossible to express: `terms="^ERROR,WARN:"` becomes two regexes `^ERROR` + `WARN:` instead of one match for `^ERROR,WARN: ...` log-prefix lines, and CSV-shape regexes like `^[^,]+,[^,]+$` fragment into nonsense. Added new optional schema field `linePatterns: array of strings`: each entry is taken verbatim (no comma-split, no trim, regex-significant whitespace preserved), and is only consumed by the `lineRegex=true` mode. Mutually exclusive with `terms` (passing both → error with hint that names the precise difference: `,` separator vs literal). Requires `lineRegex=true` (passing `linePatterns` without it → eager error so a typo doesn't silently fall through to substring/regex modes that ignore the array). The legacy `terms.split(',')` path is preserved for back-compat. `handle_line_regex_search` signature changed from `terms_str: &str` to `patterns: Vec<String>` — the caller (`handle_xray_grep`) chooses the source. Schema description for `lineRegex` updated to point at `linePatterns` for literal-comma cases. `KNOWN_GREP_PARAMS` is auto-discovered from the schema, so no separate validator update is needed. 6 new tests in `src/mcp/handlers/handlers_tests_line_regex.rs`: `line_patterns_literal_comma_in_log_prefix`, `line_patterns_csv_two_columns_regex`, `line_patterns_multiple_patterns_or_semantics`, `line_patterns_and_terms_mutually_exclusive`, `line_patterns_requires_line_regex_true`, `line_patterns_terms_comma_split_back_compat`. All 2134 unit tests + 104 line-regex tests pass; `cargo clippy --all-targets -- -D warnings` clean.



### Bug Fixes (diagnostic-tests bundle 2026-04-24)

- **`xray_edit` — reject wrong-type values for canonical top-level params with concrete error messages** (closes follow-up `docs/user-stories/todo_approved_2026-04-24_edit-top-level-param-type-and-operations-path-hints.md`). The `handle_xray_edit` shape gate already had `check_unknown_top_level_params` (alias hints + Levenshtein nearest-match), but the canonical params themselves were parsed via `args.get("key").and_then(|v| v.as_str() / .as_bool() / .as_u64())` — so a caller passing the right key with the wrong JSON type (`path: 123`, `paths: "a.txt"`, `regex: "true"`, `dryRun: 1`, `expectedLineCount: "10"`, `operations: { ... }`) silently fell through to None / default-false and surfaced misleading downstream errors (`"Missing required parameter: 'path'"`, `"Specify 'operations' or 'edits'"`, count mismatch with stale literal). New helper `check_top_level_param_types` runs immediately after the unknown-key check (so a typo'd key still gets the alias hint, not a generic type error) and validates each canonical key against its expected JSON shape, including per-element type-check for `paths[]` items. Error format mirrors the Mode B `expect_*_field` diagnostics: `"Parameter 'path' must be a string, got number."` / `"Parameter 'paths[1]' must be a string, got number."`. Also adds a symmetric `test_missing_path_detects_nested_path_in_operations` test — the existing `missing_path_error_message` already detected nested-`path` inside `operations[]` via `KNOWN_EDIT_OBJECT_FIELDS` (which covers Mode A `startLine`/`endLine`/`content`), but only the `_in_edits` variant had test coverage. 8 new unit tests in `src/mcp/handlers/edit_tests.rs`. All 2124 unit tests + 102 line-regex tests pass; `cargo clippy --all-targets -- -D warnings` clean.

- **`xray_grep` — fill missing tie-break / line-level pruning regression tests** (closes follow-ups `docs/user-stories/todo_approved_2026-04-24_phrase-tier-a-parallel-order-and-concurrency-guards.md` and `..._phrase-tier-b-pruning-and-tiebreak-test-gaps.md`). The deterministic tie-break (`b.lines.len().cmp(&a.lines.len()).then_with(|| a.file_path.cmp(&b.file_path))`) ships in all three handlers (`handle_phrase_search`, `handle_multi_phrase_search`, `handle_line_regex_search`) since the Tier-B perf work, but only the single-phrase variant had a regression test — the multi-phrase and lineRegex paths could silently regress if a refactor dropped the secondary key. Tier-B line-level posting intersection (`intersect_sorted_unique`) was unit-tested in isolation but no test exercised the full handler path that proves files with phrase tokens on DIFFERENT lines are pruned out. 3 new tests in `src/mcp/handlers/handlers_tests_grep.rs`: `test_xray_grep_multi_phrase_sort_tie_break_by_path` (6 equal-occurrence files, threads=4, asserts ascending paths AND identical order across 5 repeated `phrase-or` runs), `test_xray_grep_line_regex_sort_tie_break_by_path` (same shape with `lineRegex: true` + `regex: true` + `^public class` pattern), and `test_xray_grep_phrase_line_level_pruning_same_line_vs_split_lines` (matching.cs with both phrase tokens on one line → included; split.cs with tokens on different lines but file-level intersection passes → must be pruned out; unrelated.cs with the literal phrase → included). Pure test additions, no production code change. All 2124 unit tests + 102 line-regex tests pass; `cargo clippy --all-targets -- -D warnings` clean.


### Bug Fixes (serve-path follow-up 2026-04-24)


- **`xray serve` — honour persisted `respect_git_exclude` for watcher / periodic rescan / MCP reindex paths** (closes `docs/user-stories/todo_approved_2026-04-24_respect-git-exclude-serve-persisted-semantics.md`, follow-up to the Bug 4 entry below). The 2026-04-23 fix correctly persisted `respect_git_exclude` on disk and reused it in `cmd_fast` / `load_grep_index` via [`resolve_respect_git_exclude()`](src/cli/mod.rs:421). It MISSED `cmd_serve`: `args.respect_git_exclude` (raw CLI value) flowed straight into `HandlerContext.respect_git_exclude`, `start_watcher`, `start_periodic_rescan`, and the workspace-switch / MCP `xray_reindex*` paths that read from `ctx.respect_git_exclude`. Symptom: a user who built indexes once with `--respect-git-exclude` and then restarted `xray serve` WITHOUT the flag would see correct startup state (the loaded index still excluded the right files) but the very first reconcile (`xray_reindex`, watcher batch on a new file, periodic rescan, workspace-switch rebuild) would silently re-walk with `git_exclude(false)` and re-add `.git/info/exclude` files — a delayed, easy-to-miss data leak that looked exactly like the previous Bug 4. **Fix**: `load_or_build_content_index` and `load_or_build_definition_index` in `src/cli/serve.rs` now return `(index, effective_respect_git_exclude)` — the second element is the result of `super::resolve_respect_git_exclude("serve/content" | "serve/definitions", Some(loaded.respect_git_exclude), cli_flag)` when an existing index loads from disk (preserving the persisted opt-in with a stderr warning on CLI mismatch), or the raw CLI flag on cold start. `cmd_serve` then OR-merges the two effective values (stricter `true` wins so excluded files cannot leak through the walker even in the exotic case of mixed content/def persisted state — with a warn log naming both values) and threads the merged value into `start_watcher`, `start_periodic_rescan`, and `HandlerContext.respect_git_exclude`. Downstream MCP rebuild call-sites in `mcp/handlers/mod.rs` (`xray_reindex`, `xray_reindex_definitions`, `restart_watcher_for_workspace`, content/def background fallback) and `mcp/handlers/fast.rs` (auto-rebuild) already read from `ctx.respect_git_exclude` — no per-call-site edit needed. `resolve_respect_git_exclude` was promoted from `fn` to `pub(crate) fn` so the `super::serve` module can reuse it. **Out of scope**: `determine_initial_binding` still receives the raw CLI flag (it is a yes/no "are there source files" probe; an over-/under-count by a few excluded files never flips Resolved ↔ Unresolved). **Tests** (`src/cli/serve.rs::serve_respect_git_exclude_tests`): `serve_load_preserves_persisted_respect_git_exclude_for_content_index` (build with flag=true, save, load with CLI=false, assert effective=true), `serve_load_preserves_persisted_respect_git_exclude_for_definition_index` (cfg lang-csharp, same shape), `serve_cold_start_uses_cli_flag_when_no_persisted_index` (no persisted state, CLI flag passes through). All 12 `respect_git_exclude` tests pass; `cargo check --tests` clean.


### Features

- **Advisory hints for `xray_callers` and `xray_definitions` — surface known AST blind spots so the LLM agent cross-checks before drawing conclusions** (closes `user-stories/xray-response-hints-for-incomplete-results.md`; promoted from real session post-mortem 2026-04-23 where an agent silently built conclusions on an incomplete `xray_callers` result because `class=Foo` filter excluded DI-injected `IFoo` interface call sites). Three new shape-based hints, all in the new `src/mcp/handlers/advisory_hints.rs` module:
  1. **`xray_callers` interface-vias caveat** — when `class=Foo` is passed and the indexed `Foo` declares one or more interface base types (looked up via `name_index` + `kind == Interface`), the response now includes an `advisories[]` entry naming every detected interface and suggesting `class=IFoo` (or no `class=`) to include interface-receiver call sites. Generic suffixes are stripped (`IRepository<T>` → `IRepository`) before lookup. Skips false positives where the base type is a class, not an interface.
  2. **`xray_callers` low-count cross-check hint** — when `1..=3` callers are returned **AND the result was not truncated**, the response includes an advisory naming the asymmetry between AST-aware `xray_callers` (which honours receiver type and may miss DI-injected, dynamic-dispatch, or hard-to-infer-`var` call sites) and text-only `xray_grep`, with a copy-pasteable `xray_grep terms='MethodName' countOnly=true` command to validate completeness. Threshold deliberately excludes `0` (covered by the existing nearest-match `hint`) and `>3` (where the cost-benefit of cross-check flips). **Truncation guard**: the hint is suppressed when `summary.truncated` (hit `maxTotalNodes` cap) or `summary.perLevelTruncated` (hit `maxCallersPerLevel` cap) is set — otherwise a method with 5 real callers capped at `maxCallersPerLevel=2` would falsely emit "Found 2 callers…" and mis-attribute the cap to AST blind spots. Wired identically in both single-method and multi-method (batch comma-separated) paths; regression tests `test_advisory_low_count_suppressed_when_truncated` and `test_advisory_low_count_emitted_in_multi_method_batch` guard against single/multi drift.
  3. **`xray_definitions` value-source hint** — Property/Field whose `attributes[]` contain at least one double-quoted string literal now emits a `valueSourceHint` field with the extracted literals as ready-to-grep keys and a `xray_grep terms='key1,key2' ext='xml,json,config,yaml,manifestxml'` command. **Shape-based heuristic, deliberately broad**: detection requires only (a) `kind == Property | Field` and (b) at least one extractable string literal across the attribute set — ALL string literals from ALL attributes are surfaced as grep keys (not just the "first argument" of the first attribute), and there is no body/initializer check (the index does not store body for Property/Field). The framing `"If any attribute binds to external configuration..."` keeps the hint honest for non-binder attributes like `[Display("Name")]` — it never claims the attribute IS a binder, only suggests where to look IF it is. **No hardcoded attribute name list** (deliberately rejected during design — every team has custom binders like `[Knob]`, `[FromManifest]`, `[Tenanted]`, and any allow-list goes stale). Catches `[ConfigurationProperty(...)]`, `[FromKeyVault(...)]`, `[AppSetting(...)]`, `@Value("${...}")`, `#[serde(rename = "...")]` and equivalents in any framework / language with no per-framework code.

  All three are pure helpers (no I/O, no allocation outside the hint string) with 27 unit tests in `advisory_hints::tests` covering positive cases, negative cases, and edge conditions (empty literals, escaped quotes, unterminated literals, generic-suffix stripping, base-class-not-interface, threshold boundaries 0/1/3/4, plural/singular). 5 integration tests in `callers_tests.rs` exercise the wiring end-to-end through `handle_xray_callers` (single-method positive + interface-vias positive/negative + truncation suppression + multi-method batch). Tool descriptions for `xray_callers` and `xray_definitions` in `tool_definitions()` document the new `advisories[]` and `valueSourceHint` response fields so MCP clients see them at schema-discovery time, not just from runtime probing. The hints follow the principle "xray is an observation-divider, not a classifier" — they always frame as "if X, then try Y", never claim "X is true".



- **`xray_git_history` deleted-file cold path — drop redundant existence probe** (closes Bug 7 of `docs/bug-reports/2026-04-23_consolidated-fix-plan.md`). `file_history` in `src/git/mod.rs` previously made up to **3 git-spawn round-trips** for a single deleted-file query: `git log --follow` (returns 0) → `file_ever_existed_in_git` (extra `git log --all --max-count=1`) → `git log` (no-follow). The middle existence-probe spawn is redundant: when `--follow` returns 0, the no-follow retry itself returns the same correctness signal (>0 → file existed and was deleted; 0 → file genuinely never existed or no commits in active filter). Removed the gate; spawn count for the deleted-file cold path drops from 3 → 2 (~50–100 ms saved on big repos per query). Never-existed and exists-with-commits paths are unchanged in spawn count. `file_ever_existed_in_git` itself is kept — other call sites (`repo_activity`, `annotate_empty_git_result` in `handle_git_history` / `handle_git_authors` / `handle_git_activity`) still need an explicit "existed?" boolean for warning generation. Existing regression tests `test_file_history_returns_commits_for_deleted_file` and `test_file_history_returns_empty_for_never_existed_file` cover both branches with the new flow.



### Bug Fixes (hardening bundle 2026-04-23)

- **`xray_edit` Mode A — empty file now means 0 addressable lines, REPLACE/DELETE rejected with INSERT hint** (closes follow-up `docs/user-stories/todo_approved_2026-04-24_expected-line-count-empty-file-semantics.md`, surfaced during review of the `expectedLineCount` Mode B fix below). After that fix `count_lines("") == 0` (human/editor semantics, surfaced as `originalLineCount` / `newLineCount`), but `apply_line_operations` still computed `line_count = lines.len()` from `normalized.split('\n').collect()` — for an empty file `""` that yields `[""]`, so `line_count` was silently `1`. Two contracts on one value: `expectedLineCount: 0` AND `REPLACE 1..1` both succeeded on an empty file (the latter writing content with no trailing `\n`, while the response simultaneously reported `originalLineCount: 0`). The carve-out is one line in `apply_line_operations`: `let line_count = if lines == [""] { 0 } else { lines.len() };` — empty-file detection is exact (`[""]` is the unique split-output for `""`), non-empty files are unchanged. REPLACE/DELETE on a 0-line file now returns `"Cannot replace/delete lines in empty file (0 lines). To write content into an empty (or auto-created) file, use INSERT mode: startLine: 1, endLine: 0, content: '...'"` — the canonical INSERT idiom is spelled out so the LLM does not retry with a guessed range. INSERT (`startLine: 1, endLine: 0`) is unaffected — it was already correct and remains the auto-create / write-into-empty path. 3 new regression tests in `edit_tests.rs`: `test_empty_file_replace_rejected_with_insert_hint` (the new error path + spelled-out hint), `test_empty_file_insert_with_expected_line_count_zero` (empty + `expectedLineCount: 0` + INSERT happy path), `test_round_trip_new_line_count_to_expected_line_count` (edit a file ending in `\n`, read `newLineCount` from the response, feed back as `expectedLineCount` on the next edit — guards against the historical `split('\n').count()` off-by-one). One existing test comment (`test_auto_create_mode_a_replace_on_nonexistent_fails`) corrected — it previously said "treated as 1-line empty file", now says "treated as empty / 0 lines". Tool-schema `operations` description in `tips.rs` updated with one line: "EMPTY FILE (incl. auto-created / nonexistent) = 0 lines: REPLACE/DELETE error with hint; only INSERT (startLine: 1, endLine: 0) is valid". All 2099 unit tests pass; `cargo clippy --all-targets -- -D warnings` clean.

- **`xray_edit` — `expectedLineCount` now honored in Mode B (search/replace), and counts lines the way humans/editors/`xray_definitions` do** (reported by an external test report at `C:/Projects/MainApp/xray-test-report_2026-04-23.md`, §1.12 "Bug detail"). Two coupled fixes in `src/mcp/handlers/edit.rs::apply_edits_to_content`. (1) **Mode B was silently ignoring `expectedLineCount`**: the safety check lived inside the `EditMode::Operations` (Mode A) match arm only, so a Mode B (text-match) edit with `expectedLineCount: 99999` against a 391-line file applied the edit anyway instead of aborting. The check is now lifted ABOVE the `match mode`, so it runs once for both modes. (2) **Off-by-one for files ending in `\n`**: the previous Mode A check used `normalized.split('\n').count()`, which for a typical file `"a\nb\nc\n"` returns 4 (the empty element after the final terminator) — but no read tool ever surfaces that "phantom" line: `xray_definitions` / `xray_grep` / editors all use 1-based line numbers where the trailing `\n` is a terminator, not a line. So an LLM that read `endLine: 391` from `xray_definitions` and then passed `expectedLineCount: 391` got `Expected 391 lines, file has 392`. New `count_lines(s) -> usize` helper (`""` → 0; `"a"` / `"a\n"` → 1; `"a\nb"` / `"a\nb\n"` → 2) is now used for both the `expectedLineCount` comparison AND for the `original_line_count` / `new_line_count` fields surfaced in the response — so the caller can round-trip `response.newLineCount` back into the next edit's `expectedLineCount` without an off-by-one. Mode A line-range op semantics are unchanged (`apply_line_operations` still uses `lines.len()` from `split('\n')` internally for the `endLine ≤ N` range check; the addressable `1..=N` content range was always human-aligned, only the unreachable `N+1` "phantom" slot existed). 4 new unit tests in `src/mcp/handlers/edit_tests.rs` (`test_mode_b_expected_line_count_mismatch` — the regression for the report's exact scenario; `test_mode_b_expected_line_count_match` — happy path; `test_expected_line_count_human_semantics` — pins the count convention) plus an updated `test_mode_a_expected_line_count_match` (`expectedLineCount: 4 → 3` for `"a\nb\nc\n"`). Tool-schema description (`src/mcp/handlers/mod.rs`) and `tips.rs` updated to spell out the convention and the round-trip property. All 2064 unit tests pass; `cargo clippy --bin xray --all-targets -- -D warnings` clean.

- **`xray_definitions` on huge XML files — explicit 64 MiB guard before in-memory parse** (closes Bug 6 of `docs/bug-reports/2026-04-23_consolidated-fix-plan.md`). `handle_xray_definitions` for the on-demand XML path called `std::fs::read_to_string(file_path)` without an upper bound, so a multi-gigabyte XML file (cf. test fixtures, log dumps, dataset exports) would attempt to allocate the whole file into a `String` and OOM the MCP server process. The fix adds `MAX_XML_BYTES = 64 * 1024 * 1024` and a `metadata().len()` pre-check that returns a structured error message (`"XML file '{}' is {} bytes, which exceeds the max supported size of {} bytes (64 MiB). xray_definitions parses the whole file in-memory; use xray_grep for line-level search over very large files."`) BEFORE allocation. Regression test `test_xml_on_demand_rejects_files_above_max_size` in `definitions_tests.rs` uses `File::set_len(65 MiB)` (sparse file — costs zero disk) to assert the guard fires with the documented message.

- **`xray_grep` phrase-verification thread panic — surface to caller via `tracing::warn`** (closes Bug 9). `collect_phrase_matches` ran phrase verification across `thread::scope`d worker threads and silently dropped panics with `if let Ok(local) = h.join() { all.extend(local); }`. A panicking worker (regex misuse, downstream IO, allocator failure under memory pressure) reduced the result set without any warning — the caller saw "fewer matches than expected" with no diagnostic. The join loop now match-arms `Err(_)` to a `worker_panics` counter and emits `tracing::warn!(worker_panics, "phrase verification worker(s) panicked; result set may be incomplete")` once after the loop. The result set still returns (best-effort) — the change is a visibility fix only, not a behaviour change.

- **`xray_edit` rename durability on Unix — fsync the parent directory** (closes Bug 1). After `rename_replace(&tmp, resolved)` succeeds in the multi-file write loop, on Unix the rename is only durable across power loss / hard-kill once the parent directory's metadata is fsync'd (POSIX rename atomicity guarantees in-tree visibility, NOT post-crash recovery — the directory entry update lives in the parent inode). Added a best-effort `#[cfg(unix)] { if let Some(parent) = resolved.parent() && let Ok(dir) = std::fs::File::open(parent) { let _ = dir.sync_all(); } }` block. Errors from the open/sync are swallowed — this is a hardening pass, not a correctness gate; on filesystems where parent fsync is a no-op (e.g. certain tmpfs configurations) the call costs ~0. Windows path is unchanged (`MoveFileEx` already provides crash-consistent rename when the target lives on the same volume).

- **`xray_definitions` / workspace-switch — case-sensitive path comparison on Unix** (closes Bug 8). Three sites compared file paths via `eq_ignore_ascii_case` (`src/mcp/server.rs:82` and `src/mcp/handlers/mod.rs` lines 1582 + 1749 — both copies of the workspace-switch detection in `handle_xray_reindex_inner` and the secondary content-only handler). On case-sensitive filesystems (Linux, macOS in case-sensitive HFS+ / APFS configurations) `/repos/Xray` and `/repos/xray` are TWO DIFFERENT directories, so the comparison incorrectly classified a real workspace switch as "same dir" and skipped the rebuild + watcher restart + cache invalidation cascade. Replaced with `code_xray::path_eq(&a, &b)` (cfg(windows) ASCII-fold, cfg(not(windows)) byte-compare). The existing `test_path_eq_case_sensitive_on_unix` in `lib_tests.rs` is the regression guard — the production sites are now correct by construction (single `path_eq` helper, no per-site `eq_ignore_ascii_case` reintroduction). One unrelated `eq_ignore_ascii_case` in `src/mcp/handlers/mod.rs:682` is intentionally KEPT — it folds **file extensions** (`.cs` vs `.CS`), not file paths.

- **`docs/e2e/mcp-definitions-tests.md` — fix stale param name `onDemand` → `xmlOnDemand`** (closes Bug 5). Three test cases (lines 463 / 469 / 497) cited the legacy parameter name `onDemand: true`. The runtime parameter has been `xmlOnDemand` since the cleanup, so any e2e harness following the doc literally would silently drop the flag (Bug 5 of `docs/bug-reports/2026-04-23_consolidated-fix-plan.md`). Doc-only change.



### Bug Fixes
- **`--respect-git-exclude` end-to-end (real this time)** — Closes Bug 4 from `docs/bug-reports/2026-04-23_consolidated-fix-plan.md`. PR #128 plumbed the flag into `HandlerContext` and the two CLI args structs, but five walker construction sites in the watcher / incremental / definitions builders were still hardcoded to `git_exclude(false)`. After the initial build, any reconcile (`xray_reindex`, `xray_reindex_definitions`, watcher batch, periodic rescan, `cross_load_definition_index`, `start_periodic_rescan`, `restart_watcher_for_workspace`, `load_or_build_definition_index`) silently re-walked excluded files and re-added them — a real data leak vs. the explicit user opt-in. **Walker sites fixed**: `src/definitions/mod.rs::collect_source_files`, `src/definitions/incremental.rs::reconcile_definition_index` (test) + `reconcile_definition_index_nonblocking`, `src/mcp/watcher.rs::scan_dir_state`, `src/mcp/handlers/mod.rs::has_source_files`. The flag is now threaded through every walker construction via function params (no globals). **Persistence (closes Bug 2)**: the value is now stored on `FileIndex`, `ContentIndex`, and `DefinitionIndex` (`#[serde(default)]` for backward read of older indexes) and round-trips through bincode + the `*.meta` header. `FILE_INDEX_VERSION` 1→2, `CONTENT_INDEX_VERSION` 2→3, `DEFINITION_INDEX_VERSION` 2→3 — stale indexes auto-rebuild as before. New helper `resolve_respect_git_exclude(index_kind, persisted, cli_flag)` in `src/cli/mod.rs` is used by both `cmd_fast` and `load_grep_index` stale-rebuild paths to PREFER the persisted value over the CLI flag (with a stderr warning on mismatch), so a user who originally built with `--respect-git-exclude` does not silently lose their setting on auto-rebuild. **`DefIndexArgs` (clap)** gained `--respect-git-exclude` so the standalone `xray index-definitions` honours the flag like `xray index` / `xray index-content` already did. **Tests (closes Bug 3)**: 5 new integration tests in `src/main_tests.rs` exercise the full path against a real `git init` + `.git/info/exclude` repo: `build_index_respects_git_info_exclude`, `build_content_index_respects_git_info_exclude`, `build_definition_index_respects_git_info_exclude` (cfg lang-csharp), `incremental_reconcile_respects_git_info_exclude` (cfg lang-csharp — reproduces the original bug: builds with the flag, drops a new excluded file on disk, calls `reconcile_definition_index`, asserts the excluded class is NOT picked up), `auto_rebuild_preserves_persisted_respect_git_exclude` (saves a content index with the flag, reloads via `load_content_index`, asserts the field round-trips and excluded tokens stay absent). `cargo check --tests --features lang-csharp` clean. ~26 production / test call-sites threaded the new bool; field-count guard tests for `FileIndex` / `ContentIndex` / `DefinitionIndex` updated. The existing PR #128 CHANGELOG entry has been amended with an "Update 2026-04-23" note pointing here so the over-claim of "end-to-end" doesn't read as misleading.

### Removed
- **`xray_edit` `find_with_retry` cleanup-magic — removed silent Step 2 (strip-trailing-whitespace) and Step 3 (trim-blank-lines) retries** (approved-todo: `docs/todo_approved_2026-04-23_xray-edit-cleanup-magic.md`, PR #1). Both retries silently rewrote the search text and matched a similar-looking block, masking semantic mismatches and leading callers (especially LLM agents) to write the wrong bytes — the top transcript-driven cause of `xray_edit → built-in replace_string_in_file` policy violations. The cascade is now exact-match + opt-in flex-whitespace (Step 4 — unchanged, gated by `expectedContext`). The two helpers `strip_trailing_whitespace_per_line` and `trim_blank_lines` are deleted (verified zero callers remain). Whitespace and blank-line drift now surface as `Text not found` errors with a categorised `Nearest match` hint (see Added below). **Backward compatibility**: callers that relied on the silent retries receive `Text not found` instead of a soft warning. This is intentional — those are the silent-misfire cases the change targets. 5 affected `edit_tests.rs` tests inverted to assert the new diagnose-first behaviour (`test_no_silent_match_*`); 2 helper unit tests deleted along with their helpers.

### Changed
- **`xray_edit` nearest-match byte-diff hint threshold lowered from 0.99 → 0.80** (`NEAREST_MATCH_BYTE_DIFF_THRESHOLD`). After Step 2/3 removal, multi-line whitespace / blank-line drift drops nearest-match similarity into the 0.80–0.95 band — right when the byte-level hint is most needed. The old 0.99 threshold suppressed it for exactly those cases. Implementation lives next to the existing `NEAREST_MATCH_MIN_SIMILARITY` const in `src/mcp/handlers/edit.rs`.
- **`xray_edit` tool description for `paths`** (`src/tips.rs`) replaces the false claim "Transactional: if any file fails, none are written" with the honest "Transactional on input validation, content edits, and per-file write … in the rare event a rename fails mid-batch, earlier files in the batch may remain committed and are listed in the error response (use `git restore` to roll back)". Documents the actual Phase 3b semantics (per-file temp+rename with backup-swap on Windows; no batch-wide rollback yet).

### Added
- **`xray_edit` `detect_diff_category` — categorised hint appended to `Nearest match`** (PR #1). Classifies the difference between the search text and its nearest match into one of four categories: `crlfVsLf` (line-ending normalisation would make them equal), `leadingOrTrailingBlankLines` (surrounding `\n` padding differs), `trailingWhitespace` (only trailing spaces/tabs per line differ), `unicodeConfusable` (only NBSP, en/em-dash, or smart quotes differ). The detector is conservative — any byte difference outside the relevant equivalence class disqualifies the category. Format: `". First difference at byte N: search has X, file has Y (category: trailingWhitespace)"`. 5 new unit tests cover each category + the no-recognised-pattern case.
- **`xray_edit` Mode A INSERT out-of-range — positive append-idiom hint** (closes Issue 1 from `docs/user-stories/xray-edit-ux-improvements.md` and `docs/user-stories/xray-edit-ux-issues-2026-04-21.md`). When `apply_line_operations` rejects an INSERT op (`endLine < startLine`) with `startLine > line_count + 1`, the error now spells out the exact append idiom: `… To append to end of file, pass startLine: N+1, endLine: N (INSERT mode at line N+1)`. Closes the recurring trap where agents tried `startLine: "end"` or guessed off-by-one coordinates. ~5 LOC + 1 unit test (`test_insert_out_of_range_includes_append_hint`).
- **`xray_edit` multi-file Phase 3b error — `committedFiles: […]` payload** (PR #1, item 1.5). When a rename fails partway through a multi-file batch, the error message now appends a JSON array of the file paths that already committed (renames succeeded for indices `0..renamed`). These cannot be rolled back by the tool — `git restore` is the recovery path — and the explicit list lets the caller act without re-deriving it from the diff response.

### Bug Fixes
- **`xray_grep` multi-term substring — auto-balance dominant common terms so rare-term matches stay visible** (validation reformulation of `docs/todo_approved_2026-04-23_xray-grep-edit-followups.md` original story #3 — the report "`localStorage` (1953 matches) drowned out `TODO` (50 matches) in a single multi-term query"). Pure per-term occurrence cap was rejected as too blunt; the shipped design only fires when there's a real imbalance and only trims the long tail of dominant-only files. **Trigger**: multi-term substring-OR query (mode='or' or default; AND mode is unaffected because it already requires every term to match per file) where one term contributes ≥10× more total occurrences than the rarest matched term, computed from the FULL result set BEFORE `maxResults` truncation. **Trim policy**: among files where the dominant term is the ONLY matched term, keep the top `cap` by `tf_idf` (so the strongest dominant hits survive) and drop the rest. Files matched by ≥2 distinct terms are NEVER dropped — cross-term relevance is the high-signal case. **Cap derivation**: explicit `maxOccurrencesPerTerm=N` (0..=10000) wins; otherwise `min(100, max(20, 2 * second_max))` — small enough to keep the response focused, large enough that the dominant term's strongest hits surface. **New params**: `autoBalance: bool` (default `true`, opt-out via `false`), `maxOccurrencesPerTerm: u64` (default `0` = derive). Both validated by the new schema-derived `arg_validation::check_unknown_args` (added in the entry above) so typos like `autobalance` get a `Did you mean 'autoBalance'?` hint. **Response surface**: when balancing fires, `summary.autoBalance` carries `{ dominantTerm, dominantOccurrences, secondMaxOccurrences, minNonzeroOccurrences, ratio, cap, droppedFiles, hint }`, and the human-readable hint is also appended to `summary.warnings[]` so warning-aware clients see it without checking a new field. The hint names the dominant term, the ratio, the dropped count, the cap, and both opt-outs (`autoBalance=false` / `maxOccurrencesPerTerm=N`). **Implementation surface**: `FileScoreEntry` gained `per_term_occurrences: Vec<usize>` (lazily grown during `score_token_postings`; tracked per `term_idx` so post-aggregation balancing has the data it needs without re-running the inverted-index lookup). New `apply_auto_balance(results, term_count, raw_terms, user_cap) -> Option<AutoBalanceInfo>` lives at the top of `src/mcp/handlers/grep.rs` next to the other shared helpers; called from `handle_substring_search` after `finalize_grep_results` and BEFORE `max_results.truncate` so the cap operates on the full result set. New `inject_auto_balance(summary, info)` writes the structured field plus the warning string. **Scope**: only substring mode (the most common multi-term path; `localStorage`/`TODO`-style keyword queries). Phrase / regex / lineRegex paths are unchanged — their result aggregation is per-line not per-term, so the imbalance signal is not directly available, and the `tf_idf`-based ranking already handles the imbalance differently. **Tests**: 6 unit tests in `src/mcp/handlers/grep_tests_additional.rs` covering trigger (1 rare + 100 dominant-only, ratio=20×, cap=20, drops 80), single-term skip, ratio-below-threshold (9×) skip, explicit `maxOccurrencesPerTerm` override (cap=5 wins over derived cap=20), multi-term files always kept (50 dom-only + 1 both-terms with cap=10 → 1 multi + 10 dom kept), and no-op when no dominant-only files exist. All 2033 unit tests pass; `cargo clippy --all-targets -- -D warnings` clean. **Backward compatibility**: opt-out via `autoBalance=false` returns the previous TF-IDF order verbatim; `summary.autoBalance` is omitted entirely when balancing did not fire (no schema churn for callers who don't query the field). Closes story NEW-#2 in the validation document.

- **All MCP tools — silent-ignore of unknown args replaced with actionable warnings + opt-in strict mode** (validation of `docs/todo_approved_2026-04-23_xray-grep-edit-followups.md` exposed the systemic root cause behind multiple agent-side complaints: "`includePattern` doesn't filter", "`isRegexp: true` returns invalid input", "alien arg crashed nothing but search ran over the whole repo"). Every handler parsed args via `args.get("key").and_then(...)` (131 occurrences across 7 handler files), so any misspelled or alien-named key (`includePattern`, `isRegexp`, `excludePattern`, `query`, `path`, `since`, ...) was silently dropped — the tool ran with the agent's intended filter missing, returning surprising results that looked like xray bugs. New `src/mcp/handlers/arg_validation.rs` (~285 LOC, 19 unit tests) extracts the canonical allowed-args set per tool from `tool_definitions(&[]).input_schema.properties` (single source of truth, no per-handler hardcoding) and runs `check_unknown_args` in `dispatch_tool` BEFORE the handler runs. Two layers of feedback: (1) **alias table** (~30 entries) maps the most common LLM/agent mistakes to direct hints — `isRegexp→regex`, `includePattern→file` (with `+ note: 'substring + comma-OR, not glob'`), `excludePattern→excludeDir`, `glob→pattern`, `query→terms`, `limit→maxResults`, `function→method`, `caller/callee→direction='up'/'down'`, `preview→dryRun`, `find/oldText/newText→edits`, `since/until→from/to`, `repository/repoPath→repo`, `path→file`, `directory→dir`, `filePath/file_path→file`. (2) **Jaro-Winkler nearest-match fallback** (`name_similarity`, threshold 0.80) for typos not in the table — e.g. `maxResult` (missing `s`) gets `Did you mean 'maxResults'? (similarity 95%)`. **Default behavior**: warning is injected as `summary.unknownArgsWarning` + structured `summary.unknownArgs[]` so the tool keeps running (no breaking change for existing callers / scripts that may pass extra metadata). **Strict mode** (opt-in via `XRAY_STRICT_ARGS=1`/`true`/`yes`/`on`): hard-errors with `error: "UNKNOWN_ARGS"` + per-key hints + `envHint` instructing how to disable — intended for CI gates and agent test runners that want to surface the mistake immediately. Strict-mode env var is read fresh per call (no global state cached). Defensive: tools without a schema entry are not validated; non-JSON response bodies pass through unchanged (warning-injection never breaks a successful response). 19 unit tests in `arg_validation::tests` cover schema extraction (`xray_grep` accepts `terms`/`file`/`regex`/`excludeDir`; all 14 expected tools have entries), happy path (valid keys / empty args / unknown tool all return None), each alias category (isRegexp / includePattern / function / since / `path` valid for `xray_edit`), nearest-match (typos suggest correct, gibberish falls back to generic), multi-unknown collected together, warning text format, env-var truthy/falsy parsing, and `inject_warning` integration (preserves existing summary fields, creates summary when missing, preserves `is_error` flag, no-op for non-JSON body). 2 integration tests in `handlers_tests.rs` exercise the full `dispatch_tool` path: `test_dispatch_grep_unknown_arg_warning_in_summary` (default mode runs successfully + warning injected for `isRegexp`) and `test_dispatch_grep_unknown_arg_strict_mode_hard_errors` (`XRAY_STRICT_ARGS=1` + `includePattern` returns structured error response). Both env-mutating tests share `STRICT_ARGS_ENV_LOCK: Mutex<()>` (`pub(crate)` from `arg_validation`) so they don't race against the unit-test of `strict_args_enabled` — found and fixed in-flight when the warning test panicked under parallel execution. All 2027 unit tests pass; `cargo clippy --all-targets -- -D warnings` clean.

- **`xray_edit` Mode B (`edits[]`) — actionable errors for aliased / unknown item fields** (user story: `user-stories/xray-edit-text-match-cliff.md`, Tier 1). Previously, calling `xray_edit` with a Mode B item that used a familiar synonym from another tool's API — e.g. `{"oldText": "a", "newText": "b"}` (Anthropic Text Editor), `{"old_str": ..., "new_str": ...}`, `{"oldString": ..., "newString": ...}` (VS Code `replace_string_in_file`), `{"find": ..., "with": ...}` (sed-style), `{"pattern": ..., "replacement": ...}` — silently fell through `parse_text_edits` to the search/replace branch and returned `edits[i]: missing or invalid 'search'`. The error was misleading on three counts: (a) the alias key was silently dropped (no unknown-field check at the item level), (b) the message implied the caller had simply forgotten `search` rather than used a non-canonical name, (c) the message did not mention the alternative insert-mode forms (`insertAfter` / `insertBefore`). Observed effect: LLM agents iterated through schema variants for 2–3 turns and then fell back to the built-in `multi_replace_string_in_file` tool, formally violating XRAY_POLICY (`user-stories/xray-edit-text-match-cliff.md`, 2026-04-22). Fix in `src/mcp/handlers/edit.rs::parse_text_edits`: a new `check_unknown_edit_object_fields(obj, i)` runs BEFORE per-mode validation and, for each unknown key, looks the alias up in a new `EDIT_FIELD_SYNONYMS` table covering 26 common aliases (search: `oldText`, `old_str`, `oldString`, `old`, `find`, `pattern`, `searchText`, `from`; replace: `newText`, `new_str`, `newString`, `new`, `with`, `replaceWith`, `replaceText`, `to`, `replacement`; insertAfter/insertBefore: `after`, `insert_after`, `before`, `insert_before`; content: `text`, `value`, `body`; misc: `expected_context`, `context`, `skip_if_not_found`, `optional`, `nth`, `index`). Synonym hits produce a focused `edits[i]: unknown field 'oldText'. Did you mean 'search'? xray_edit uses 'search', not 'oldText'. <form-menu>` message inline with the form menu (text-replacement / insertAfter / insertBefore + optional fields). Mode-A line-range fields (`startLine` / `endLine`) used inside `edits[]` get a structural hint pointing at the top-level `operations` parameter (wrong nesting level — Mode A vs Mode B). Generic typos that are close to a canonical field (Levenshtein ≤ 2) reuse the existing `did_you_mean` helper. The empty-object case (`{}` or only meta-fields like `occurrence`/`expectedContext`) now returns `edits[i]: edit item is missing a primary action field (search/insertAfter/insertBefore). Got <keys>. <form-menu>` instead of `missing or invalid 'search'`. The `replace`-without-`search` and `search`-without-`replace` cases also gained inline payload examples (`{"search": "old", "replace": "new"}`). 12 new unit tests in `src/mcp/handlers/edit_tests.rs` (`test_edits_item_oldtext_newtext_rejected_with_canonical`, `test_edits_item_old_str_new_str_rejected_with_canonical`, `test_edits_item_oldstring_newstring_rejected_with_canonical`, `test_edits_item_find_with_rejected_with_canonical`, `test_edits_item_pattern_replacement_rejected_with_canonical`, `test_edits_item_after_alias_rejected_with_canonical`, `test_edits_item_empty_object_shows_form_menu`, `test_edits_item_startline_hints_at_operations_param`, `test_edits_item_typo_suggests_canonical`, `test_edits_item_extra_unknown_field_rejected_even_with_valid_pair`, `test_edits_item_canonical_search_replace_still_works` — happy-path regression guard, `test_edits_item_replace_without_search_clear_error`). Tier 2 (`xray_help` `topic` parameter) and Tier 3 (`edits` as object-schema in `xray_help`) deferred — they pay back only on round-trips to help, while Tier 1 fires on the first failed call where it matters most. All 186 edit tests pass; `cargo clippy --bin xray --tests -- -D warnings` clean.

### Bug Fixes
- **`xray_edit` — reject unknown top-level parameters with actionable hints** (user-reported UX cliff, 2026-04-22). Previously, calling `xray_edit` with an invented batch-wrapper shape like `{ "files": [{ "path": ..., "operations": ... }] }` returned the misleading error `Missing required parameter: 'path' (single file) or 'paths' (array of files).` — formally correct (the wrapper has no top-level `path`), but it pointed an LLM agent in the wrong direction: the agent assumed `path` had been forgotten and probed nesting variants instead of reconsidering the whole shape. The unknown `files` field was silently dropped — there was no validation of unknown keys at all. Two fixes in `src/mcp/handlers/edit.rs::handle_xray_edit`: (1) **Reject unknown top-level keys** with a small Levenshtein-distance "did you mean" suggestion against the canonical set `[path, paths, operations, edits, regex, dryRun, expectedLineCount]`, and a list of allowed keys appended to every message. The most common invented wrapper `files: [...]` gets a dedicated dual-purpose hint that (a) names the correct batch parameter `paths` AND (b) calls out the **non-obvious semantics** that batch mode applies the SAME `edits`/`operations` to ALL files (not per-file ops as the `files: [{path, operations}]` shape implied) — example payload included verbatim. (2) **Improve the missing-`path` error** to include concrete payload examples for both single-file and batch forms inline (`Single: { "path": "a.ts", "edits": [...] }. Batch (same edits to all files): { "paths": ["a.ts", "b.ts"], "edits": [...] }`), and add a structural hint when `path` is mistakenly nested inside an `edits[]` / `operations[]` item (detected by checking for any item that contains both `path` and a known per-edit field like `search`/`replace`/`insertAfter`/`startLine`). Two new private helpers added: `check_unknown_top_level_params` and `did_you_mean` + a small iterative `levenshtein` (parameter-name sized inputs, O(n*m) table is negligible). 8 new unit tests in `src/mcp/handlers/edit_tests.rs`: `test_unknown_param_files_wrapper_rejected_with_hint`, `test_unknown_param_typo_suggests_correct_name`, `test_unknown_param_lists_allowed_set`, `test_missing_path_error_includes_both_examples`, `test_missing_path_detects_nested_path_in_edits`, `test_did_you_mean_skips_distant_candidates` (regression guard against false suggestions), `test_all_known_params_pass_unknown_check` (regression guard for schema additions). Severity is low — the underlying tool was always reachable via `xray_help`, but this removes a typical "first-error → wrong recovery" trap for LLM agents. All 2006 unit tests + 85 E2E tests pass, `cargo clippy --bin xray --all-targets -- -D warnings` clean.

### Performance
- **`xray_grep` phrase search — line-level posting intersection (Tier B) + deterministic tie-break** (follow-up to the Tier-A parallelisation entry below). Two related changes inside `src/mcp/handlers/grep.rs`. (1) `collect_phrase_matches` no longer intersects phrase tokens at the file level only and then re-scans every candidate file from disk. The existing `Posting { file_id, lines: Vec<u32> }` already records, for each token, the line numbers where it appears inside each file — that information was previously discarded. The new flow builds a per-token `HashMap<file_id → sorted-unique Vec<u32>>`, starts the intersection from the smallest map (fewest files), and intersects both file ids AND line numbers across every phrase token via a new O(n+m) helper `intersect_sorted_unique`. A file where one phrase token only appears on line 5 and another only on line 12 is dropped without ever being opened — the phrase requires every token on a single line (current `(?i)tok1\s+tok2` / `line.contains(...)` semantics). For surviving candidates the per-line scan only verifies the small set of lines surfaced by the index, skipping every other line via a `HashSet::contains` guard. On the original repro (a two-token phrase against a 54 335-file repo, 12 result files / 25 occurrences) candidate count drops from hundreds of file reads to ~the result count itself — the phrase-search cold-cache spike (~900 ms → first-call disk reads) collapses toward warm-cache numbers and warm latency stays in the 5–30 ms band that token search already enjoys. The index format is **unchanged** (`Posting.lines` was already there) — backward compatible, no migration, no `CONTENT_INDEX_VERSION` bump. (2) Stable tie-break: the result sort in `handle_phrase_search`, `handle_multi_phrase_search`, and `handle_line_regex_search` was `sort_by_key(|b| Reverse(b.lines.len()))` — only one key, no secondary, so among files with equal occurrence counts the order depended on which Tier-A worker thread completed first. With `max_results` truncation that meant the tail of the returned `files[]` shuffled between identical queries (observed across 5 repeats in the same MCP session: 64 total files, ~49 returned, 3+ files swapped between runs). Sort now uses `b.lines.len().cmp(&a.lines.len()).then_with(|| a.file_path.cmp(&b.file_path))` everywhere — equal-occurrences groups are ordered ascending by path, truncation is deterministic across runs, and clients can rely on result order for diffs / caching. New tests: `intersect_sorted_unique` invariants (basic / no-overlap / full / empty / subset / single / order+uniqueness — 7 cases) and `test_xray_grep_phrase_sort_tie_break_by_path` (6 equal-occurrence files, threads=4 to exercise Tier-A, asserts ascending paths AND identical order across 5 repeated runs). All 1999 unit tests + clippy (`-D warnings`) pass.
- **`xray_grep` phrase search — parallelize candidate verification + drop redundant whole-file regex scan** (bug report: phrase search is ~100× slower than token search; e.g. a two-token phrase on a 54k-file repo took 1003–1493 ms with high run-to-run variance vs. 1–5 ms for token search). Two changes inside `collect_phrase_matches` in `src/mcp/handlers/grep.rs::1148`: (1) the per-candidate code used to call `phrase_re.is_match(&content)` on the full file content as a fast-fail check before iterating lines and matching again — that scanned every candidate file's bytes through the regex twice; the upfront whole-file `is_match` is now removed and we go straight to the per-line loop (a `.lines()` iterator that allocates nothing and bails at the first non-match line). (2) the candidate verification loop is now parallelized across `min(8, available_parallelism())` worker threads via `std::thread::scope` (no new dependency); each worker reads its slice of candidate files, does the per-line regex/substring scan, and pushes local `PhraseFileMatch` results, which are joined and merged by the caller. Phrase search is dominated by I/O — reading hundreds of candidate files from disk — so the speedup is near-linear on multi-core boxes. Semantics are unchanged: same `phrase_has_punctuation` branching (raw lowercase substring match for phrases containing punctuation, regex `(?i)tok1\s+tok2` otherwise), same result ordering (the caller still sorts by occurrences descending), same `searchMode='phrase'` / `'phrase-or'` / `'phrase-and'` reporting. The deeper architectural fix — adding token positions to `PostingEntry` so phrase search can be served entirely from the index without reading file bytes (~5–20 ms target) — is tracked separately as Tier B and requires an index-format migration. All 1991 unit tests + 102 phrase-specific tests pass.


### Documentation
- **Wave 1 docs cleanup: remove deleted `xray_find` from all tracked docs + tool-count drift fixes** — The `xray_find` tool was removed in March (CHANGELOG line ~291) but 12 tracked `.md` files still documented it (49 occurrences total). This sweep removes every reference: `README.md` quickstart example, `docs/cli-reference.md` (entire `xray find` section), `docs/architecture.md` (mermaid CLI node, MCP tool table row, sources tree, async startup list, ranking section, removed `find.rs` / `handlers_tests_find.rs` from the file tree), `docs/concurrency.md` ("bypass content readiness" list), `docs/tradeoffs.md` (90× comparison rephrased), `docs/benchmarks.md` (search vs ripgrep table row + note + MCP latency table row), `docs/mcp-guide.md` (tool table row + auto-correct example renamed `handle_xray_find` → `handle_xray_grep`), `docs/e2e-test-plan.md`, `docs/e2e/README.md`, `docs/e2e/cli-tests.md` (T01–T05 deleted, ~91 lines), `docs/e2e/mcp-fast-edit-tests.md` (title, intro, T43 / T82 / T106 sections deleted, ~33 lines), `docs/e2e/infrastructure-tests.md` (T26 list updated to 15 tools; T-ASYNC-07 deleted — the unit test `test_dispatch_find_works_while_index_building` no longer exists in the codebase). MCP tool count standardized to **15** everywhere (was 14/15/16 in different files); current registry confirmed via `src/mcp/handlers/mod.rs::dispatch_tool` — 9 core tools + 6 git tools. `docs/architecture.md` table also gained the missing `xray_edit` row that was overlooked when `xray_find` was originally removed. **Wave 4 historical markers**: `user-stories/git-history-cache-design.md` and `user-stories/git-history-integration-design.md` (both pre-implementation March 2026 design docs that may differ from shipped behavior) now carry a top-of-file `> **Status: HISTORICAL DESIGN DOC (pre-implementation, 2026-03)**` banner pointing readers to `src/git/` and `CHANGELOG.md` for current behavior. `docs/benchmarks.md` gains a `> **Last measured: 2026-03.**` staleness stamp at the top — April 2026 refactors (complexity reduction in `apply_text_edits` / `handle_xray_fast` / `handle_xray_reindex_inner` / `cmd_serve`, periodic watcher rescan, Rust parser via `lang-rust`) have not been re-benchmarked against the production C# corpus; full refresh deferred until that codebase is available again. `.roo/rules/project-context.md` tool-count budget updated from 14 → 15. **Scope notes**: `docs/mcp-guide.md` bloat trim (1164 → ~700 lines) and refresh of other March-stale docs (`storage.md`, `tradeoffs.md` Rust positioning, `use-cases.md` `xray_edit` use case, `mcp-grep-tests.md` `lineRegex`, `language-tests.md` Rust parser tests) are tracked as separate Waves 2–3 and **not** included here. `prompts/3-actors-discussion.md` is intentionally kept (user decision). Code-only changes: zero — docs only, no rust files, no test changes, no build impact.


### Features
- **`xray_edit` flex-space fallback → opt-in via `expectedContext`** (user story: `user-stories/xray-edit-crlf-and-stale-lines.md` Tier 5 → Item 2; follow-up tracked in `docs/todo_approved_2026-04-21_xray-edit-tier5-followups.md`) — Step 4 of `find_with_retry` in `src/mcp/handlers/edit.rs` (the regex-based whitespace-collapsing cascade that matches `foo  \t  bar` against search `foo bar`) is no longer implicit. It used to run unconditionally when the prior three steps (exact match, strip-trailing-WS, trim-blank-lines) failed, returning a soft warning that agents routinely ignored — creating a silent-bug class where `xray_edit` applied a multi-line replacement in a semantically-different block than the LLM intended (observed during the Tier 5 incident investigation). New behavior: `find_with_retry` takes a new `allow_flex_whitespace: bool` parameter; the three call-sites (`apply_literal_replace` for search/replace, `apply_insert` for `insertAfter`/`insertBefore`) pass `edit.expected_context.is_some()`. With `expectedContext` present, the flex-space regex runs as before and the match is validated via `check_expected_context` (±5 lines around the matched position, collapse-space comparison) — which rejects false matches in the wrong block. Without `expectedContext`, step 4 is skipped entirely. The warning emitted on a successful flex-space match now carries a stable `[fallbackApplied:flexWhitespace]` marker so clients can detect the fallback deterministically (per the user story's "fallbackApplied" signal). The `Text not found` / `Anchor text not found` error message now includes an actionable hint — `. Hint: pass \`expectedContext\` to enable flexible-whitespace fallback matching` — when `expectedContext` is absent, so agents whose search text has whitespace drift get a concrete recovery action instead of a cryptic failure. **Backward compatibility / breaking change**: callers that relied on the implicit flex-space fallback without supplying `expectedContext` will now receive `Text not found`. This is intentional — those were the exact silent-misfire cases the change targets. Existing 10 flex-space tests in `src/mcp/handlers/edit_tests.rs` were updated to add `expectedContext` to each flex scenario (preserves coverage of the flex regex path). 3 new unit tests guard the new contract: `test_flex_space_disabled_without_expected_context` (opt-out is enforced + hint is emitted), `test_flex_space_enabled_with_expected_context_marker` (opt-in works + marker is present), `test_flex_space_rejected_when_expected_context_mismatches` (flex match + wrong context is still rejected — regression guard for the flex → context-check order). All 1946 unit tests pass, `cargo clippy --workspace --all-targets -- -D warnings` clean. Tier 5 in the user story is now ✅ for flex-space opt-in; ⏳ backup-based rollback in multi-file Phase 3b rename (Item 1) remains deferred.

- **Reject outside-`server_dir` requests in `xray_fast` (closes MAJOR-14)** — Workspace-boundary hole identified in the Part 5/6 full-snapshot review has been closed. **MAJOR-14**: `xray_fast`'s `handle_xray_fast` (`src/mcp/handlers/fast.rs:293`) was the only MCP tool that *built and saved* a fresh file-list index for any directory the caller supplied — letting an agent enumerate arbitrary host paths (e.g. `xray_fast { dir: "C:\\Users\\victim" }`) and persist the listing to `%LOCALAPPDATA%\xray`. All other tools (`xray_grep`, `xray_definitions`, `xray_callers`) reject outside-dir requests via `validate_search_dir`; this brings `xray_fast` to the same boundary. The handler now returns `ToolCallResult::error("Server started with --dir <X>. For other directories, start another server instance or use CLI.")` when `params.dir` is not within the canonical server `--dir`, and the entire outside-dir build/save branch (~25 lines that called `crate::build_index` and `crate::save_index` for arbitrary paths) is removed. Subdirectory queries inside `server_dir` (e.g. `dir: "src/handlers"`) keep working as before — they reuse the parent index with a path-prefix filter. The fix uses the existing `code_xray::is_path_within` helper (`src/lib.rs:80`) which performs a logical-first comparison + `..`-traversal detection + canonical fallback, so symlinked subdirectories *inside* the workspace (e.g. `docs/personal -> D:\Personal\…`) keep working while genuine escapes are rejected. **MAJOR-11 (`xray_edit` accepts paths outside `--dir`) is intentionally NOT addressed**: editing files outside `server_dir` is a documented `xray_edit` feature (see tool description in `src/mcp/handlers/mod.rs`: "Works on any text file (not limited to --dir). Accepts absolute or relative paths") and the e2e suite (`docs/e2e/mcp-fast-edit-tests.md`) verifies this behavior. The asymmetry between `xray_edit` (intentionally unrestricted) and the read-only / index-building tools (workspace-bound) is by design — the former edits files an LLM/operator already has on disk, the latter persist artifacts that can leak workspace topology. **Tests**: 1 new regression test — `test_xray_fast_rejects_outside_server_dir` in `src/mcp/handlers/handlers_tests_fast.rs`. 1 pre-existing test that pinned the old (unsafe) behavior was updated: `test_xray_fast_outside_dir_still_builds_index` was renamed to `test_xray_fast_outside_dir_is_rejected` and now asserts the error response and that no extra `.file-list` file is persisted. All 1912 unit tests pass.

- **Synchronous reindex after `xray_edit` — eliminates the 500ms FS-watcher race window** (user story: `docs/user-stories/todo_approved_2026-04-19_xray-edit-sync-reindex.md`) — `xray_edit` now triggers an in-process reindex of the written file(s) immediately after a successful write, so a follow-up `xray_grep` / `xray_definitions` / `xray_callers` / `xray_fast` call sees the new content with zero latency. Previously the response returned as soon as the file was written, leaving the inverted index and definition index stale until the FS watcher's 500ms debounce timer fired (`src/mcp/watcher.rs::process_batch`). Within that window, search tools returned outdated results — a long-standing UX trap, especially in code-edit-then-search workflows. **Implementation**: extracted the watcher's batch-processing core into `pub(crate) fn reindex_paths_sync(index, def_index, dirty, removed, extensions) -> ReindexStats` in `src/mcp/watcher.rs` (88 lines, reuses the same `update_content_index` / `update_definition_index` helpers as the watcher → identical semantics, zero behavioral drift). New `classify_for_sync_reindex(canonical_server_dir, server_extensions, resolved) -> Option<&'static str>` in `src/mcp/handlers/edit.rs::172` returns `Some("outsideServerDir" | "extensionNotIndexed" | "insideGitDir")` for files that must NOT be sync-indexed (would pollute scope, not in `--ext` filter, or under `.git/`), or `None` to proceed with reindex. `read_and_validate_file` extended to return `(PathBuf, String, &'static str, bool file_existed)` so the handler can correctly emit `fileCreated` / `fileListInvalidated` flags. `handle_single_file_edit` calls `reindex_paths_sync` once after the write; `handle_multi_file_edit` batches all eligible files into ONE call after Phase 3b → write-lock is held for ~1ms total, not N times. **New response fields** (only on real writes — `dryRun: true` omits ALL of them): `contentIndexUpdated: bool` (true if inverted index was refreshed), `defIndexUpdated: bool` (true if definition index was refreshed; always false when server runs without `--definitions`), `fileListInvalidated: bool` (true when a new file is created — the `xray_fast` file-list cache is marked dirty via `ctx.file_index_dirty.store(true)` and rebuilt lazily on the next `xray_fast` call), `reindexElapsedMs: string` (e.g. `"0.42"` — wall-clock cost of the reindex; multi-file edits report this once at `summary.reindexElapsedMs`), `skippedReason: string` (one of the three classification reasons above when reindex was skipped — file is still written, only the index update is skipped), `reindexWarning: string` (only set when one of the index locks is poisoned — message reassures the caller that the FS watcher will reconcile within 500ms), `fileCreated: true` (set on new files, in addition to the existing `diff` field). Multi-file responses report per-file `contentIndexUpdated` / `defIndexUpdated` / `fileListInvalidated` / `skippedReason` and a single `summary.reindexElapsedMs`. **Concurrent safety**: `reindex_paths_sync` uses the same non-blocking RwLock pattern as the watcher (parse outside the lock, swap under the write lock). A concurrent stress test (20 edits parallel with continuous `xray_grep` reads, 5-second deadlock deadline) verifies no deadlock under contention. **Backward compatibility**: 142 existing `edit_tests.rs` tests pass without modification — they use a default `HandlerContext` with empty `server_ext`, which causes `classify_for_sync_reindex` to return `Some("extensionNotIndexed")` and skip reindex entirely (the new fields default to `false` / are absent). 19 new tests added: 9 unit tests for `reindex_paths_sync` (existing/new/outside-ext/git-dir/idempotent/no-def-index/with-def-index/empty/removed) in `src/mcp/watcher_tests.rs`, plus 9 unit tests in `src/mcp/handlers/edit_tests.rs` (`test_sync_reindex_response_includes_fields_on_real_write`, `test_sync_reindex_dry_run_omits_reindex_fields`, `test_sync_reindex_file_created_invalidates_file_list`, `test_sync_reindex_existing_file_does_not_invalidate_file_list`, `test_sync_reindex_extension_not_indexed_is_skipped`, `test_sync_reindex_outside_server_dir_is_skipped`, `test_sync_reindex_multi_file_summary_has_reindex_elapsed_ms`, `test_sync_reindex_multi_file_mixed_skipped_reasons`, `test_sync_reindex_concurrent_edit_and_grep_no_deadlock`). Two follow-up bugs caught during the in-test self-review (round 2): (1) `HandlerContext::default()` initializes `file_index_dirty` to `true` (intentional — means "needs initial scan"), so two new tests had to explicitly reset the atomic to `false` before observing whether the handler set it back to `true` (the old assertions assumed default `false` and panicked); (2) in the multi-file mixed test, both edits in the batch now use `skipIfNotFound: true` because each edit is applied to ALL files in the batch (a `GoodA` edit cannot find that text in `bad.txt`). All 1902 unit tests + N E2E tests pass.

- **`lineRegex` parameter for `xray_grep` — true line-anchored regex search** — Added a new `lineRegex: bool` parameter to `xray_grep` that performs line-by-line regex matching on raw file content with `multi_line=true` flag, eliminating a long-standing UX trap with the existing `regex` parameter. Background: the default `regex` mode matches against tokenized index entries (alphanumeric+underscore tokens only), so common patterns like `^## ` (markdown headings), `^pub fn ` (Rust signatures), `^\s*\[Test\]` (C# attributes), or `\}$` (end-of-line braces) silently return 0 results — `^`/`$` anchor to token boundaries (always false at the start of an indexed token) and patterns containing whitespace or punctuation cannot match any single token. LLMs hitting this consistently fell back to built-in `search_files` (XRAY_POLICY violation). The new `lineRegex=true` (1) auto-enables `regex=true` and disables `substring`, (2) compiles each comma-separated pattern with `regex::RegexBuilder::multi_line(true).build()` so `^`/`$` anchor to line boundaries, (3) preserves significant whitespace inside patterns (no `.trim()` — `'^## '` ≠ `'^##'`, the former matches only level-2 headings while the latter would also match level-3+), (4) reuses the existing `passes_file_filters` pre-filter (`ext`/`dir`/`file`/`exclude*`) and the `build_line_content_from_matches` formatter for `showLines`/`contextLines`, (5) is mutually exclusive with `phrase=true`. Implementation in `src/mcp/handlers/grep.rs::handle_line_regex_search` (~160 lines), dispatched from `handle_xml_grep` after `phrase` and before token regex/normal paths. Existing token-regex behavior is unchanged. The grep response hint now suggests `lineRegex=true` with a concrete example when token regex returns 0 results AND the pattern contains `^`/`$`/spaces. Tool schema in `src/mcp/handlers/mod.rs`, parameter examples in `src/tips.rs`, and parameter table in `docs/mcp-guide.md` document the new flag with use cases (markdown headings, function signatures, attribute lookups, line-end anchors). 13 new unit tests in `src/mcp/handlers/handlers_tests_line_regex.rs` cover: caret anchor, dollar anchor, multi-pattern OR, multi-pattern AND, ext/dir/file scoping, no-matches, count-only, showLines, mutex with phrase, auto-enable regex, invalid pattern. New E2E test `T-LINE-REGEX-MD grep-line-regex-markdown-headings` in `e2e-test.ps1` validates end-to-end behavior over MCP JSON-RPC: `terms='^## '` on a markdown fixture matches exactly 2 level-2 headings (NOT `### Subsection` — proves whitespace preservation; NOT inline `## mention` — proves line-anchoring). Note: not yet exposed via CLI flag — `xray serve` MCP only for now (CLI grep uses a separate token-only code path; CLI line-regex would require a parallel `cmd_grep_line_regex` and is deferred). All 1884 unit tests + 69 E2E tests pass.



- **XML on-demand parsing — Phase 2 hardening and extension set expansion** (code review: `docs/code-reviews/review-2026-04-17-xml-on-demand.md`) — Followed up on the Phase 1 on-demand XML parser with a full Phase 2 round of structural hardening and documentation. Walker rewrite in `src/definitions/parser_xml.rs`: (1) **WALKER-1** — ancestry tracking moved from per-level `Vec<String>` clone to a persistent push/pop stack inside a new `WalkCtx` struct; signature materialization now clones the stack once per emitted definition instead of once per tree level. (2) **WALKER-2** — when tree-sitter-xml cannot recover an element name from a malformed `element` node (unterminated tag, junk before opening angle bracket), the walker now records a `parseWarnings` entry and still recurses into children, so nested well-formed elements are no longer silently dropped. (3) **WALKER-3** — new `MAX_RECURSION_DEPTH = 1024` tripwire with a well-formed warning message (`"XML nesting exceeded N levels; subtree at line L truncated."`) protects against adversarial deeply-nested inputs without stack-overflow. (4) **WALKER-7** — `extract_text_content` now early-exits on the first child element/EmptyElemTag, so block elements no longer pay the cost of a full CharData sweep. Non-fatal issues are surfaced via a new `ParseResult { definitions, warnings }` struct and the `parse_xml_on_demand_with_warnings()` entry point (the old `parse_xml_on_demand() -> Vec<XmlDefinition>` is preserved for backward compatibility). Handler refactor: `handle_xml_name_filter` (~270 lines) decomposed into `classify_matches`, `build_result_buckets`, `assemble_promoted_results`, and `attach_body` for readability; a new `SourceLines` helper caches the `source.lines()` iterator (`MINOR-4`) so multiple body extractions inside a single request no longer re-split the file. All XML-specific handler logic (~550 lines) extracted from `src/mcp/handlers/definitions.rs` into a new dedicated module `src/mcp/handlers/xml_on_demand.rs` with four entry points (`try_intercept`, `handle_contains_line`, `handle_name_filter`, `hint_for_xml_extension`). Every response now includes a `summary.parseWarnings` array so LLM callers can detect and surface "results may be incomplete". **Extension set expanded** beyond the Phase 1 defaults: added `vcxproj`, `vbproj`, `fsproj`, `nuspec`, `vsixmanifest`, `appxmanifest` (the full list is now `xml, config, csproj, vbproj, fsproj, vcxproj, props, targets, nuspec, vsixmanifest, manifestxml, appxmanifest, resx`). Documentation: new `### XML On-Demand Parsing` section in `docs/mcp-guide.md` under `xray_definitions` documenting supported extensions, parameter behavior, response shape, limitations (entity escapes NOT decoded, CDATA preserved verbatim, namespaces kept as literal prefixes, 1024-level depth cap, whole-file memory model), and "when to prefer xray_grep" guidance. 8 new regression tests in `src/definitions/definitions_tests_xml.rs` (`test_walker_malformed_recursion`, `test_warnings_empty_on_wellformed`, `test_deeply_nested_no_stack_overflow`, and 5 tests for the new extensions). All 1827 unit tests + 68 E2E tests pass.

### Internal

- **Track `Cargo.lock` in git for reproducible binary builds** — Removed `Cargo.lock` from `.gitignore` and committed the current lockfile. **Rationale**: the Cargo Book explicitly recommends tracking `Cargo.lock` for **binary** crates (executables, CLI tools, servers) to guarantee reproducible builds — every developer, CI job, and `cargo install` consumer resolves the exact same transitive dependency graph. The previous setup (lockfile ignored) followed the **library** pattern, which is incorrect for xray — xray is a binary crate shipped as `xray.exe` (MCP server + CLI). Consequences of the old setup that are now fixed: (1) different contributors could build with different transitive dependency versions leading to "works on my machine" drift; (2) `cargo audit` on CI would run against whatever `cargo update` resolved at job time rather than the exact versions any given contributor tested; (3) security-relevant dependency bumps (e.g., `lz4_flex 0.11.5` → `0.11.6` below) could not be propagated through the repo — they existed only in each contributor's local lockfile. The lockfile will change frequently via routine `cargo update` / `cargo add`; that is expected for binary crates and the noise is a fair cost for reproducibility.

- **`cargo audit` security pass for tree-sitter-xml 0.7** — Ran `cargo audit` as part of the XML on-demand hardening review to verify the new dependency does not introduce vulnerabilities. Result: **zero** new advisories from tree-sitter-xml 0.7 or its transitive tree. Pre-existing baseline advisories (addressed by the tracked lockfile above): **RUSTSEC-2026-0041 (HIGH, 8.2)** on `lz4_flex 0.11.5` — **FIXED** in this PR via `cargo update -p lz4_flex` → `0.11.6` (now propagated through the committed `Cargo.lock`); `bincode 1.3.3 unmaintained` (RUSTSEC-2025-0141) and `rand 0.9.2 unsound` (transitive via proptest, RUSTSEC-2026-0097) remain tracked for a future dependency-maintenance pass — these need upstream crate updates or a `Cargo.toml` version bump and are out of scope for a single-file-parser PR. All 1827 unit tests + 68 E2E tests pass.

### Internal

- **XRAY_POLICY symmetry for read/search/edit — tool-name-agnostic edit rule, Q3 pre-flight, MISCONCEPTION ALERT, TERMS block** (user story: `todo_approved_2026-04-17_xray-edit-policy-symmetry.md`) — Tightened the XRAY_POLICY edit rule in `src/tips.rs::render_instructions()` to match the severity of the `.rs` read rule. The root cause was asymmetric framing: `NEVER READ .rs FILES DIRECTLY` read as a hard ban, while `NEVER USE apply_diff ... when xray_edit is available` read as a soft preference — LLMs habitually chose built-in edit tools for non-`.rs` files (`.md`, `.toml`, `.json`), assuming `xray_edit` was limited to indexed extensions. Changes: (1) added a `=== TERMS ===` definitions block at the top of the policy declaring `"xray tools"` and `"your built-in tools"` so the rest of the policy can speak tool-name-agnostically (portable across Roo / Claude Desktop / Cursor / GitHub Copilot / Cline); (2) rewrote the edit rule to lead with `NEVER USE your built-in edit tools for EDITING existing text files. ALWAYS use xray_edit — regardless of file extension. xray_edit works on ALL text files, NOT only on indexed extensions. ... xray_edit operates on BYTES, not on AST.`, followed by a `MISCONCEPTION ALERT` quoting the exact wrong pattern (`"this file is not indexed — I'll use my built-in edit tool" — WRONG`), a `DECISION TRIGGER`, and explicit `EXCEPTIONS` for creating new files, full-file rewrites >200 lines, and binary/byte-exact preservation; (3) redesigned `MANDATORY PRE-FLIGHT CHECK` into a symmetric Q1/Q2/Q3 (Q1 intent, Q2 file scope addressing READ/SEARCH/EDIT separately, Q3 justification enumerating valid/invalid reasons) with explicit `ENFORCEMENT` ("omitting the <thinking> block is itself a violation") and a `SELF-AUDIT HOOK` for after-the-fact recovery; (4) added a `COST REALITY` example for 8-block built-in patch/diff vs 1-call atomic `xray_edit(8 edits)` (8x fewer round-trips, zero whitespace risk); (5) added two `ANTI-PATTERNS` against extension-based edit-tool selection. All three `NEVER ...` blocks (read/search/edit) remain as separate sections but now share a symmetric severity tone. 14 new unit tests in `src/tips_tests.rs` (`test_instructions_has_terms_block`, `test_instructions_terms_block_before_critical_override`, `test_instructions_edit_rule_is_tool_name_agnostic`, `test_instructions_edit_rule_has_misconception_alert`, `test_instructions_edit_rule_has_exceptions`, `test_instructions_preflight_has_q3_justification`, `test_instructions_preflight_q1_q2_q3_symmetric`, `test_instructions_anti_pattern_extension_based_edit`, `test_instructions_cost_reality_has_multiblock_example`, `test_instructions_symmetric_severity_across_operations`, `test_instructions_no_hardcoded_builtin_names_in_edit_rule`, `test_instructions_edit_rule_works_without_def_extensions`, `test_instructions_terms_block_always_present`, `test_instructions_preflight_invalid_reasons_is_extension_agnostic`, `test_instructions_habit_clause_is_coherent`) verify TERMS presence/order, tool-name-agnostic wording, MISCONCEPTION ALERT + EXCEPTIONS, Q3 + ENFORCEMENT + SELF-AUDIT, and symmetric severity across operations. `build_policy_reminder` in `src/mcp/handlers/utils.rs` unchanged — the short reminder keeps its compact form. Backward-compatible with Opus 4.6; expected to reduce edit-tool drift on Opus 4.7+ (measurable via `scripts/analyze-transcript.ps1`). Self-review (2026-04-17) caught two hidden bugs in the initial Q3 `Invalid reasons` line: (a) a hardcoded `.rs` fragment (`'this is not a .rs file so xray probably doesn't apply'`) that broke the extension-agnostic contract for non-Rust servers, and (b) a malformed dangling suffix (`, Just habit / familiarity -> UNJUSTIFIED.`) where the habit phrase was tacked onto the quoted examples list instead of forming a coherent standalone clause. Both were fixed to `'this file extension is not indexed so xray probably does not apply to editing' — these are all UNJUSTIFIED. Just habit / familiarity is NEVER a valid reason.`, with regression tests `test_instructions_preflight_invalid_reasons_is_extension_agnostic` (asserts no `.rs` hardcoding in policy text when rendered for non-Rust extensions) and `test_instructions_habit_clause_is_coherent` (asserts the habit clause ends with `NEVER a valid reason` and the old broken fragment is absent).


- **Intent-first XRAY_POLICY — INTENT -> TOOL MAPPING, MANDATORY PRE-FLIGHT CHECK, COST REALITY, intent-aware policyReminder** — Expanded `render_instructions()` in `src/tips.rs` with three new positive-framing sections to address intent-first tool-selection failures observed in Claude 4.7 sessions (~15% xray / ~85% built-in baseline, 19 policy violations per session): (1) `INTENT -> TOOL MAPPING` — compact intent→tool lookup placed AFTER `CRITICAL OVERRIDE` and BEFORE `TASK ROUTING`, so intent-first models see it before reaching NEVER-rules; (2) `MANDATORY PRE-FLIGHT CHECK` — Q1/Q2/Q3 questions forcing a conscious justification in `<thinking>` before any built-in tool call, with explicit "habit/familiarity → UNJUSTIFIED" rule; (3) `COST REALITY` — measured token/round-trip ratios (5x, 24x, 3x fewer) instead of abstract prohibitions. `ANTI-PATTERNS` trimmed by ~3 rows (removed entries duplicating new sections). `STRATEGY RECIPES` trimmed from 7 recipes to top-3 (Architecture Exploration, Call Chain Investigation, Stack Trace / Bug Investigation); the remaining four recipes remain available via `xray_help` (render_json/render_cli iterate the full `strategies()` list). `build_policy_reminder` in `src/mcp/handlers/utils.rs` gained one `INTENT->TOOL:` oneliner (~200 chars, ~50 tokens per response) for re-entrancy between tool calls — existing policyReminder reinforcement argument applies. Existing NEVER-rules, TASK ROUTING, RESPONSE HINTS, ERROR RECOVERY, Git tools sections unchanged (backward-compatible with Opus 4.6 which already handles NEVER-rules correctly). 7 new unit tests (`test_instructions_has_intent_mapping`, `test_instructions_has_preflight_check`, `test_instructions_has_cost_reality`, `test_instructions_section_order`, `test_instructions_strategy_recipes_trimmed`, `test_build_policy_reminder_has_intent_oneliner`, `test_build_policy_reminder_intent_oneliner_without_extensions`) + updated `test_render_instructions_contains_key_terms` (Roo-specific-names rule narrowed to `list_code_definition_names` only, since built-in tool names are now legitimately listed in PRE-FLIGHT CHECK). All 1793 unit tests + 68 E2E tests pass.

- **Phase 2: Default-refactor for CLI Args structs** — Added `#[derive(PartialEq)]` and `impl Default` to all 5 CLI Args structs (`IndexArgs`, `ContentIndexArgs`, `ServeArgs`, `FastArgs`, `GrepArgs`) in `src/cli/args.rs`. The `Default` impls mirror the clap `default_value` attributes, locked in by 5 new drift-tests in `args_defaults_tests` module comparing `T::default()` to `T::parse_from([...])` (catches future drift between `Default` and clap defaults). Test code across `src/main_tests.rs`, `src/index_tests.rs`, `src/mcp/handlers/handlers_tests_fast.rs`, `src/mcp/handlers/handlers_tests_grep.rs`, `src/mcp/handlers/definitions_tests.rs` replaced ~60 struct literals with `..Default::default()` — reduces future field-addition churn from ~60 sites to 1 site per struct. Production code (`serve.rs`, `handlers/mod.rs`, `handlers/fast.rs`, non-test code in `cli/mod.rs`) retains explicit field literals for compiler-enforced conscious field assignment. All 1786 unit tests (was 1781 — +5 drift tests) + 68 E2E tests pass.

### Bug Fixes

- **`--respect-git-exclude` silently dropped on index rebuild** — The `--respect-git-exclude` flag on `xray serve` was only honored during the initial content-index build. Any subsequent rebuild path silently reverted to `respect_git_exclude=false`, meaning files listed in `.git/info/exclude` leaked back into the index after `xray_reindex`, workspace switch (via `roots/list` or manual `xray_reindex dir=new`), the MCP file-list auto-rebuild, or the CLI stale-index auto-rebuild for `xray fast` / `xray grep`. The flag is now propagated through the MCP and CLI rebuild paths described below. (**Update 2026-04-23**: this PR's wording of "end-to-end" was overstated — five additional walker sites in the watcher / incremental / definitions builders were still hardcoded to `git_exclude(false)` and have been fixed in the follow-up Bug Fix entry above. See `docs/bug-reports/2026-04-23_consolidated-fix-plan.md` Bug 4.)
  - `HandlerContext` gained a `respect_git_exclude: bool` field, populated from `ServeArgs.respect_git_exclude` at server start. All 5 MCP rebuild call-sites (`mod.rs` reindex × 2, workspace switch background build, `fast.rs` auto-rebuild × 2) now read from `ctx.respect_git_exclude` instead of hardcoded `false`.
  - `FastArgs` and `GrepArgs` gained `--respect-git-exclude` flags (default `false`, matching `IndexArgs` / `ContentIndexArgs` / `ServeArgs`). All 4 CLI auto-rebuild call-sites in `cmd_fast` and `load_grep_index` now read from `args.respect_git_exclude`.
  - The only remaining hardcoded `false` is in the hidden test helper `cmd_test_create_stale_index` (E2E test utility), with an explicit comment documenting the intent.
  - 8 new regression tests: CLI parser tests for `FastArgs`, `GrepArgs`, `ServeArgs` (default + flag set) and `HandlerContext::default()` / field-settable tests. All 1781 unit tests pass.

### Features

- **Symlink support and `.git/info/exclude` handling** — Three changes to improve indexing of symlinked directories and locally-excluded files:
  1. **`follow_links(true)`** — All 7 `WalkBuilder` instances now follow directory symlinks. Files accessible through symlinks (e.g., `docs/personal` → `ai-boosters/repos/<repo>/docs/personal`) are indexed by all three indexes (content, definitions, file-list) and the file watcher.
  2. **`.git/info/exclude` not respected by default** — `git_exclude(false)` is now the default for all walkers. Files listed in `.git/info/exclude` (personal notes, local configs) are indexed. `.gitignore` is still respected (node_modules, bin, obj are excluded). Rationale: `.gitignore` contains project-level build artifacts; `.git/info/exclude` contains user's local files they want to search.
  3. **`--respect-git-exclude` CLI flag** — New opt-in flag for `IndexArgs`, `ContentIndexArgs`, and `ServeArgs`. When set, restores the old behavior of respecting `.git/info/exclude`. Default: `false`.
  - Circular symlinks are safe — the `ignore` crate handles cycle detection via inode tracking.
  - Propagation through all rebuild paths (MCP reindex, workspace switch, CLI auto-rebuild) was added in the 2026-04-17 Bug Fix entry above.
  - 2 new symlink unit tests. All 1773 unit tests + 68 E2E tests pass.

- **Improved `phrase` parameter discoverability in `xray_grep`** — Updated tool schema description and `xray_help` tips to explicitly document that `phrase=true` performs literal string matching on raw file content, including XML tags, angle brackets, and other punctuation without escaping. Added XML example (`<MaxRetries>3</MaxRetries>`). This prevents LLMs from falling back to built-in search tools when searching XML/config content. Bumped `XRAY_HELP_MIN_RESPONSE_BYTES` from 32KB to 48KB to prevent response truncation with longer descriptions. New test: `test_phrase_postfilter_xml_full_tag`.

### Features

- **`xray_edit` flex-matching for markdown table separators** — When `xray_edit` Mode B (text-match) fails to find an exact match and falls through to Step 4 (flex-space matching), markdown table separator lines are now handled specially. Previously, separator rows like `|---------|-------------|` were treated as a single non-whitespace token (no spaces to flex), so searching for `|---|---|` would fail if the file had different dash counts. Now, `search_to_flex_pattern()` detects separator lines (characters from `{|, -, –, —, :, space, tab}` with at least one pipe and one dash) and generates a regex that preserves column count but allows flexible dash/colon/space counts between pipes. Also recognizes en dash (U+2013) and em dash (U+2014) to handle LLM/auto-formatting substitutions. The cascade order (exact → trim trailing WS → trim blank lines → flex-space) is unchanged — exact matches are always preferred. 4 new integration tests + unit test extensions. All 1770 unit tests pass.

### Bug Fixes

- **`ageHours` in `xray_info` showed stale value after reconciliation and watcher updates** — `ageHours` in the MCP `xray_info` response was computed from `created_at`, which was set only during initial index build and never updated after reconciliation or incremental watcher updates. This caused `ageHours` to show values like 579h even though in-memory data was freshly reconciled. Fix: `created_at` is now updated after reconciliation (using `walk_start` — the time when filesystem walk began, not `now()` at the end — to avoid a race condition where files modified during the tokenization phase would be missed by the next reconciliation) and after incremental watcher batch updates (using `now()` — safe because fsnotify detects subsequent changes). No-change reconciliation does NOT update `created_at`. Also fixes CLI `is_stale()` which uses the same field. 4 existing tests updated with `created_at` assertions. Modified files: `src/mcp/watcher.rs` (reconcile_content_index, update_content_index, update_definition_index), `src/definitions/incremental.rs` (reconcile_definition_index, reconcile_definition_index_nonblocking).

### Bug Fixes

- **Workspace switch does not update directory-bound resources** — Fixed 3 bugs (P0+P1+P2) where workspace switch (via `roots/list` or `xray_reindex dir=new`) left definition index, file watcher, and git cache pointing at the old directory. LLM got 0 results from `xray_definitions` without error, silently falling back to `read_file` (10x slower). Root causes and fixes:

  **Pre-fix (P0 blocker): Separated `ready` and `building` flags** — `content_ready`/`def_ready` flags served dual purpose: "index available" AND "no concurrent build". After workspace switch, `ready=false` blocked `xray_reindex` with "already building" even though no build was running (deadlock). Fix: added separate `content_building`/`def_building` `AtomicBool` flags with `compare_exchange` for concurrent build protection. Removed `xray_reindex`/`xray_reindex_definitions` from `requires_content_index`/`requires_def_index` guards. 3 new unit tests (not-blocked-when-not-ready, blocked-when-building, def-blocked-when-building).

  **Bug 1 (P0): Definition index not reloaded on workspace switch** — `handle_xray_reindex` only rebuilt content index. Definition index stayed empty from the old workspace. Fix: cross-load definition index from cache on workspace switch; if no cache, start background build. Mirror fix in `handle_xray_reindex_definitions` (cross-loads content index). Response includes `defIndexAction`/`contentIndexAction` field.

  **Root fix (P0): Don't index Unresolved workspace** — `determine_initial_binding` was called AFTER index building in `cmd_serve`. When CWD was VS Code install dir (no source files), empty indexes were built and `ready=true` masked the problem. Fix: moved `determine_initial_binding` BEFORE index building. When `Unresolved`: skip content/def index build, watcher, git cache. Leave `ready=false`.

  **Fix B (P0): Reset ready flags on roots/list** — `handle_pending_response` set `ws.status=Reindexing` but didn't reset `content_ready`/`def_ready`. Old indexes remained "ready" for queries, returning stale results. Fix: reset both flags when workspace changes via `roots/list`.

  **Bug 2 (P1): File watcher not restarted** — Watcher bound to startup directory, never restarted on workspace switch. Fix: added generation counter (`AtomicU64`) to watcher. On workspace switch, increment generation → old watcher exits on next timeout, new watcher starts for new directory. Supports unlimited sequential workspace switches.

  **Bug 3 (P2): Git cache stale after workspace switch** — Git cache built once at startup for the original directory. Fix: clear cache + start background rebuild for new workspace in `handle_xray_reindex`.

  Modified files: `src/mcp/handlers/mod.rs` (HandlerContext fields, dispatch guards, cross-load logic, watcher restart, git cache rebuild), `src/cli/serve.rs` (early binding, skip-unresolved, building flags), `src/mcp/server.rs` (ready flag reset), `src/mcp/watcher.rs` (generation-based stop). All 1766 unit tests + 68 E2E tests pass. 0 warnings.

- **Unused imports `IndexDetails` and `IndexMeta` in `info.rs`** — Removed two unused imports that produced a compiler warning.

### UX — Copy-pastable actual content in high-similarity error hints (2026-04-25)

- When `xray_edit` Mode B search fails with similarity ≥ 90%, the error now includes the full actual text from the file (up to 800 bytes) prefixed with `Actual content (copy-pastable):`. This lets the caller fix their `search` string in one shot without re-reading the file.

### UX — Canonical examples in `xray_edit` error hints (2026-04-25)

- Every top-level parameter rejection (`files`, `batch`, `targets`, `changes`, `hunks`, `patches`, `diff`, typos) now appends copy-pastable canonical examples for both Mode A (line-range) and Mode B (text-match).
- Constants `CANONICAL_MODE_A_EXAMPLE` / `CANONICAL_MODE_B_EXAMPLE` live in `tips.rs` as single source of truth, shared by error hints and the new per-tool `xray_help`.

### Feature — Per-tool `xray_help { tool: "xray_edit" }` (2026-04-25)

- `xray_help` now accepts an optional `tool` parameter returning a focused reference card (<8KB) for a single tool.
- For `xray_edit`, the card includes `canonicalExamples` with both mode shapes.
- Unknown tool name returns an error listing all valid tool names.

### Bug Fixes — `xray_edit` brace-balance heuristic skipped on prose extensions (2026-04-25)

- **Symptom** — `xray_edit` calls on `.md` / `.txt` / `.rst` / `.adoc` files routinely produced `braceBalanceWarnings` for unbalanced parentheses in English prose ("e.g. ...", "(see X)", smiley-like constructs). The heuristic counted bytes in the diff, agnostic to language structure.
- **Impact** — False positives trained agents to ignore `braceBalanceWarnings` entirely, weakening the signal on real source-file edits where the warning IS meaningful.
- **Fix** — `apply_edits_to_content` now skips `brace_balance_warnings` when the target file's extension is in a small prose-extension set (`md`, `markdown`, `txt`, `rst`, `adoc`, `asciidoc`). `.tex` is intentionally NOT in the list — LaTeX uses `{}` structurally (command arguments, environments) and unbalanced curly braces there are real bugs. `.html`/`.xml` also stay out: they routinely host inline JS/templates with structural braces.
- **Tests** — Two new tests in `src/mcp/handlers/edit_tests.rs`: `test_brace_balance_no_warning_on_prose_extensions` (loops over the prose-skip list, including upper-case `MD`) and `test_brace_balance_still_warns_on_source_extensions` (counter-test pinning `.rs` behaviour). Five existing brace-balance tests migrated to a new `create_temp_source_file` helper (`.rs` extension) — they were incidentally using `.txt`, which is now silenced.

### Bug Fixes — Symlinked subdirectory support across MCP path checks (2026-04-20)

- **Symptom** — `xray_edit`, `xray_fast`, and `xray_grep` invoked against a symlinked subdirectory under the workspace root (e.g., `docs/personal` → `D:\Personal\…`) returned `skippedReason: "outsideServerDir"`, `dir_is_outside`, `"directory is outside workspace"`, or empty result sets — even though the indexer correctly walked the symlinked tree and stored entries under their logical paths.
- **Root cause** — Asymmetry between indexer and downstream MCP-tool path checks. The indexer uses `WalkBuilder::follow_links(true)`, which traverses symlinks but reports **logical** paths under the workspace root. Five downstream sites called `std::fs::canonicalize()` for comparison, which on Windows resolves symlink targets (and adds `\\?\` UNC prefix). The canonical real path of a symlinked subdir lies outside the workspace root → false rejection / mismatched filter prefix.
- **Fix** — Logical-first comparison everywhere, with canonical fallback only for genuine edge cases (8.3 short names, `..` traversal validation, root equality):
  - **New helper `code_xray::is_path_within(path, root)`** (`src/lib.rs`) — does logical (clean_path-based, case-insensitive) prefix comparison first, falls back to canonicalization only when the logical check fails. Includes `..` traversal protection.
  - **`classify_for_sync_reindex`** (`src/mcp/handlers/edit.rs`) — uses `is_path_within` instead of `canonicalize` + prefix-check. Fixes `xray_edit` returning `outsideServerDir` for symlinked targets.
  - **`dir_is_outside`** (`src/mcp/handlers/fast.rs`) — uses `is_path_within`. Fixes `xray_fast` rejecting symlinked subdirs.
  - **`validate_search_dir`** (`src/mcp/handlers/utils.rs`) — uses `is_path_within`. Fixes `xray_grep` and other tools that share the search-dir validator.
  - **`resolve_dir_to_absolute`** (`src/mcp/handlers/utils.rs`) — refactored to logical-only resolution (no canonicalize). Eliminated the previous `build_logical_absolute_path` near-duplicate. This fix was necessary because the function ran *before* `is_path_within`, so a canonicalized output would have rendered the fast.rs / utils.rs fixes ineffective.
  - **`subdir_entry_filter`** (`src/mcp/handlers/fast.rs`) — refactored to build the prefix filter from `code_xray::clean_path` (logical) instead of `canonicalize`. A canonical-equivalence check is preserved **only** for the boolean "is `dir` ≡ workspace root?" decision (so `dir="."` against an absolute `index.root` still resolves to "no filter"); the filter prefix itself remains logical, so symlinked subdirs (whose canonical paths differ from the root) correctly fall through to a logical prefix filter that matches indexed entries.
- **Tests** — 9 new regression tests using `#[cfg(windows)] std::os::windows::fs::symlink_dir`:
  - 7 in Phase 1 (`is_path_within` + the 3 site fixes).
  - 2 in Phase 2 (`test_resolve_dir_to_absolute_through_symlinked_subdir` in `utils_tests.rs`, `test_xray_fast_subdir_filter_through_symlinked_subdir` in `handlers_tests_fast.rs`).
- **Verification** — Full unit suite: **1911 passed, 0 failed**. E2E (`pwsh -File .\e2e-test.ps1`): **79 passed, 0 failed**. Existing test `test_xray_fast_max_depth_server_dir_mismatch` was preserved by the canonical-equivalence fallback in `subdir_entry_filter`.

### Internal — Regression Tests for Complexity Refactoring (2026-04-19)

- **Added 16 regression tests** for the cyclomatic/cognitive complexity refactoring on branch `tech-debt-fixes` (refactor of `apply_text_edits`, `build_caller_tree`/`build_callee_tree`, `handle_xray_fast`, `cmd_serve`, `handle_xray_reindex_inner`).
  - **P1 (9 tests)** — Each verified to FAIL on a deliberately-broken version of the code under test, then to PASS once the bug is reverted (true regression coverage, not just code-shape coverage):
    - `src/mcp/handlers/edit_tests.rs::retry_cascade_tests` (5): `apply_text_edits` 4-stage retry cascade — Step 2 (strip trailing WS), Step 3 (trim blank lines), Step 4 (flex regex), warning emission, and overflow wording.
    - `src/mcp/handlers/callers_tests_additional.rs::builder_state_tests` (4): `CallerTreeBuilder` invariants — `tests_found.push` for impact analysis, `visited` set deduplication, body-budget early-return, and absolute-line marker indexing.
  - **P2 (7 tests)** — Plumbing/unit-level coverage for the remaining refactored helpers:
    - `src/mcp/handlers/fast.rs::fast_unit_tests` (3): `SearchContext` `is_wildcard` propagation, `dirsOnly`/`filesOnly` mutual-exclusion guard, `format_and_sort_results` `maxResults=0` (unlimited) behavior.
    - `src/mcp/handlers/handlers_tests_workspace.rs` (3, new file): `rollback_workspace_state` restores all four mutable `WorkspaceBinding` fields, `cross_load_definition_index` no-op when `def_index = None`, `handle_xray_reindex_inner` rejects switches in `PinnedCli` mode without mutating state.
    - `src/cli/serve.rs::serve_format_cache_age_tests` (1): `format_cache_age` boundary correctness at 0/59/60/3599/3600/86399/86400/90000 seconds plus future-timestamp clamping.
- **Test count: 1855 → 1871** (+16). All passing. No production code changes — pure test-only addition.

### Internal — Reindex Handler Symmetry Cleanup (2026-04-19)

- **Extracted `cross_load_content_index` helper** in `src/mcp/handlers/mod.rs` to mirror the existing `cross_load_definition_index`. Previously `handle_xray_reindex_definitions_inner` cross-loaded the content index inline (~70 lines), while `handle_xray_reindex_inner` already used a helper for definition cross-load. Both handlers are now symmetric.
- **Unified rollback in second error path** of both `handle_xray_reindex_inner` and `handle_xray_reindex_definitions_inner`. The in-memory write failure branch previously inlined the rollback logic; now both branches call `rollback_workspace_state(ctx, &previous_dir, old_mode, old_generation)` consistently with the first error path.
- **No behavior change** — pure refactoring for code symmetry and reduced duplication. All 1855 unit tests + 70 E2E tests pass.


### Features / Bug Fixes — Runtime Correctness & Clippy Gate (2026-04-18)

- **P0-1: Worker panic observability** — `ContentIndex` and `DefinitionIndex` now track `worker_panics: usize`, incremented on each worker thread panic during parallel index builds. `xray_info` exposes `workerPanics` and `degraded: true` for any index with panics > 0. Both index versions bumped (`CONTENT_INDEX_VERSION=2`, `DEFINITION_INDEX_VERSION=2`) to force rebuild of old on-disk indexes.
- **P0-2: File rename triggers file-list index rebuild** — `should_invalidate_file_index()` helper in `watcher.rs` now matches `Modify(Name(_))` (inotify rename events on Linux) in addition to `Create`, `Remove`, and `Modify(Any)`. Previously renames were silently dropped.
- **P0-3: Workspace rollback on failed reindex** — `handle_xray_reindex_inner()` now calls `rollback_workspace_state()` on both error paths. Previously a failed `xray_reindex dir=<bad>` left the server bound to the new (invalid) directory.
- **P0-4: Clippy cleanup + CI gate** — Fixed all clippy warnings (`empty_line_after_doc_comments`, `unnecessary_unwrap`, `explicit_counter_loop`, `manual_unwrap_or_default`, `too_many_arguments`). Added `.github/workflows/clippy.yml` — runs `cargo clippy --workspace -- -D warnings` on every push and PR.
- **P0-5: Bounded impact analysis collection** — `build_caller_tree()` with `impactAnalysis=true` previously set `collection_limit = usize::MAX`, scanning ALL postings for popular method tokens. On large indexes (50K+ files), this could cause 10-30 second latency spikes and ~100MB+ temporary memory allocation, blocking the single-threaded MCP server. Fix: capped collection to `min(max_callers_per_level * 20, 5000)`. When cap is hit, `impactAnalysisTruncated: true` + explanatory note are added to the response summary. Both single-method and multi-method handlers surface the truncation flag. For 95% of real queries (with `class=` filter), `parent_file_ids` pre-filtering makes the cap irrelevant. Only affects popular method names without class filter on large repos.

### Bug Fixes — Deleted Files in Git Tools (Parts 1–2, 2026-04-17)

- **`xray_git_history` returned 0 commits for deleted files** — `file_history()` used `git log --follow <path>` which silently returns nothing if `<path>` is not present in the working tree. Files that were ever deleted (even if recreated later under a different inode) lost their history. Fix: split `file_history()` into a `--follow` first-attempt + a no-follow fallback (`run_file_history_query`). The fallback runs only when the first attempt returns 0 commits AND `file_ever_existed_in_git()` confirms the path is known to git, so it doesn't degrade behavior for typo paths. Modified `src/git/mod.rs`. New tests in `src/git/git_tests.rs`: `test_file_history_returns_commits_for_deleted_file`, `test_file_history_returns_empty_for_never_existed_file`.

- **"File not found in git" warning conflated two distinct cases** — Handlers (`handle_git_history`, `handle_git_authors`, `handle_git_activity`) emitted the same `"File not found in git"` warning for both never-tracked paths (real error: typo) and deleted-but-historical paths (not an error: legitimate query). LLMs treated the deleted-file case as failure and retried with raw `git log` calls. Fix: new helper `annotate_empty_git_result` in `src/mcp/handlers/git.rs` consults `file_ever_existed_in_git()` and emits either `warning` ("File never tracked in git: ...") or `info` ("... is not in current HEAD. This is NOT an error"). Replaced 6 validation points across the 3 handlers. Renamed `file_exists_in_git` → `file_exists_in_current_head` to make the semantics explicit (deprecated alias retained for one cycle). Added `file_ever_existed_in_git()` and `list_tracked_files_under()` (single-spawn HashSet builder for batch existence checks). 4 new tests in `src/git/git_tests.rs` covering the new helpers.

### Features — `includeDeleted` parameter on `xray_git_activity` (Part 3, 2026-04-17)

- **Filter activity to deleted files only** — `xray_git_activity` accepts a new optional `includeDeleted: boolean` parameter. When `true`, the result list is post-filtered to files that are NOT in current HEAD — answers "what was deleted in this date range?" in a single call. Without this parameter, LLMs had to fall back to a manual `git log --all --diff-filter=D ...` invocation. Implementation: a single `git::list_tracked_files_under()` spawn builds a `HashSet<String>` once per request, then each result file is checked with O(1) membership lookup — zero scaling cost per result. Both the cache path and the CLI path apply the same filter. Response includes `summary.includeDeleted: true` (echo) and `summary.hint` ("Filtered to deleted files only (NOT in current HEAD)"). Updated tool schemas in `handlers/git.rs`. Tests: `mcp::handlers::tests_git::test_git_activity_include_deleted_default_false`, `test_git_activity_include_deleted_true_sets_field_and_hint`, `test_git_activity_include_deleted_filters_existing_files_in_real_repo`. Documented in `docs/mcp-guide.md` (parameter table + new "Deleted Files Support" section) and `docs/e2e/git-tests.md` (T-DELETED-01..04). E2E: `T-GIT-INCLUDE-DELETED` in `e2e-test.ps1`. Tips updated in `src/tips.rs` with INTENT mappings, a new strategy ("Deleted File Archaeology"), and parameter examples.

### Internal — Policy hardening (Part 4 of deleted-files story, 2026-04-17)

- **System-prompt slimming (6 cuts to `render_instructions`)** — After Part 4 reinforcement additions pushed the token budget from ~2400 to ~2800 tokens, the full system prompt was audited for redundancy and 6 cuts were applied in a single pass:
  1. **TASK ROUTING table removed** — 100% duplicate of the newer `INTENT -> TOOL MAPPING` block. The task-keyed table and the intent-keyed map were covering the same routes with different phrasing; keeping both was pure noise for the LLM. The `task_routings()` helper (and its 3 tests) were also deleted — no other callers. `INTENT -> TOOL MAPPING` remains as the single routing authority.
  2. **COST REALITY slimmed from 6 lines to 1** — the detailed 5x/24x/8x token ratios, atomic-rollback narrative, and `--ext` clarifications were removed from the system prompt. Kept: a single rule-of-thumb line ("xray tools are 3-24x cheaper... 2 built-in calls in a row on the same file = you should have used xray") + a pointer to `xray_help` for measured numbers. Rationale: the numbers are background context, not decision-critical.
  3. **STRATEGY RECIPES inline bodies removed** — the 3 expanded top-recipe bodies (Architecture Exploration / Call Chain Investigation / Stack Trace) were consuming ~200 tokens of step-by-step prose. Replaced with a single reference line pointing at `xray_help`. The full 7-recipe catalog is still delivered via `xray_help` on-demand — `strategies()` is untouched and still drives `render_json`, `render_cli`, and `handle_xray_help`.
  4. **2 duplicate ANTI-PATTERNS removed** — the "NEVER choose a built-in edit tool based on file extension" bullet and the implicit search_files duplicate were already covered more forcefully by the `FILE EDITING DECISION TRIGGER` block ("regardless of file extension" + `MISCONCEPTION ALERT`) and by the dedicated `NEVER USE search_files` block. Kept: extension-based `xray_definitions` anti-pattern (JSON/YAML/MD routing) and the EXAMPLE VIOLATION block from Part 4.
  5. **TERMS block condensed from 8 lines to 3** — the original block had 8 verbose lines explaining that built-in tool names vary across hosts. Condensed to 3 lines that still name both classes of tools and tell the LLM to map by OPERATION TYPE rather than by tool name.
  6. **PRE-FLIGHT Q2 consolidated from 3 lines to 1** — the three separate READ/SEARCH/EDIT sub-questions were repeating the same mapping pattern; consolidated into a single line naming all three operation types with their xray mappings inline ("READ -> xray_definitions if indexed, else built-in OK. SEARCH -> xray_grep. EDIT -> xray_edit on ANY text file..."). All three scopes and the `UNJUSTIFIED` callout are preserved.
  - **Result**: `render_instructions("cs,ts,tsx,sql,rs")` measured at **~2102 tokens** (1577 words, 11440 chars), down from the ~2800-token peak during Part 4 authoring. The test budget is now `approx_tokens < 2250` (with ~150-token headroom) — down from `<3000`. Net savings: ~25% of the system prompt, with zero loss of enforcement signal. All 1830 unit tests + 68 E2E tests still pass (1 E2E test renamed: `T-TASK-ROUTING` -> `T-INTENT-MAPPING`).
  - **Tests updated**: 12 tests in `src/tips_tests.rs` + 1 in `src/mcp/protocol_tests.rs` — each pointed at specific phrases from the old rendered text ("TASK ROUTING", "5x fewer tokens", "[Architecture Exploration]", "Exact names differ per", etc.). Every updated test retains its invariant but now asserts against the slim equivalent (`INTENT -> TOOL MAPPING`, `3-24x cheaper`, `xray_help for the full catalog`, `names vary per host`, etc.). No test was silently deleted — 3 tests that lost their target (`test_task_routings_not_empty`, `test_routing_tool_names_exist_in_definitions`, `test_task_routing_has_non_code_files_entry`) were removed and replaced by updated `test_task_routing_with_definitions` / `test_task_routing_without_definitions` that verify the same gating via `INTENT -> TOOL MAPPING`.


- **`src/tips.rs` — prompt reinforcement against habit-driven built-in tool selection**
  - INTENT → TOOL MAPPING gained 3 new entries for validation intents (`validate/fact-check`, `quick yes/no`, `confirm absence`) — all route to `xray_grep countOnly=true`.
  - ANTI-PATTERNS block gained `EXAMPLE VIOLATION` block naming the most common failure mode (linguistic coincidence: `search_files` matching the word "search") with ROOT CAUSE + PREVENTION guidance.
  - MANDATORY PRE-FLIGHT CHECK gained `PRE-CALL SELF-AUDIT` — a 3-question check BEFORE formulating a built-in call, complementing the existing post-call SELF-AUDIT HOOK.
  - New tip "Trivial task != trivial policy check" — names the "trivial task trap" where LLMs skip pre-flight on seemingly-small tasks.
  - Token budget test raised from <2800 to <3000 to accommodate the additions (~130 words, justified).
  - Source: live session 2026-04-17 where the LLM writing the parent user story used `search_files` instead of `xray_grep` for a code-validation check — meta-observation turned into a policy reinforcement.

- **`src/mcp/handlers/utils.rs` — imperative `policyReminder` rewrite** — `build_policy_reminder` now emits **enforcement-framed** wording instead of passive advice. Every MCP tool response now carries `=== XRAY_POLICY - ENFORCEMENT ===` with four imperative clauses:
  - `REQUIRED:` (not "prefer") for xray_* tools on read/search/edit operations.
  - `NO EXCEPTIONS for 'familiarity', 'habit', 'quick check', or 'just this once'` — explicitly closes the rationalization lanes observed in live sessions.
  - `If about to call a built-in on an indexed file -> STOP` — action verb for pre-call self-audit.
  - `Built-in calls when xray covers the case = protocol error` — frames violations as protocol errors, not style preferences.
  - Per-response VIOLATION clause now names the required tools: `VIOLATION = calling built-in read_file/search_files/apply_diff on files with extensions [X, Y]. REQUIRED: xray_definitions (read), xray_grep (search), xray_edit (edit).`
  - Motivation: during Part 4 authoring the LLM itself violated the policy multiple times despite the old `policyReminder` being present in every response. The old passive wording ("Prefer xray... Check applicability... Use environment tools with justification") was shown to tolerate built-in fallback via the "just this once / trivial task" rationalization lane. The new imperative framing is expected to give a measurable (not revolutionary) +5–15% compliance lift; physical enforcement (custom VS Code mode with fileRegex) remains available as a future Part 5 if needed.
  - New test `test_build_policy_reminder_is_imperative` asserts the presence of `REQUIRED:`, `NO EXCEPTIONS`, `STOP`, `protocol error`, `ENFORCEMENT` AND the absence of the old passive phrasing (`Prefer xray`, `Check xray applicability`, `with explicit justification`) — prevents regression to passive wording.
  - 4 existing `build_policy_reminder` tests updated to the new wording. 1833 unit tests pass (+1 new).

### Security

- **XML on-demand: workspace sandbox for `file=` resolver** — `resolve_xml_file_path` in `src/mcp/handlers/definitions.rs` now resolves the `file=` parameter via `std::path::Path::canonicalize()` and rejects any path that does not start with the canonicalized `server_dir` prefix. Previously, a relative `file=` was joined to `server_dir` and a substring fallback scanned `index.files` for any entry whose path contained the filter, and as a final "last resort" the function returned the joined path even if the file didn't exist. Two attack/mishap paths were closed: (1) **path traversal via `..` segments** — `file='../../etc/passwd'` (or a Windows equivalent like `file='..\..\Windows\System32\drivers\etc\hosts'`) could resolve to a file outside the workspace and be parsed by the XML handler; (2) **substring-fallback collision** — `file='web.config'` could silently resolve to `webapp.config` (or any other file whose path contains `web.config` as a substring) when the exact path didn't exist under `server_dir`, returning structural data from an unrelated file without any hint to the LLM. Both the substring fallback and the "last resort" non-existent-path return are removed. Absolute paths are still accepted but must canonicalize inside `server_dir`. Returns `Result<String, String>` with precise error messages (`"XML file not found"`, `"XML file path is outside workspace: ..."`). 4 new unit tests in `src/mcp/handlers/definitions_tests.rs`: `test_xml_on_demand_rejects_path_traversal` (dotdot escape), `test_xml_on_demand_rejects_absolute_outside_workspace` (absolute path outside server_dir), `test_xml_on_demand_no_substring_fallback_collision` (`web.config` must not resolve to `webapp.config`), and `test_xml_on_demand_returns_error_for_missing_file` (non-existent path returns `Err`, not silent success).

### Bug Fixes

- **XML on-demand: UTF-8 panic in text content truncation** — `extract_text_content` in `src/definitions/parser_xml.rs` truncated element text via byte-indexing (`&text[..MAX_TEXT_CONTENT_LEN]`) which panicked when the 200-byte boundary fell inside a multi-byte UTF-8 codepoint (Cyrillic letters are 2 bytes each; emoji are 4 bytes). A single well-formed XML element with >100 Cyrillic chars or >50 emoji could crash the MCP tool handler with `byte index N is not a char boundary`. Fix: switched to char-aware truncation via `chars().count()` for the length check and `chars().take(MAX_TEXT_CONTENT_LEN).collect()` for the truncation. 2 new regression tests in `src/definitions/definitions_tests_xml.rs`: `test_text_content_truncation_utf8_cyrillic` (250 Cyrillic chars, no panic, truncated to 200 chars) and `test_text_content_truncation_utf8_emoji` (250 emoji, no panic, truncated to 200 chars).

- **XML on-demand [Windows]: UNC prefix leaks into JSON response** — On Windows, `Path::canonicalize()` returns paths with the `\\?\` UNC prefix (e.g. `\\?\C:\Repos\Xray\app.config`). After adding the sandbox check (see Security entry), the canonicalized path was written verbatim into the `file` field of every XML definition result, exposing an implementation detail that breaks downstream tooling (editor "open file" actions, copy-paste into terminals, path comparison against `xray_grep` output). Fix: `resolve_xml_file_path` now strips the `\\?\` prefix from the returned string on Windows (`#[cfg(windows)]` + `strip_prefix(r"\\?\")`), but only *after* the sandbox validation uses the full canonical form — so the security check remains correct. Regression assertion added to the positive-path test `test_xml_on_demand_resolves_relative_path` to verify the returned path does not start with `\\?\`.

### Internal

- **XML on-demand: typed error enum via `thiserror`** — `parse_xml_on_demand` in `src/definitions/parser_xml.rs` replaced its stringly-typed error return with `XmlParseError` enum (derived via `thiserror`) with two variants: `GrammarLoad(String)` — tree-sitter grammar failed to load (internal bug, should never happen in production; indicates a corrupted or mismatched `tree-sitter-xml` build) — and `TreeSitterReturnedNone` — parser returned `None` for the input, typically a malformed/truncated XML file (expected user-facing error). `try_xml_on_demand` in `src/mcp/handlers/definitions.rs` now `match`es on the variants and emits distinct hints to the LLM (`"internal parser error"` vs `"malformed XML file"`), allowing the caller to distinguish between a bug in xray and bad user input without parsing error strings.

### Features

- **XML on-demand structural context (initial implementation)** — `xray_definitions` now supports on-demand XML parsing for `.xml`, `.config`, `.csproj`, `.manifestxml`, `.props`, `.targets`, `.resx` files via a new `lang-xml` Cargo feature (in default build) backed by `tree-sitter-xml 0.7`. XML files are NOT added to the definition index — they are parsed on-the-fly when `file=` is combined with `containsLine` or `name`. Key capabilities:
  - **Parent Promotion (containsLine)**: When `containsLine` targets a leaf element (no child elements), the result is automatically promoted to the parent block so the LLM sees full structural context. For example, searching for `<ServiceType>Search</ServiceType>` returns the entire `<SearchService>` parent block with all siblings, not just the trivial leaf.
  - **textContent search with Parent Promotion (name filter)**: The `name` filter searches both XML element tag names AND `textContent` of leaf elements. Leaf matches are promoted to their parent block with `matchedBy: "textContent"` and `matchedChild: "<leafTag>"` (or `matchedChildren: [...]` when multiple leaves in the same parent match — de-duplicated into one result). Tag-name matches take priority: if the same parent is already matched by tag name (`matchedBy: "name"`), textContent-promoted duplicates are suppressed. Min-length guard: terms shorter than 3 characters are not searched in text content (only in tag names) to avoid noise. Result ordering: name matches first, then textContent-promoted.
  - **textContent field on leaves**: Leaf elements include a `textContent` field with their text value (truncated to 200 chars — UTF-8 safe, see Bug Fixes).
  - **XPath-like signatures**: Each element has a structural path like `configuration > appSettings > add[@key=DbConnection]`.
  - **`onDemand: true` flag**: Response includes this so the LLM knows data came from on-the-fly parsing, not the definition index.
  - **`xmlHint` in grep results**: When `xray_grep` finds matches in XML files, the response includes an `xmlHint` suggesting `xray_definitions file=<path> containsLine=N` for structural context.
  - **Absolute paths supported**: XML files outside the workspace can be addressed via absolute file paths (subject to Phase 1 sandbox — see Security).
  - **Directory-path error hint**: Passing a directory path to `file=` returns a clear error (`"XML on-demand requires a file path, not a directory"`) with guidance to use `xray_fast` to locate specific files.
  - 25 new XML parser tests + 6 unit tests for textContent V2 + 4 updated hint tests.
  - **Phase 1 security hardening applied to this feature is listed in the Security / Bug Fixes / Internal sections above** (path-traversal sandbox, UTF-8 panic fix in text truncation, Windows UNC-prefix leak fix, `XmlParseError` typed enum).

- **`xray_grep` — `file=` parameter and `dir=` auto-conversion** — Added explicit `file` parameter for substring filtering by file path/basename (case-insensitive, supports comma-separated OR). When a **file path** is passed to `dir=` (either heuristically — path ends in a known extension — or detected via `fs::metadata`), it is now auto-converted to `dir=<parent>` + `file=<basename>` instead of returning an error. The `summary.dirAutoConverted` field in the response teaches the correct `file='<name>'` pattern so the LLM self-corrects on the next turn. Explicit `file=` wins over the auto-populated value. Combines with `dir`/`ext`/`excludeDir` via AND.

### Internal

- **Test boilerplate reduction: dual-field antipattern eliminated, test factories added** — Systematic cleanup of test construction boilerplate across 3 handler structs, reducing future field-addition effort from 10-12 places to 1 place per struct.

  **Dead field removal:**
  - `GrepSearchParams`: removed `exclude_dir` and `exclude` fields (dead code — only `exclude_patterns` and `exclude_lower` were used in production filtering). 12 inline constructions + 1 production constructor updated.
  - `CallerTreeContext`: removed `exclude_dir` and `exclude_file` fields (dead code — assigned to `_` variables, never read). 7 inline constructions + 2 production constructors updated.
  - `DefinitionSearchArgs`: removed `exclude_dir` field (dead code — only used to create `exclude_patterns` at parse time, never read after). 2 test assertions migrated to `exclude_patterns`.
  - Deleted standalone `passes_caller_file_filters()` function (duplicated `CallerTreeContext::passes_file_filters()` logic using raw inputs instead of pre-computed patterns; called only from 9 tests). Tests removed — equivalent coverage exists via handler integration tests and `utils_tests.rs`.

  **Test factory constructors:**
  - `CallerTreeContext::test_default()` — `#[cfg(test)]` constructor with 4 required params (content_index, def_idx, limits, node_count) and sensible defaults for all 10 remaining fields. 7 inline 14-line constructions → 1-3 line struct-update expressions.
  - `make_params_default()` / `make_params()` — consolidated as single GrepSearchParams factory, all inline constructions replaced with `..make_params_default()` overrides.

  **Dead code cleanup:**
  - Removed `ParsedFileResult.was_lossy` field (set but never read — incremental parsing sets it, nothing consumes it). Updated 7 struct literals in tests.
  - Removed `matches_ext_filter_prepared()` utility (inlined equivalent exists in `CallerTreeContext::passes_file_filters()`).
  - Removed `path_matches_exclude_dir()` wrapper — 6 tests rewritten to test `ExcludePatterns::from_dirs()` + `.matches()` directly.
  - `update_file_definitions()`, `reconcile_definition_index()` marked `#[cfg(test)]` — used only from tests (14 callers), never from production code.

  All 1764 unit tests + 68 E2E tests pass. 0 compiler warnings.

### Performance

- **Performance audit: 6 findings fixed (Findings 1-6)** — Systematic performance optimization based on full code audit. Three groups of fixes:

  **Finding 1 (CRITICAL, ~400ms → ~30ms): Two-pass `fileCount` in `xray_fast dirsOnly`** — Replaced O(N × depth) ancestor-walking HashMap for ALL directories (~10K) with a two-pass approach: (1) main loop collects matched directories (~29 typical), (2) post-loop counts files only for matched dirs via `starts_with`. For 29 dirs × 100K entries = 2.9M cheap string comparisons instead of ~800K HashMap operations. Removed ~50 lines of complex `dir_prefix` resolution code.

  **Finding 2 (MODERATE, ~5-40ms → <1ms): Cached `canonical_server_dir`** — Added `canonical_dir: String` field to `WorkspaceBinding`, computed once at bind time via `compute_canonical()`. New `set_dir()` method ensures canonical is always recomputed on workspace changes. `HandlerContext::canonical_server_dir()` provides cached access. Eliminated 1-2 `std::fs::canonicalize()` syscalls per request in `fast.rs dir_is_outside` check (~1-5ms each on Windows).

  **Findings 3+4+5+6 (MODERATE): Pre-computed filter patterns** — Introduced `ExcludePatterns` struct in `utils.rs` with pre-lowercased segment patterns, eliminating thousands of per-file String allocations across grep, definitions, and callers handlers:
  - **Finding 3**: `path_matches_exclude_dir()` — patterns pre-computed once per query instead of per-file × per-exclude-dir
  - **Finding 4**: `apply_entry_filters()` in definitions — `file_filter_terms` and `parent_filter_terms` pre-parsed in `DefinitionSearchArgs` at parse time
  - **Finding 5**: `matches_ext_filter()` — added `prepare_ext_filter()` for pre-split ext lists (used in callers)
  - **Finding 6**: `passes_file_filters()` in grep — pre-lowercased exclude patterns and path normalization computed once per file

  All 1865 unit tests + 68 E2E tests pass. Finding 7 (phrase search file I/O) deferred — inherent cost, needs LRU cache.

### Bug Fixes

- **`xray_grep` substring `countOnly=true` included unnecessary `matchedTokens`** — When `xray_grep` was called with `countOnly=true` in substring mode, the response still included the `matchedTokens` array. This wasted ~200-1000 bytes and could trigger false truncation ("capped matchedTokens to 20") that confused LLMs into thinking results were incomplete. Fix: `build_substring_response()` no longer emits `matchedTokens` when `count_only=true`. The normal token search mode (`build_grep_response`) was already correct. 2 new tests + 1 existing test updated.

- **`xray_grep` phrase auto-switch hint not actionable** — When dotted namespace terms (e.g., `System.Data.SqlClient`) triggered auto-switch to phrase mode (~100x slower), the `searchModeNote` only explained the mechanism but didn't tell the LLM what to do. LLMs continued submitting dotted terms across multiple calls. Fix: when punctuation triggers the auto-switch, the hint now includes actionable advice: "Tip: use last segment only for faster substring search (e.g., 'SqlClient' instead of 'System.Data.SqlClient')". Space-only auto-switches (e.g., "public class") retain the explanatory note since phrase search is the correct semantic for those queries.

### Features

- **`xray_fast` `dirsOnly` now includes `fileCount` for all patterns** — Previously, `fileCount` was only included in `dirsOnly` responses when using wildcard pattern (`pattern='*'`). Now `fileCount` is included for any `dirsOnly` request, including filtered patterns like `pattern='Storage,Redis'`. Results are sorted by `fileCount` descending. The fileCount traversal is O(N) over index entries (~1ms for 66K files) — negligible cost. Tool description updated in `mod.rs` and `tips.rs`. 1 new test + 1 existing test updated.

### Bug Fixes

- **`xray_fast` stale file-list index after file creation/deletion** — `xray_fast` now uses an in-memory file-list index with dirty-flag invalidation, ensuring newly created and deleted files are always visible. Previously, the file-list index (used by `xray_fast`) was loaded from disk on every call and never updated by the file watcher or `xray_reindex`, causing stale results until server restart. Four root causes fixed: (1) FileIndex added to `HandlerContext` as `Arc<RwLock<Option<FileIndex>>>` with lazy initialization; (2) Watcher sets `file_index_dirty` flag on ANY file create/delete event BEFORE the `--ext` filter (FileIndex indexes all files, not just `--ext`); (3) `handle_xray_fast` checks dirty flag → rebuilds from filesystem (~35ms) → caches in memory → resets flag; (4) `handle_xray_reindex` invalidates the cache (sets to `None` + dirty). Outside-server-dir requests use disk-cached indexes (load or build+save) for fast repeated access. `FileIndex` and `FileEntry` structs now derive `Clone`. 3 new unit tests (dirty-flag rebuild, deletion detection, None invalidation) + live E2E verification (create → search → delete → search). All 1769 unit tests + 68 E2E tests pass.

### Bug Fixes (Audit 2026-03-16)

- **OOM safety cap for `git log` in CLI fallback** — `top_authors()` and `repo_activity()` in `src/git/mod.rs` now include `--max-count` safety caps (50K and 10K respectively) to prevent unbounded stdout on huge repos without date filters. Previously, a repo with 500K+ commits could cause OOM when git log read all output into a single String. Mitigated by cache (MCP handler checks cache first) and date/path filters, but the safety cap ensures no crash even in worst case.

- **Incomplete rollback on RwLock write failure in reindex handlers** — `handle_xray_reindex()` now fully rolls back workspace state (dir, mode, generation, status) when `ctx.index.write()` fails (poisoned RwLock). Previously, workspace metadata would remain pointing to the new dir while the in-memory index stayed old. Also enhanced `handle_xray_reindex_definitions()` with the same full rollback (previously only reset `ws.status`).

- **Debounce starvation in file watcher** — `start_watcher()` now has a `MAX_ACCUMULATE` timeout (3 seconds) that forces batch processing even when filesystem events arrive continuously faster than the debounce interval (500ms). Previously, continuous events could prevent the debounce timeout from ever firing, causing `dirty_files` to accumulate indefinitely without being processed.

- **Batch callers parity with single-method path** — `handle_multi_method_callers()` now includes per-method `warning` (ambiguity check), `hint` (nearest match), `truncated`, and `nodesVisited` fields — matching the single-method path behavior. Extracted `check_method_ambiguity()` helper function (DRY refactor) used by both paths. Overall `truncated` flag added to batch summary. 2 new unit tests.

### Features
- **`xray_fast` / `xray_grep` — relative `dir` paths** — The `dir` parameter now accepts relative paths (e.g., `dir: "src/services"`) which are resolved against `server_dir`. Previously, relative paths silently returned 0 results in `xray_fast` and errors in `xray_grep` because `std::fs::canonicalize` resolved them against the process CWD instead of the server directory. New `resolve_dir_to_absolute()` utility handles both absolute and relative paths consistently across both tools. 15 new unit tests.
- **`xray_fast` — glob pattern auto-detection** — The `pattern` parameter now supports glob-style wildcards: `Order*` (starts with), `*Service.cs` (ends with), `Use?Service` (single-char wildcard). Glob characters (`*`, `?`) are auto-detected and converted to anchored regex. Without glob chars, behavior is unchanged (substring matching). 5 new unit tests.

### Bug Fixes
- **CLI `xray grep` fails with "No content index found" when index format is outdated** — When a content index file existed on disk but had an incompatible format version (legacy or version mismatch), `xray grep` returned `Error: No content index found for '.'` instead of rebuilding the index. The misleading `[content-index] ... will rebuild` stderr message was printed by `load_content_index()`, but the function only returned an error — the CLI caller (`load_grep_index`) never actually rebuilt. **Root cause**: `load_grep_index`'s `Err(_)` branch only tried `find_content_index_for_dir()` as a fallback (which also failed for the same version reason), while the MCP `cmd_serve` correctly rebuilt in the same scenario. **Fix**: When `auto_reindex=true` (default) and `load_content_index` fails, `load_grep_index` now reads extensions from the `.meta` sidecar file and calls `build_content_index()` — consistent with `cmd_serve` behavior. If rebuild also fails, falls through to `find_content_index_for_dir` as last resort. Changed misleading "will rebuild" messages to "index outdated" in both content and definition index loaders. 1 new E2E test (`T-GREP-STALE`).

- **`xray_fast` glob pattern ranking degradation** — When glob patterns like `Order*` were auto-converted to regex (`^Order.*$`), the ranking logic in `best_match_tier()` compared file stems against the regex string literal instead of the original search term. This caused all results to land in tier 2 (default), disabling exact-match (tier 0) and prefix-match (tier 1) prioritization. Files were found correctly but their order was suboptimal. Fix: `ranking_terms` are now computed from the original glob patterns via `extract_glob_literal()` (e.g., `"Order*"` → `"Order"`), preserving proper tier ranking. Non-glob patterns are unaffected. 6 new unit tests (5 for `extract_glob_literal`, 1 integration test for ranking order).

- **`def-index` warning message says `search def-audit` instead of `xray def-audit`** — The warning printed during `xray def-index` when files with 0 definitions are found incorrectly suggested running `search def-audit`. Changed to `xray def-audit` in both the runtime message and the `--help` examples.

### Features
- **Smart whitespace auto-retry in `xray_edit` Mode B** — Extended the text-match auto-retry cascade with two new steps to handle common LLM-vs-editor whitespace mismatches. Previously, `xray_edit` only retried with trailing whitespace stripped. Now the cascade is:
  1. Exact match (existing)
  2. Strip trailing whitespace per line (existing)
  3. **NEW: Trim leading/trailing blank lines** — handles cases where the LLM starts search text with `##` but the file has `\n##`. Also strips trailing whitespace per line in combination.
  4. **NEW: Flex-space regex matching** — converts the search text to a regex where each whitespace gap becomes `[ \t]+`, matching text with different amounts of horizontal whitespace (tabs, multiple spaces). Handles VS Code auto-formatted markdown tables where `| Issue |` becomes `| Issue       |`.
  - Flex-space replacement uses `regex::NoExpand` — `$` characters in replacement text are treated literally.
  - `expectedContext` check also gets a flex-space fallback (collapse whitespace in both context window and expected text).
  - Warnings emitted for each non-exact match (e.g., `"edits[0]: text matched with flexible whitespace (spaces collapsed)"`).
  - Flex-space is NOT applied in regex mode (`is_regex: true`) — only for literal text matching.
  - Exact match is always preferred (cascade stops at first success).
  - Anchor matching (`insertAfter`/`insertBefore`) also gets the full 4-step cascade with per-occurrence match length tracking for flex-space.
  - 20 new unit tests. 1 existing test updated for new behavior. All 1720 unit tests pass.


### Performance

- **Memory estimate accuracy improved (`xray_info`)** — Updated memory estimation coefficients in `estimate_content_index_memory()` and `estimate_definition_index_memory()` to more accurately reflect real Working Set consumption. Key changes: (1) HashMap entry overhead increased from 80B to 120B (includes bucket + hash + metadata + alignment padding); (2) Each `Posting.lines` Vec now accounts for 32B allocator overhead per heap allocation; (3) String allocator overhead (32B) added to key estimates; (4) CallSite estimate increased from 60B to 100B (accounts for String headers + allocator overhead); (5) `selector_index` added to secondary index count (was missing); (6) `methodCallsOverheadMB` separated as a distinct field; (7) New `allocatorOverheadMB` field (20% of data size) for mimalloc/jemalloc fragmentation estimate. Previously, `xray_info` reported ~488 MB for a content index that actually consumed ~620 MB in Working Set (3.6× undercount overall). New estimates should be within 50% of actual WS.

- **`shrink_to_fit()` on all HashMaps after index load** — Added `ContentIndex::shrink_maps()` and `DefinitionIndex::shrink_maps()` methods that reclaim excess HashMap capacity after loading indexes from disk. Called automatically in all 4 index load paths in `serve.rs` (direct content load, background content build+reload, direct def load, background def build+reload). Shrinks all 11 HashMaps in `DefinitionIndex` and 3 in `ContentIndex`, plus inner Vecs for maps with non-trivial value sizes. Expected savings: ~20-50 MB for large projects (65K files). Zero latency impact on queries; ~50-80ms one-time cost at startup.

### Bug Fixes (Audit Batch 2026-03-14)

- **Removed `xray_find` tool** — deprecated slow filesystem-walk tool removed entirely. Closes 7 audit findings (L27-L31, M13, M14). Use `xray_fast` for all file lookups (90x+ faster). Removed from: MCP tool definitions, CLI commands, tips, E2E tests. **Breaking change**: `xray_find` MCP tool and `xray find` CLI command no longer exist.

- **TF-IDF division-by-zero guards** (L22, L23) — `score_normal_token_search` in `grep.rs` now guards against `doc_freq == 0` (unreachable but defensive) and `file_token_counts[file_id] == 0` (converts to 1.0 to avoid NaN/Inf). Applied to both scoring paths.

- **Initial commit diff crash** (L34) — `get_commit_diff()` in `git/mod.rs` no longer crashes on initial commits (no parent). Uses `git rev-parse --verify hash^` to detect parentless commits, then diffs against the empty tree hash.

- **Non-UTF8 git output handling** (L35) — `run_git()` now uses `String::from_utf8_lossy` instead of `String::from_utf8`, preventing full failure on non-UTF8 git output (e.g., binary file names, non-Latin commit messages).

- **`excludeDir` segment matching** (L25) — `passes_file_filters` in `grep.rs` now matches directory names by path segment instead of full-path substring. `excludeDir=["test"]` no longer falsely excludes files in directories like "contest" or "testing". Normalizes path separators for cross-platform correctness.

- **`xray_fast` wildcard + regex guard** (L14) — `pattern="*"` with `regex=true` no longer crashes with a regex parse error. When the pattern is a wildcard, `regex=true` is silently ignored.

- **CLI/MCP `maxResults` parity** (L36) — CLI `xray grep --max-results` default changed from 0 (unlimited) to 50 to match the MCP default.

### Bug Fixes (Audit Batch 2 — 2026-03-15)

- **12 findings from audit batch fix** — Second systematic pass from the 2026-03-14 code audit. 5 real bugs (Tier A), 4 UX improvements (Tier B), 3 code quality items (Tier C). Source: `docs/user-stories/todo_approved_2026-03-15_audit-findings-batch-fix.md`.

  **Tier A — Real bugs:**
  1. **[A1] `expand_interface_callers()` kind filter** — Added `DefinitionKind` filter (Method/Constructor/Function/StoredProcedure/SqlFunction) before interface caller expansion. Previously, properties/fields/enum members with the same name as the target method would trigger false caller expansion.
  2. **[A2] `handle_contains_line_mode()` missing filters** — `containsLine` queries now respect `excludeDir`, `kind`, and `parent` filters. Previously all three were silently ignored, returning unfiltered results.
  3. **[A3] `build_grep_references()` definition file noise** — `grepReferences` no longer includes the file where the method is defined. The definition file's name appears in its own declaration, creating a false positive in grep references.
  4. **[A5] Error responses missing guidance** — Error responses from MCP tools now include `policyReminder`, `nextStepHint`, and workspace metadata. Previously, errors returned before `inject_response_guidance()`, causing LLMs to lose tool routing guidance on errors.

  **Tier B — UX improvements:**
  5. **[B1] `filesOnly` + `dirsOnly` mutual exclusion** — `xray_fast` now returns a descriptive error when both flags are set (previously returned 0 results silently).
  6. **[B2] Hint overwrite in `xray_fast`** — Multiple hints (ext_ignored + truncation) are now concatenated instead of the second overwriting the first.
  7. **[B4] `searchTimeMs` preservation** — `inject_metrics()` no longer overwrites handler-specific `searchTimeMs`. Added `totalTimeMs` field for full dispatch-to-response time.

  **Tier C — Code quality:**
  8. **[C1] Phrase search deduplication** — `handle_phrase_search()` refactored to use `collect_phrase_matches()`, eliminating ~82 lines of duplicated tokenization/candidate/verification logic.
  9. **[C2] `caller_popularity()` precache** — Popularity scores pre-cached before sort to avoid O(n log n) string allocations in the sort closure.
  10. **[C3] Trailing newline preservation** — `strip_trailing_whitespace_per_line()` changed from `.lines()` to `.split('\n')` to preserve trailing newlines.

  6 new unit tests. All 1735 unit tests + 68 E2E tests pass.

### Features

- **Workspace Discovery (auto-detect project directory)** — The MCP server now automatically detects the correct workspace directory via three mechanisms: (1) **MCP `roots/list` protocol** — if the client supports roots (Roo Code, VS Code Copilot), the server requests `roots/list` after initialization and uses the first root as the workspace. Handles `roots/list_changed` notifications for live project switching. (2) **`--dir .` auto-detection** — when started with `--dir .`, the server checks if the CWD contains source files matching `--ext`. If yes → `DotBootstrap` mode (works immediately, roots can override). If no → `Unresolved` mode (tools blocked with `WORKSPACE_UNRESOLVED` structured error + hint). (3) **`xray_reindex dir=<path>` workspace switch** — LLMs can explicitly bind the workspace by calling `xray_reindex` with a `dir` parameter. Only blocked in `PinnedCli` mode (`--dir /explicit/path`). Load-first: tries cached index from disk before full rebuild. Response includes `workspaceChanged`, `previousServerDir`, `indexAction` fields.
  - **State machine**: `WorkspaceBinding` with 5 modes (PinnedCli, ClientRoots, ManualOverride, DotBootstrap, Unresolved) and 3 statuses (Resolved, Reindexing, Unresolved). Generation counter for safe concurrent commits.
  - **Workspace metadata in every response**: `summary` now includes `serverDir`, `workspaceStatus`, `workspaceSource`, `workspaceGeneration` in all tool responses.
  - **`xray_info` workspace section**: shows current workspace dir, mode, status, and generation.
  - **Event loop refactored**: parses stdin as `Value` first, routes requests vs responses. Handles server-initiated `roots/list` requests and client responses.
  - **`WORKSPACE_UNRESOLVED` gate**: workspace-dependent tools (`xray_grep`, `xray_definitions`, `xray_callers`, `xray_fast`, `xray_edit`, `xray_git_*`) are blocked with structured error. Workspace-independent tools (`xray_info`, `xray_help`, `xray_reindex`, `xray_reindex_definitions`) always work.
  - New dependency: `url = "2"` for `uri_to_path()` (file:// URI parsing with percent-encoding, drive letters, Unicode).
  - Backward compatible: `--dir /explicit/path` works exactly as before (PinnedCli mode, roots ignored).

- **`xray_definitions` cross-file hint** — When `name` + `file` filters return 0 results because the definition exists in a different file, the hint now suggests the correct file(s) instead of "Use xray_grep". Shows up to 3 matching files. Falls back to xray_grep suggestion when the name doesn't exist anywhere. Saves ~1 LLM tool call per session in architecture exploration scenarios.

- **MCP tool names renamed: `search_*` → `xray_*`** — All 16 MCP tool names renamed from `search_*` prefix to `xray_*` prefix for consistency with the product name (binary = `xray.exe`, MCP server = `xray`). Full mapping: `search_grep` → `xray_grep`, `search_definitions` → `xray_definitions`, `search_callers` → `xray_callers`, `search_edit` → `xray_edit`, `search_fast` → `xray_fast`, `search_find` → `xray_find`, `search_info` → `xray_info`, `search_help` → `xray_help`, `search_reindex` → `xray_reindex`, `search_reindex_definitions` → `xray_reindex_definitions`, `search_git_history` → `xray_git_history`, `search_git_diff` → `xray_git_diff`, `search_git_authors` → `xray_git_authors`, `search_git_blame` → `xray_git_blame`, `search_git_activity` → `xray_git_activity`, `search_branch_status` → `xray_branch_status`. All Rust handler functions, test functions, E2E tests, scripts, documentation, and `.roo/mcp.json` config updated. **Breaking change**: MCP clients using `search_*` tool names must update to `xray_*`.

### Internal

- **Transcript analyzer improvements (`analyze-transcript.ps1`)** — Five fixes and enhancements:
  1. **Kind mismatch detection** — detects when `term_breakdown` shows 0 results for names due to wrong `kind` filter and the model retries with different/removed `kind`. Tagged as `kind_mismatch` with details (requested_kind, zero_names, recovered_names). Recommendation auto-generated: "Consider multi-kind filter support (kind='class,interface') or kind mismatch hints."
  2. **Cleaned truncation cause noise** — removed `no_kind_filter` and `no_name_filter` from truncation causes (normal for exploration sessions). Fallback `response_size_limit (inferred)` no longer added when a specific cause (`definitions_truncated`, `body_truncation`) already exists.
  3. **Fixed dead regex** — `Analyze-TruncationCause` used `"totalDefinitions"` regex which never matched (actual field is `"totalResults"`). Replaced with `returned` vs `totalResults` comparison.
  4. **Token estimation fallback** — when MCP response doesn't include `estimatedTokens`, falls back to `responseSize / 4` approximation instead of 0.
  5. **Extended policy violation detection** — added `list_files` and `list_code_definition_names` as detectable policy violations (should use `xray_fast` and `xray_definitions` respectively when xray MCP is available).

- **`EditMode` enum in `xray_edit` handler** — Replaced `unreachable!()` panic in `apply_edits_to_content()` with compile-time type safety. Introduced `EditMode::Operations` / `EditMode::Edits` enum so the `match` is exhaustive — invalid state (both None) is now unrepresentable at the type level. Updated signatures of `apply_edits_to_content()`, `handle_single_file_edit()`, `handle_multi_file_edit()`. Zero behavioral change — all 1626 unit tests + 71 E2E tests pass.

- **SQL parser defensive coding (`parser_sql.rs`)** — Replaced all `.unwrap()` calls on regex capture groups with safe alternatives. Introduced `extract_schema_name()` helper for the common `(schema.name|name)` regex pattern (6 call sites). Remaining single-group captures use `match caps.get(N)` with early `return`/`continue`. Changed `PARAM_RE` capture from `.map(|c| c.get(1).unwrap())` to `.filter_map(|c| c.get(1))`. SQL parser now gracefully handles corrupted/malformed SQL without panicking. 9 new regression tests for corrupted SQL (truncated CREATE, missing names, garbled bodies, binary content, unmatched brackets).

- **Fixed 9 pre-existing compiler warnings** — 3 tests in `tips_tests.rs` were accidentally nested inside another test function (missing closing `}`) — now properly at module scope and actually run (test count: 1617 → 1626). 2 unused variable warnings in `definitions_tests.rs` fixed with `_` prefix.

- **Refactored god-functions `truncate_large_response` and `generate_zero_result_hints`** — Two high-cognitive-complexity functions decomposed into independently testable units:
  - **`truncate_large_response`** (utils.rs, CC=50, cognitive=179) → 7 extracted functions: `measure_json_size()` (replaces 7 inline `serde_json::to_string` calls), `phase_cap_lines_per_file()`, `phase_cap_matched_tokens()`, `phase_remove_lines_arrays()`, `phase_reduce_file_count()`, `phase_strip_body_fields()`, `phase_truncate_largest_array()`. Orchestrator is now a linear sequence of phase calls with early returns.
  - **`generate_zero_result_hints`** (definitions.rs, CC=62, cognitive=192) → 6 extracted functions returning `Option<String>`: `hint_unsupported_extension()`, `hint_wrong_kind()`, `hint_file_has_defs_but_filters_narrow()`, `hint_file_fuzzy_match()`, `hint_nearest_name()`, `hint_name_in_content_not_defs()`. Orchestrator uses `.or_else()` chain for explicit priority ordering.
  - Behavior-preserving: all 37 existing tests (12 truncation + 25 hints) pass without changes. Public API signatures unchanged.
  - 26 new unit tests: 11 for truncation phases + 15 for hint functions. All 1614 unit tests + 71 E2E tests pass.

### Bug Fixes
- **7 more bugs fixed from code audit, session 2 (2026-03-14)** — Continued systematic fix of audit findings:
  1. **[MEDIUM] `xray_edit` multi-file path dedup** — `paths: ["./foo.rs", "foo.rs"]` could resolve both to the same file, causing Phase 3 to write it twice (second write overwrites first). Added `HashSet<PathBuf>` dedup in Phase 1 with path normalization via `components().collect()`. Returns descriptive error showing both path variants.
  2. **[MEDIUM] `xray_edit` CRLF normalization in Mode A** — `parse_line_operations` content with `\r\n` combined with `write_file_with_endings`'s `replace('\n', "\r\n")` produced `\r\r\n`. Added `normalize_crlf()` call in `parse_line_operations` (Mode B already normalized).
  3. **[MEDIUM] `xray_definitions` sortBy='lines' skipped min* filters** — `needs_code_stats` was false when `sortBy='lines'`, causing ALL min* filters (minComplexity, minCognitive, etc.) to be bypassed. Split into `has_min_filters` (always true when any min* set) + original check.
  4. **[MEDIUM] `xray_callers` build_root_method_info early exit** — `?` operator on definition/file lookup silently returned None on tombstone indices. Replaced with `match/continue` (tries next index) and `match/return None` (invalid file_id).
  5. **[MEDIUM] `xray_callers` is_implementation_of false positives** — `IData` stem "Data" (4 chars) passed `< 4` threshold and matched `DataProcessor` via `contains()`. Raised threshold to `< 5`.
  6. **[MEDIUM] `xray_callers` impactAnalysis collection_limit** — `collection_limit = maxCallersPerLevel × 3` (default 30) could miss test callers. Set to `usize::MAX` when `impact_analysis=true`.
  7. **[MEDIUM] `xray_reindex_definitions` no rollback on poisoned lock** — If `def_index_arc.write()` failed, workspace stayed in Reindexing. Added rollback to `WorkspaceStatus::Resolved` before error return.

- **5 bugs fixed from code audit (2026-03-14)** — Systematic validation and fix of top findings from the 67-item code audit:
  1. **[HIGH] `xray_edit` multi-file write atomicity** — Multi-file `paths` mode now uses a two-phase write strategy: Phase 3a writes all edited content to `.xray_tmp` temp files; Phase 3b renames temp files to targets. If any temp write fails, all temp files are cleaned up and no originals are touched. Previously, I/O failure on file N+1 left files 1..N already written with no rollback.
  2. **[MEDIUM] Watcher no-op after `xray_reindex`** — `handle_xray_reindex` now rebuilds `path_to_id` (via `build_watch_index_from`) when the previous index had `path_to_id` set (indicating `--watch` mode). Previously, the new index had `path_to_id = None`, causing the watcher to silently skip all incremental updates.
  3. **[MEDIUM] `xray_fast` blocked by `content_ready`** — Removed `xray_fast` from `requires_content_index()`. `xray_fast` uses its own file-list index, not the content index, so it should not be blocked during content index build.
  4. **[MEDIUM] `xray_fast` unbounded response** — Added `maxResults` parameter (default: 0 = unlimited). Response includes `truncated: true` and `maxResults` in summary when truncation occurs. Schema updated.
  5. **[MEDIUM] `xray_edit` regex capture group cascade** — Replaced manual `$0`/`$1`/`$2` sequential replacement with `caps.expand()` (regex crate standard API). The manual loop could double-substitute when `$0` expansion text contained `$1` literal.
  - Also fixed 2 pre-existing test issues: `test_xray_info_response_structure` missing `file-list` type handler, `test_audit_cross_validate_no_file_index_returns_skipped` test isolation.


- **`xray_grep` dir= silently returned 0 results when pointing to a file** — When `xray_grep` was called with `dir` = path to a file (not a directory), it silently returned 0 results because `is_under_dir()` appends `/` to the dir prefix, making a file path like `parser_sql.rs/` match nothing. Now `parse_grep_args()` detects file paths via `Path::is_file()` (filesystem check) and `looks_like_file_path()` (heuristic for non-existent paths), returning an error with a helpful hint: try `dir='<parent_dir>'` or `xray_definitions file='<filename>'`. Tool description and `xray_help` parameter examples updated. 8 new unit tests + 1 E2E test.

### Features

- **xray_definitions: Multi-kind filter** — The `kind` parameter now supports comma-separated values for multi-kind OR filtering (e.g., `kind='class,interface,enum'`). Previously, searching for definitions of mixed kinds required separate queries or omitting the `kind` filter entirely. Now `kind='class,interface'` returns both classes and interfaces in a single call. Backward compatible — single values work as before. 4 new unit tests.
- **xray_definitions: Missing terms detection (`missingTerms`)** — When a multi-name query with a `kind` filter returns results but some terms are silently dropped due to kind mismatch, the response `summary` now includes a `missingTerms` array with `{term, reason}` for each dropped term (e.g., `"kind mismatch: found as method, not class"`). Previously, the LLM had no way to know that 2 of 4 terms produced 0 results when total results > 0. This eliminates 1-2 unnecessary round-trips per exploration session. 5 new unit tests.
- **xray_definitions: Name+kind mismatch hint** — When `name=X` + `kind=method/property/field/constructor` returns only type-level definitions (class/interface/struct), the response now includes a hint suggesting `parent=X` instead of `name=X`. This eliminates a common LLM confusion pattern where the model searches for class members using `name` instead of `parent`.
- **xray_definitions: File path fuzzy-match hint (Hint F)** — When `file` filter returns 0 results and no other hints fire, the server normalizes paths (removing slashes, dashes, underscores) and suggests the nearest matching file path. Catches cases like `file='Components/Utils'` when the actual path is `ComponentsUtils`.

All notable changes to **xray** are documented here.

Changes are grouped by date and organized into categories: **Features**, **Bug Fixes**, **Performance**, and **Internal**.

---

## 2026-03-13

### Bug Fixes
- **`xray_fast` created orphan file-list indexes for subdirectories** — When `xray_fast` was called with `dir` pointing to a subdirectory of the server's `--dir` (e.g., `dir="docs/design/rest-api"` while server runs on `C:/Projects/MyApp`), it auto-built a separate `.file-list` index for that subdirectory instead of reusing the parent directory's existing index. This created orphan index files in `%LOCALAPPDATA%/xray/` that were never cleaned up. Root cause: `load_index(dir)` only looked for an exact-path index match, with no fallback to the parent directory's index. Fix: three changes in `handle_xray_fast()`: (1) before auto-building, try loading the server_dir's index as a fallback when `dir` is a subdirectory (verified via `canonicalize` + `clean_path`); (2) add `subdir_entry_filter` path prefix to scope results to the requested subdirectory; (3) adjust `base_depth` for `maxDepth` to be relative to `dir` (not `index.root`) when the parent index is reused. External directories (outside server_dir) still auto-build as before. Found via real user report — LLM exploring `a deep subdirectory` created `an orphan `.file-list` index file`. 4 new unit tests + 1 E2E test (`T-FAST-SUBDIR`).

- **`xray_fast` `fileCount` always 0 when `dir` is a relative path** — When `xray_fast` was called with `dirsOnly=true` and a relative `dir` parameter (e.g., `dir=src`), the `fileCount` field for all directories was always 0. Root cause: the `dir_prefix` used for filtering files was computed from the raw `dir` argument (e.g., `"src/"`), but index entry paths are absolute (e.g., `"C:/Repos/project/src/..."`), so `starts_with("src/")` always failed. This forced LLMs to make N individual `countOnly=true` calls to determine directory sizes — a session analysis showed 12 sequential calls wasted on this pattern. Fix: `dir_prefix` now resolves against `index.root` for relative paths. Also added guard for `dir="."` edge case. Found via MCP transcript analysis (`roo_task_mar-13-2026_12-10-37-pm.md`, 22 progressive refinement chains). 2 new unit tests.

### Internal
- **Transcript analyzer improvements (`analyze-transcript.ps1`)** — Three new detection features:
  1. **Data quality complaints** — detects when the model explicitly flags data quality issues in thinking (e.g., "fileCount is showing 0"), tagged as `data_quality_complaint`
  2. **Forced enumeration chains** — detects N consecutive calls to the same tool where only `dir` changes (model iterating directory-by-directory due to missing aggregation), with specific chain details in recommendations
  3. **Incomplete session warning** — flags when session ends without `attempt_completion`

---

## 2026-03-12

### Features
- **`xray_edit` auto-creates new files** — `xray_edit` now treats non-existent files as empty files instead of returning "File not found" error. Insert operations (Mode A: `startLine: 1, endLine: 0`) succeed and create the file; search/replace operations fail naturally (no text to find in empty content). Parent directories are created automatically. Response includes `fileCreated: true` when a new file was created. This eliminates the need for `write_to_file` as a separate tool — LLMs can use `xray_edit` for both editing and creating files. For Mode B (text-match), search/replace and insertAfter/insertBefore still require the target text to exist, so they fail gracefully on empty files. Multi-file `paths` mode also supports mixed existing + new files. 6 new unit tests.

### Bug Fixes
- **`xray_definitions autoSummary` blocked `sortBy` queries** — When `xray_definitions` was called with `sortBy` (e.g., `sortBy='cognitiveComplexity'`) and no `name` filter, the `autoSummary` mode intercepted the results and returned a directory-grouped summary instead of the top-N sorted individual results. This caused LLMs to waste 3-4 calls trying different filter combinations before resorting to explicit `name` lists. Root cause: `should_auto_summary()` didn't check for `sort_by`. Fix: added `args.sort_by.is_none()` condition — when `sortBy` is set, individual ranked results are returned. Found via MCP transcript analysis (`roo_task_mar-13-2026_1-01-20-am.md`, episodes 26-29). 1 new unit test.

### Features
- **`xray_fast` directory enrichment: `fileCount`, `maxDepth`, sorting** — Three improvements to `xray_fast` for large repository exploration:
  1. **`fileCount` field** — When `dirsOnly=true` with wildcard pattern (`*`), each directory entry now includes `fileCount` — the total number of files recursively contained in that directory. Computed in O(N) via a single pass over the file index with ancestor directory counting.
  2. **Sorting by `fileCount`** — Wildcard `dirsOnly` results are sorted by `fileCount` descending (largest modules first), ensuring the most important directories appear at the top even when truncation occurs on large repos (10K+ directories).
  3. **`maxDepth` parameter** — New integer parameter limits directory depth (1=immediate children only). Eliminates truncation on large repos without losing overview capability.
  4. **Truncation hint** — When >150 directories are returned without `maxDepth`, the summary includes a hint recommending `maxDepth=1` or `xray_definitions file='<dir>'`.
  - Backward compatible: `fileCount` only added for wildcard+dirsOnly; non-wildcard queries unchanged. `maxDepth` is optional with unlimited default. 4 new unit tests. All 1562 unit tests + 68 E2E tests pass.

- **`xray_git_activity` path filter** — `xray_git_activity` now supports an optional `path` parameter to filter activity by file or directory. Previously, `path` worked only via the in-memory cache but was undocumented in the MCP schema and ignored in the CLI fallback path. Three fixes: (1) `path` added to MCP schema so LLMs discover the parameter; (2) CLI fallback passes `path` to `git log -- <pathspec>` for native git-level filtering (efficient — git itself filters commits); (3) tips updated with `path` example. Backward compatible — `path` is optional, omitting it returns whole-repo activity as before. 2 new unit tests. All 1551 unit tests pass.

- **`xray_definitions` auto-summary for broad queries** — When `xray_definitions` finds more results than `maxResults` and no `name` filter is set (and `includeBody` is false), it automatically returns a **directory-grouped summary** (`autoSummary`) instead of truncated entries. Each group shows: subdirectory name, total definition count, counts by kind (class, method, etc.), and top-3 largest classes/interfaces by line count. Includes a contextual `hint` with concrete subdirectory and class name suggestions. This eliminates the "map then read" pattern where LLMs needed `xray_fast dirsOnly=true` + multiple narrowing `xray_definitions` calls to explore large code modules. To get individual definitions, add a `name` filter or narrow the `file` scope. Updated Architecture Exploration strategy recipe and anti-patterns in LLM instructions. 11 new unit tests. All 1547 unit tests pass.

- **Dynamic `policyReminder` with indexed extensions** — `summary.policyReminder` in every successful MCP response now dynamically includes the server's `--ext` file extensions (e.g., `"Indexed extensions: rs, md. For other file types, use read_file or environment tools."`). This proactively prevents LLMs from calling xray tools for non-indexed file types (e.g., `.ps1`), which previously caused wasted round-trips with 0 results. When `--ext` is empty, the extensions line is omitted. 5 new unit tests.

- **`xray_grep` zero-result hint for non-indexed extensions** — When `xray_grep` returns 0 results and the `ext` filter targets a non-indexed extension (not in `--ext`), the response now includes a `summary.hint` explaining that the extension is not in the content index and suggesting `read_file`. Only fires when `ext` filter is explicitly set — no noise on generic zero-result searches. 5 new unit tests.

---


## 2026-03-11

### Features
- **Policy re-materialization for MCP anti-drift** — Successful JSON MCP tool responses now inject `summary.policyReminder` with a compact `SEARCH_INDEX_POLICY` reminder, and selected tools also inject `summary.nextStepHint` from a fixed dictionary. Guidance injection is independent from metrics, applies only to successful JSON responses, auto-creates `summary` when missing, skips non-JSON success responses, and leaves error responses unchanged. MCP `initialize.instructions` is now wrapped in `=== SEARCH_INDEX_POLICY ===` / `================================` so the agent sees a stable named policy anchor at session start. Response truncation preserves `summary.policyReminder` and `summary.nextStepHint`. Tests updated across handlers, utils, protocol, and tips.
- **Hint E: Unsupported file extension detection in `xray_definitions`** — When `xray_definitions` is called with a `file` filter containing an extension not supported by the definition index (e.g., `.xml`, `.json`, `.config`), a new Hint E fires before all other hints. It checks whether the extension is indexed by the content index and gives a targeted recommendation: either "Use xray_grep" (if in content index) or "Use read_file" (if not in any index). This prevents the common LLM pattern of calling `xray_definitions` for non-code files, getting 0 results with no guidance, and falling back to `read_file` instead of `xray_grep`. Guard: skipped when `def_extensions` is empty. 5 new unit tests.

- **Task routing for non-code files** — Added "Read/search non-code files (XML, JSON, config, YAML, MD, txt) → xray_grep" to the TASK ROUTING table in LLM instructions. Previously, non-code files had no explicit routing entry.

- **Anti-pattern for `xray_definitions` on non-code files** — Added "NEVER use xray_definitions for non-.cs/.rs/etc files — it only supports AST parsing for those extensions. Use xray_grep instead" to the ANTI-PATTERNS block. Dynamically lists supported extensions. Only emitted when `def_extensions` is non-empty. 4 new tips_tests.

- **Strengthened LLM tool routing instructions (B+C+D)** — Three prompt improvements to prevent LLM fallback to built-in tools:
  1. **DECISION TRIGGER for search_files** — Added "before calling search_files — STOP. Use xray_grep instead" (previously missing — LLMs defaulted to Roo Code's built-in `search_files`).
  2. **Concrete anti-pattern pairs** — Anti-pattern "NEVER read indexed source files directly" now includes `file='X' includeBody=true maxBodyLines=0` usage example.
  3. **xray_definitions tool description enhanced** — Added "REPLACES read_file for indexed source files" and "Only these extensions are indexed — for other file types use xray_grep" to the tool description. LLMs read tool descriptions at every tool-selection decision.

- **Strengthened `xray_edit` override to prevent LLM fallback to `apply_diff`** — Three changes to reduce the dominant failure mode where LLMs default to Roo Code's built-in `apply_diff` instead of `xray_edit`:
  1. **Tool description front-loaded** — `xray_edit` description now starts with "ALWAYS USE THIS instead of apply_diff, search_and_replace, or insert_content" (moved from the end). LLMs read tool descriptions at every tool-selection decision — front-loading the override matches the proven pattern from `xray_find`'s "[SLOW — USE xray_fast INSTEAD]".
  2. **ANTI-PATTERNS expanded** — Added "NEVER use apply_diff, search_and_replace, or insert_content for ANY file edit" to the anti-patterns block (previously only covered `list_files`/`directory_tree`/`list_directory`).
  3. **DECISION TRIGGER made concrete** — Changed from abstract "before ANY file edit" to naming exact built-in tools: "before calling apply_diff, search_and_replace, insert_content, or write_to_file (for edits) — STOP. Use xray_edit instead."
  4. **maxBodyLines=0 explained** — The EXAMPLE line now includes "(0=unlimited, returns full file)" to prevent LLMs from falling back to `read_file` when they need an entire file (LLMs didn't know `maxBodyLines=0` means unlimited).
  5. **Built-in file search anti-pattern** — Added "NEVER use built-in file search (regex/text search across files) when xray_grep is available" to ANTI-PATTERNS.
  - Root cause: Roo Code's system prompt explicitly tells the LLM to use `apply_diff` in its RULES section, which has higher authority than MCP instructions. These changes maximize the competing signal at every lever available to MCP servers (tool description, anti-patterns, decision trigger). Token budget raised from 1900 to 2000. 4 new unit tests. All 1520 unit tests + 67 E2E tests pass.

---

## 2026-03-10

### Features
- **xray_fast wildcard listing (`pattern='*'` and empty pattern with `dir`)** — `xray_fast` now supports wildcard listing: `pattern='*'` matches all entries, and `pattern=''` with a `dir` parameter also lists all entries in that directory. Use with `dirsOnly=true` to list subdirectories. Previously, `pattern='*'` did a literal search for the `*` character (matching 0 files), and empty pattern always returned an error. The error message for empty pattern without `dir` now includes "Do NOT fall back to built-in list_files or list_directory". Relevance ranking is skipped for wildcard queries. 5 new unit tests.

- **Fallback prevention: RESPONSE HINTS, ERROR RECOVERY, and strengthened ANTI-PATTERNS** — Six improvements to LLM instructions (`src/tips.rs`) to prevent fallback from xray MCP tools to built-in tools:
  1. **ZERO-RESULT HINTS → RESPONSE HINTS** — broadened from "0 results with a hint" to "ANY response with a hint (zero results, errors, warnings, or suggestions)" with explicit "Do NOT fall back to built-in tools" directive
  2. **ERROR RECOVERY** — new rule: when a xray tool returns an error, read the error message for hints, retry with suggested parameters, NEVER fall back to built-in tools
  3. **TASK ROUTING** — added "List files or subdirectories in a folder → xray_fast" mapping
  4. **ANTI-PATTERNS** — added explicit prohibition: "NEVER use list_files, list_directory, or directory_tree for ANY purpose when xray is connected"
  5. **Tool description** — `xray_fast` description now mentions wildcard support and "ALWAYS use this instead of built-in list_files, list_directory"
  6. **Parameter examples** — `xray_fast.pattern` examples updated with wildcard usage
- **Caller deprioritization: production callers before test callers** — When `xray_callers` truncates results by `maxCallersPerLevel` (default: 10), production callers now always appear before test callers. Previously, callers were returned in content index order (file_id), so a method with 10 test callers and 2 production callers would show only test callers, completely hiding production usage. Three improvements:
  1. **Test deprioritization** — callers sorted: non-test first, test last. Test detection uses file path heuristics (`_tests.rs`, `.test.ts`, `.spec.ts`, `/tests/`, `/test/`) and attribute markers (`#[test]`, `[Fact]`, `[Theory]`, `[TestMethod]`)
  2. **Popularity secondary sort** — within each group (production/test), callers sorted by "popularity" (total postings for the caller's name in content index, DESC). More-referenced callers appear first
  3. **impactAnalysis preservation** — when `impactAnalysis=true`, test callers NOT truncated (needed for `testsCovering`). Only non-test callers subject to `maxCallersPerLevel`
  - Safety cap: collection phase uses `maxCallersPerLevel × 3` for sort headroom
  - 16 new unit tests. All 1506 unit tests + 66 E2E tests pass.

- **LLM guidance improvements based on session analysis** — Six improvements to reduce LLM tool call waste when exploring codebases. Based on analysis of a real session log where an LLM made 9 tool calls (5 directory listings + 2 xray_definitions) instead of the optimal 1-2 calls:

- **Cross-index enrichment Phase 1: `includeUsageCount` + `includeGrepReferences`** — Two new optional parameters that enrich tool responses with data from other indexes, saving 1-3 LLM round-trips per task:
  1. **`includeUsageCount` in `xray_definitions`** — adds `usageCount` to each definition — the number of files in the content index containing this name as a token. Useful for dead code detection (`usageCount=0` or `=1`). O(1) HashMap lookup per definition, zero latency overhead. Counts all text occurrences (including comments/strings). Default: false.
  2. **`includeGrepReferences` in `xray_callers`** — adds `grepReferences[]` to the response — files containing the method name as text but NOT present in the AST-based call tree. Catches delegate usage, method groups, reflection, and other patterns invisible to call-site analysis. Skipped for method names shorter than 4 characters to avoid noise. Each entry has `file` + `tokenCount`. Includes `grepReferencesNote` explaining limitations. Default: false.
  - Both parameters optional, default=false — zero overhead for existing queries. 7 new unit tests.

- **Nearest-match hints for `xray_callers`** — When `xray_callers` returns an empty call tree, the response now includes contextual nearest-match hints (using Jaro-Winkler similarity ≥75%) to help LLM agents self-correct typos instead of blind retries. Two hint types: (A) **Method name** — `"Method 'ProcessOrdr' not found. Nearest match: 'processorder' (similarity 95%)"`. Only fires when the method name doesn't exist in the definition index. (B) **Class name** — `"Class 'OrderServise' not found. Nearest: 'orderservice' (similarity 96%)"`. Only fires when the class name doesn't exist (pre-filtered to class/interface/struct kinds). Falls back to the existing generic hint ("try without class parameter") when both names exist but no call sites are found. 3 new unit tests.

- **`containsLine` body optimization** — When `containsLine` is used with `includeBody=true`, body is now emitted **only for the innermost (most specific) definition**. Parent definitions (e.g., the containing class) receive a `bodyOmitted` hint instead of consuming the body budget with potentially hundreds of lines. This eliminates a common UX issue where LLMs needed 3+ retries to get a method's body via `containsLine` because the parent class body consumed the entire `maxTotalBodyLines` budget. Single-match results (no parent) are unaffected. No new parameters — behavior change is automatic in `containsLine` mode. 3 new unit tests.
- **Body truncation size hint (`totalBodyLinesAvailable`)** — When `xray_definitions` or `xray_callers` truncate body output due to `maxTotalBodyLines` or `maxBodyLines` budget, the summary now includes `totalBodyLinesAvailable` — the total body lines that would have been returned without truncation. This eliminates "blind retry" (LLM doesn't know what `maxTotalBodyLines` value to use) and "unnecessary retry" (LLM retries when only 10 of 510 lines were truncated). The field is only present when `totalBodyLinesReturned < totalBodyLinesAvailable`. Also added `totalBodyLinesReturned` to single-method `xray_callers` responses (previously only in multi-method batch). 3 new unit tests.

  1. **ANTI-PATTERNS section in MCP instructions** — Added 4 top anti-patterns directly in `render_instructions()` output (seen at every session start), including "NEVER browse directories to explore code structure" and "Use excludeDir to skip test files"
  2. **New task routing: "Explore a module"** — Added explicit routing "Explore a module / understand directory structure → xray_definitions" to the TASK ROUTING table
  3. **Architecture Exploration recipe: excludeDir** — Step 1 now includes `excludeDir=['test','Test','Mock']` and hints at `file='<dirname>'` for directory-level exploration
  4. **xray_fast empty-pattern guidance** — Error message now suggests `xray_definitions file='<dir>'` for code exploration and `pattern='*'` for file listing
  5. **xray_definitions file parameter enriched** — Tool schema description now says "Use file='<dirname>' to explore an entire module"
  6. **New anti-pattern in Architecture Exploration strategy** — "Don't browse directories (list_files, list_directory, xray_fast with empty pattern)"

  All changes are static strings — zero runtime cost. All 1474 unit tests + 66 E2E tests pass.
### Bug Fixes
- **`xray_fast` `dirsOnly` + `ext` filter returned 0 results** — When `xray_fast` was called with `dirsOnly=true` and `ext="cs"`, it returned 0 results because the `ext` filter was applied to directory entries, which have no file extension. This was the root cause of suboptimal LLM queries observed in session analysis where `xray_fast pattern="Dlp" ext="cs" dirsOnly=true` returned 0 results. Fix: `ext` filter is now skipped when `dirsOnly=true`. Response includes `summary.hint: "ext filter ignored when dirsOnly=true (directories have no file extension)"`. Tool schema description updated. 4 new unit tests. All 1487 unit tests + 66 E2E tests pass.

### Internal
- **`format_version` for ContentIndex and DefinitionIndex** — Added `format_version: u32` field (with `CONTENT_INDEX_VERSION` / `DEFINITION_INDEX_VERSION` constants) to both index types, following the existing pattern in `GitHistoryCache`. Version is validated **before full deserialization** via lightweight `read_format_version_from_index_file()` which reads ~100 bytes (1 LZ4 block) — preventing OOM/process abort that occurred when old indexes with shifted binary layout caused bincode to attempt multi-TB allocations for garbled Vec lengths. As a defense-in-depth, `load_compressed` also uses `bincode::Options::with_limit(2GB)` to cap deserialization size. Field is placed after `root` in the struct to preserve compatibility with `read_root_from_index_file()`. 8 new unit tests (including old-format crash regression test).
- **Fix `.unwrap()` in `is_implementation_of()`** — Replaced `interface_name.chars().nth(1).unwrap()` with safe `match` pattern using `strip_prefix('I').and_then(|s| s.chars().next())`. While the panic was unreachable in practice (guard + ASCII-only identifiers), the fix is idiomatic Rust. 1 new edge-case test.


---

## 2026-03-09

### Features
- **Dynamic `xray_help` based on active extensions (Phase 2)** — `xray_help` output (tips, tool priority, parameter examples) now dynamically reflects the languages configured via `--ext`. `Tip` struct fields migrated to `Cow<'static, str>` (zero-cost for 24 of 25 static tips). Tip #16 "Language scope" shows the actual language list (e.g., "AST = Rust" for `--ext rs`) instead of generic "languages with definition parser support". Tool priority ranks 1-2 (`xray_callers`, `xray_definitions`) show concrete language lists. All five public functions (`tips()`, `tool_priority()`, `parameter_examples()`, `render_json()`, `render_cli()`) now accept `def_extensions: &[String]`. MCP `handle_xray_help()` passes `ctx.def_extensions`. CLI `tips` command passes all compiled extensions via `definition_extensions()`. `ToolPriority.description` migrated to `Cow<'static, str>`. 14 existing tests updated with new signatures. All 1474 unit tests + 66 E2E tests pass.

- **Code Review / Story Evaluation strategy recipe** — Added 7th strategy recipe to `xray_help` output for the common task pattern of reviewing PRs, evaluating user stories, and assessing code change feasibility. The recipe recommends 3 xray calls: (1) `xray_definitions file='...' includeBody=false` to understand current architecture, (2) `xray_definitions name='...' includeBody=true` to validate specific code, (3) `xray_grep countOnly=true` to verify pattern scale. Includes 3 anti-patterns discouraging `read_file` for architecture understanding, occurrence counting, and function existence checks. Automatically included in MCP `initialize` instructions via `render_instructions()`. All 1474 unit tests + 66 E2E tests pass.

- **Dynamic tool descriptions based on active extensions** — Tool descriptions for `xray_definitions`, `xray_callers`, and `xray_reindex_definitions` now dynamically reflect the languages configured via `--ext` instead of hardcoding "C# and TypeScript/TSX". When the server is started with `--ext rs --definitions`, the LLM sees "Supports Rust" instead of "Supports C# and TypeScript/TSX" — eliminating the root cause of LLMs ignoring xray tools for non-C#/TS projects. SQL is correctly labeled as "regex-based parser" (not tree-sitter). Empty extensions produce "not available" descriptions. `HandlerContext` gains `def_extensions: Vec<String>` computed as the intersection of `--ext` and compiled parser support. New `format_supported_languages()` utility separates tree-sitter languages from regex-based. `render_instructions()` adds a concrete EXAMPLE line showing how to replace file reading with `xray_definitions`. CLI `--help` text also dynamicized (removed hardcoded "tree-sitter"). 3-round self-review audit found and fixed 12 bugs (including `initialize`/`tools/list` inconsistency, SQL-only edge case, hardcoded language lists in tips/strategies/tool_priority). 26 new unit tests + 2 new server integration tests. All 1462 unit tests + 66 E2E tests pass.

- **Zero-result hints for `xray_definitions`** — When `xray_definitions` returns 0 results, the response `summary` now includes a contextual `hint` field to help LLM agents self-correct common mistakes instead of blind retries or `read_file` fallback. Four hint types (first matching wins): (A) **Wrong kind** — definitions exist with same name/file but different kind (e.g., `kind='method'` in Rust where standalone functions use `kind='function'`); (B) **Nearest name** — typo/wrong name, suggests closest match by Jaro-Winkler similarity (≥80% threshold); (C) **File has definitions** — file matches but name/kind/parent filters are too narrow, suggests `xray_grep` for content search; (D) **Name in content index** — name exists as text content but not as an AST definition name, redirects to `xray_grep`. Zero overhead for successful queries (hints only generated at 0 results). Existing `kind='property'→'field'` TypeScript hint preserved. New `name_similarity()` utility in `utils.rs` (Jaro-Winkler via `strsim` crate). New `file_matches_filter()` helper. 15 new unit tests. All 1423 unit tests + 66 E2E tests pass. New dependency: `strsim = "0.11"` (pure Rust, 0 transitive deps, ~600 lines).
### Features
- **Task Routing table in MCP instructions** — Replaced three redundant instruction sections (CRITICAL block, Quick Reference, Tool Priority) with a single auto-generated TASK ROUTING table. The table maps user tasks to recommended tools (task-first framing: "Read source code → xray_definitions") and is context-aware: definition-dependent routes (xray_definitions, xray_callers) are filtered out when `def_extensions` is empty. Added fallback rule for uncertainty: "If unsure whether a file type is supported, use xray_info or xray_grep first." Instructions reduced from ~1800 to ~1200 tokens. DECISION TRIGGERs for file reading and editing are preserved (shortened). 12 new unit tests including tool-name validation between routing table and tool_definitions(). Golden scenarios added to E2E test plan for manual behavioral validation.
- **Routing hints in tool descriptions** — Added "Preferred for..." routing hints to `xray_definitions` and `xray_grep` tool descriptions. These hints are read by LLMs at every tool-selection decision point — the most reliable surface for influencing tool choice. `xray_fast` and `xray_edit` already had equivalent hints.
- **Auto-correction for `xray_definitions` zero-result queries** — When `xray_definitions` returns 0 results, the server now automatically attempts to correct the query and return results in a single round-trip, instead of relying on the LLM to follow a hint. Two auto-correction types: (A) **Kind mismatch** — if `kind` filter is set with `name` or `file` filter, removes the kind filter to discover the correct kind, then re-runs with it (e.g., `kind='method'` on Rust code auto-corrects to `kind='function'`). Requires `name` or `file` filter to be present. (B) **Nearest name match** — if name produces 0 results and the closest name in the index has ≥85% Jaro-Winkler similarity, re-runs with the corrected name (e.g., `name='hndl_search'` auto-corrects to `name='handle_xray_find'`). Skipped for regex queries. Both corrections inject an `autoCorrection` object in the response summary with `type`, `original`, `corrected`, `similarity` (for name), and `reason` fields. All other filters (file, parent, excludeDir, stats) are preserved during correction. If auto-correction produces 0 results, falls through to the existing hint system. 10 new unit tests. All 1433 unit tests + 66 E2E tests pass.
- **Expanded zero-result hint auto-follow in LLM instructions** — Strengthened the ZERO-RESULT HINTS rule in `render_instructions()` to cover two previously missing hint types: NEAREST MATCH (re-call same tool with corrected name) and KIND MISMATCH (re-call with suggested kind). Added hard rule: "NEVER ask the user whether to follow a hint." 3 new test assertions.

### Bug Fixes
- **Server startup failure when adding extensions via `--ext`** — Adding a new extension (e.g., `md` to `--ext rs`) in mcp.json crashed the server. **Root cause:** `--ext` was a single-value string parameter. In mcp.json, `["--ext", "rs", "md"]` passed `md` as a separate positional argument, which clap rejected as an unknown argument. **Fix:** Changed `--ext` to accept multiple space-separated values via `num_args = 1..`. Now both `["--ext", "rs", "md"]` and `["--ext", "rs,md"]` work correctly. Comma-separated values within each argument are also split and flattened (e.g., `--ext rs,md ts` → `["rs", "md", "ts"]`).

- **Slow startup when changing extensions (performance)** — When changing extensions (e.g., `rs` → `rs,md`), `find_content_index_for_dir()` and `find_definition_index_for_dir()` fully deserialized **every** cached index file (potentially 500+ MB each) on the main thread before the MCP event loop started. **Fix:** Both functions now use `.meta` sidecar files (~200 bytes) to check `root` and `extensions` without loading the full index. Fallback to lightweight `read_root_from_index_file()` (~100 bytes) when no sidecar exists. Startup overhead reduced from ~660 MB deserialization to ~4 KB metadata reads.

- **Auto-cleanup of stale same-root indexes** — When the server builds a new index after extension change, old index files for the same root directory with different extension hashes are automatically deleted. Prevents disk space accumulation from orphaned indexes. New `cleanup_stale_same_root_indexes()` helper called from `serve.rs` background build threads. 8 new unit tests (3 meta content + 3 meta definition + 2 cleanup). All 1474 unit tests + 66 E2E tests pass.

- **Auto-correction length ratio guard** — Fixed false auto-corrections in `xray_definitions` where partial name matches (e.g., `name="xray_definitions"` → `"search"`) were incorrectly treated as typos due to Jaro-Winkler inflating similarity for shared prefixes (87% similarity, but only 33% length ratio). Added `AUTO_CORRECT_MIN_LENGTH_RATIO = 0.6` constant: auto-correction now requires both ≥80% similarity AND ≥60% length ratio (shorter/longer). Short typos (`"GetUsr"` → `"getuser"`, ratio 86%) and similar-length typos (`"UserServise"` → `"userservice"`, ratio 100%) still auto-correct correctly. Without this fix, the zero-result hint system was bypassed by the false correction, preventing the LLM from receiving the correct hint (e.g., "use xray_grep for content search"). 4 new unit tests. All 1470 unit tests + 66 E2E tests pass.

- **`xray_edit` — CRLF normalization and trailing whitespace auto-retry** — Three improvements to eliminate the most common `xray_edit` false-negative failure mode ("Text not found" at 100% similarity):
  - **Part A (bug fix)**: All text fields in `xray_edit` edits (`search`, `replace`, `insertAfter`, `insertBefore`, `content`, `expectedContext`) now have CRLF line endings normalized to LF before matching. Previously, `read_and_validate_file()` normalized the file content to LF, but the search text from JSON input was used as-is — if the client/LLM sent `\r\n`, exact match was guaranteed to fail.
  - **Part B (UX improvement)**: When a literal text search or anchor lookup finds 0 matches, `xray_edit` now automatically retries with trailing whitespace stripped from each line of the search text. If the trimmed search succeeds, the edit is applied with a `"warnings"` array in the response (e.g., `"edits[0]: text matched after trimming trailing whitespace"`). This eliminates the most common LLM failure mode — invisible trailing spaces added by the model. Auto-retry is skipped for regex mode (trailing whitespace changes regex semantics) and when the trimmed text is empty (prevents `str.matches("")` infinite matches).
  - **Part C (diagnostics)**: When `nearest_match_hint` reports ≥99% similarity, the error now includes a byte-level diff showing the first divergent byte (e.g., `"First difference at byte 47: search has 0x20 (space), file has 0x0A (newline)"`). Also reports length differences (e.g., `"Search text is 3 byte(s) longer than file text"`). Helps diagnose invisible whitespace issues when auto-retry doesn't apply.
  - Self-review found and fixed 2 additional bugs: (1) `expectedContext` field was not CRLF-normalized, (2) all-whitespace search text after trimming could cause empty-string match with infinite results.
  - New response field: `"warnings"` array on single-file and multi-file responses when auto-retry fires.
  - 22 new unit tests. All 1400 unit tests + 65 E2E tests pass.

---

## 2026-03-08

### Features
- **`bodyLineStart`/`bodyLineEnd` parameters for `xray_definitions` and `xray_callers`** — New input parameters that filter the returned body to a precise absolute file line range. Solves the problem where `includeBody=true` with `maxBodyLines=0` on large methods (300+ lines) exceeded the response size budget (~64KB), causing the truncation engine (Phase 5a) to strip ALL body fields entirely. Now the caller can request just the lines they need: `xray_definitions file='Test.cs' containsLine=1335 includeBody=true bodyLineStart=1330 bodyLineEnd=1345` returns only 15 lines instead of 363. For `xray_callers`, the filter applies only to `rootMethod` body (caller node bodies are unaffected). Doc comment expansion (`includeDocComments`) is automatically skipped when `bodyLineStart` is set — the user wants a precise range, not expanded content. Edge case: when the requested range is completely outside the method's line range, returns an empty body array (no panic). 8 new unit tests + 3 integration tests. All 1381 unit tests + 65 E2E tests pass.

- **Multi-method batch in `xray_callers`** — The `method` parameter now accepts comma-separated method names (e.g., `"GetUser,SaveOrder,ValidateInput"`). Each method gets an independent call tree with its own `maxTotalNodes` budget. Body budget (`maxTotalBodyLines`) is shared across all methods. Single method returns the existing format (`{callTree: [...]}`); multiple methods return `{results: [{method, callTree, nodesInTree}, ...]}`. Response budget auto-scales: `max(base, 32KB × N)`, capped at 128KB. Truncation system (Phase 5a) strips bodies from nested `results[].callTree` before truncating entire results. 7 new unit tests + 1 E2E test (`T-MULTI-METHOD`). All 1373 unit tests pass, zero regressions.

### Internal
- **Char-safe truncation in `extract_semantic_prefix`** — Replaced `combined[..MAX_PREFIX_LEN]` byte-slice with `.chars().take(MAX_PREFIX_LEN).collect()` for consistency with `sanitize_for_filename` style. No behavioral change (inputs are always ASCII after sanitization), but eliminates a potential future panic if the sanitization pipeline changes.

### Performance
- **Non-blocking incremental updates for content and definition indexes** — MCP requests are no longer blocked for 12-35 seconds during `git pull` / `git checkout`. Both `update_content_index()` and `update_definition_index()` in the watcher now perform heavy I/O (file reading, tokenization, tree-sitter parsing) OUTSIDE the write lock, holding it only for the brief apply phase. Content index: new `tokenize_file_standalone()` and `apply_tokenized_file()` building blocks move file I/O and tokenization outside the lock. Definition index: `parse_file_standalone()` (already existed) now called outside the write lock. Content startup reconciliation (`reconcile_content_index()`) restructured into 4 phases: FS walk (no lock) → determine changes (read lock) → tokenize (no lock) → apply (write lock). Write lock duration: content from `500ms + N × 5ms` → `500ms + N × 0.1ms`; definition from `N × 30ms` → `N × 0.1ms`. For git pull with 300 files: total MCP blocking reduced from ~12s to ~560ms. `content_ready` flag no longer set to false during reconciliation — MCP requests work on old data. 9 new unit tests. All 1366 unit tests + 64 E2E tests pass.

---

## 2026-03-07

### Performance
- **Chunked build for peak memory reduction (~1 GB)** — Both `build_definition_index()` and `build_content_index()` now process files in macro-chunks of 4096 instead of all-at-once. Definition build: outer loop splits files into macro-chunks, each parsed by N threads in parallel; parse results are merged and freed after each macro-chunk. Content build: `drain(..4096)` loop incrementally moves file contents out of the master Vec, freeing String heap allocations after each chunk is tokenized and merged. `force_mimalloc_collect()` called between chunks to return freed memory to OS. Projected peak memory reduction: ~1.0–1.2 GB for 65K files (from ~4065 MB to ~2800–3000 MB). Build time impact: ≤1% (128 thread spawns + 16 drain memmoves = ~13ms). Output is identical: same definitions, call sites, code stats, tokens, postings, file_ids. 5 new unit tests verify chunked build correctness and single-vs-multi-thread consistency.

### Internal
- **Join-based streaming merge in `build_definition_index()`** — Refactored the parallel parsing + merge pipeline to use join-based streaming instead of collect-all-then-merge. Previously, all thread results were collected into a `Vec<ChunkResult>` via `.map(join).collect()`, then merged in a separate loop. Now each `JoinHandle` is joined and merged immediately inside `thread::scope`, freeing each chunk's memory before processing the next. Extracted `merge_chunk_result()` helper function (reusable for future callers). Added per-chunk `log_memory` diagnostics for memory profiling. Removed unused `ChunkResult` type alias. Note: real peak memory savings are modest (~100-200 MB for 8 threads) because JoinHandles hold thread results regardless — the main benefit is cleaner architecture and incremental memory diagnostics. Content index (`build_content_index`) deliberately NOT changed — its `drop(file_data)` before merge pattern is optimal because `file_data` is borrowed by scope. All 1352 unit tests + 64 E2E tests pass.

### Performance
- **Memory trim after `xray_reindex` / `xray_reindex_definitions`** — Both reindex MCP handlers now use the same drop-reload-mi_collect pattern as the server startup code (`serve.rs`). After building and saving the new index, the build result is dropped, `mi_collect(true)` is called, and the index is reloaded from disk for compact memory layout. A second `mi_collect` call after replacing the old index releases its freed pages to the OS. Previously, the reindex handlers did a simple in-place replacement without calling `force_mimalloc_collect()`, causing Working Set to grow by ~0.5–1 GB and never return to baseline. Memory logging (`log_memory`) added to both handlers for debug-mode verification.
- **Lock-free definition index reconciliation** — During watcher startup reconciliation, file parsing now happens OUTSIDE the write lock. Previously, the entire reconciliation (FS walk + parsing + index update) ran under a single write lock, blocking all `xray_definitions`/`xray_callers` requests for up to 96 seconds. Now: Phase 1 (FS walk, ~3s) and Phase 3 (parsing, ~12-93s) run without any lock. Only Phase 4 (applying results, <500ms) holds a write lock. MCP requests work on old index data during parsing — users won't notice reconciliation. Parallel parsing with `thread::scope` (1 parser per thread) provides ~8× speedup for Phase 3. 15 new unit tests.

### Bug Fixes
- **Extension methods lost during incremental C# updates** — `update_file_definitions()` discarded the 4th return value (`extension_methods`) from `parse_csharp_definitions()` as `_ext`, meaning extension methods were never updated during watcher debounce or reconciliation. Now correctly merged into `index.extension_methods`. Affects `xray_callers` extension method resolution for incrementally-updated files. 1 new regression test.

### Features
- **Atomic index save (crash-safe)** — `save_compressed` now writes to a `.tmp` file first, then renames over the target. If the process is killed mid-write, the original index file survives intact. Previously, `File::create` truncated the existing file before writing — a crash mid-write left a corrupt cache, forcing a full rebuild on next startup (96+ seconds for large repos). 2 new unit tests.

- **Watcher readiness flags during reconciliation** — The file watcher now resets `content_ready`/`def_ready` flags before long reconciliation runs. MCP requests (`xray_definitions`, `xray_callers`, etc.) receive an instant "building, please retry" message instead of blocking for up to 52 seconds on the write lock. Previously, the readiness flags were only used during initial index loading, not during watcher reconciliation.

- **Periodic autosave (every 10 minutes)** — The watcher thread now saves both content and definition indexes to disk every 10 minutes, protecting against data loss from forced process termination (e.g., VS Code killing the MCP server without graceful shutdown). Uses READ locks only — MCP queries are NOT blocked during save. 3 new unit tests.

- **Shutdown debug logging** — Debug-log (`--debug-log`) now records memory metrics at shutdown start and completion, enabling post-mortem analysis of whether graceful shutdown was reached.


- **UX improvements from user feedback (5 changes)** — Five UX improvements based on a code review session feedback:
  1. **`xray_grep` regex + spaces warning** — When `regex=true` and the terms contain spaces (e.g., `"private.*double Percentile"`), the response now includes a `searchModeNote` explaining that regex operates on individual index tokens which never contain spaces. Saves users from silent 0-result confusion.
  2. **`xray_edit` sequential edit hint** — When an occurrence-based edit fails because a previous edit in the same batch reduced the occurrence count, the error message now includes a hint: "edits are applied sequentially — previous edits may have modified the content". Only shown when `edit_index > 0`.
  3. **`truncate_large_response` Phase 5a — strip bodies before truncation** — New intermediate truncation phase that strips `body`/`bodyStartLine`/`bodyTruncated`/`totalBodyLines`/`docCommentLines` fields from array entries before truncating entire entries. Preserves method signatures/metadata in more results. Recursive: handles nested `callers`/`callees`/`children`. Sets `summary.bodiesStrippedForSize=true` when active.
  4. **`xray_callers` `callSites` array** — When a method is called multiple times within the same caller method, all call site lines are now collected and returned in a `callSites` array (e.g., `callSites: [273, 475, 486]`). The existing `callSite` field is preserved for backward compatibility (= first element). `callSites` array only included when >1 call site (saves tokens).
  5. **`xray_help` tip about `using static`** — New tip explaining that `xray_definitions` searches AST definition names, so methods imported via C# `using static` should be searched without `parent` filter or with `parent='DefiningClass'`.
  - 12 new unit tests. All 1327 tests pass. 64 E2E tests pass.

---

## 2026-03-06

### Features

- **`xray_edit` UX improvements — nearest match hints and skippedDetails** — Two diagnostic improvements to the `xray_edit` MCP tool:
  - **Nearest match hint on "text not found" errors** — When text, regex pattern, or anchor text is not found, the error message now includes a hint showing the most similar line in the file with its line number and similarity percentage (e.g., `Text not found: "Девять "израильтян"". Nearest match at line 2 (similarity 92%): "Девять «израильтян»"`). Uses char-level LCS ratio via the `similar` crate. Supports multi-line search with sliding window. Skipped for files > 500KB. Minimum similarity threshold: 40%. Helps LLM agents diagnose Unicode quote mismatches, case differences, and whitespace issues — eliminates 3-5 blind retry attempts.
  - **`skippedDetails` in response for `skipIfNotFound`** — When edits are skipped via `skipIfNotFound=true`, the response now includes a `skippedDetails` array with `editIndex`, `search` text, and `reason` for each skipped edit (in addition to the existing `skippedEdits` count). Enables LLM agents to understand exactly which edits were skipped and why, instead of just seeing a count.
  - 10 new unit tests (6 for nearest match, 4 for skippedDetails). All 1317 tests pass.

- **`xray_edit` improvements — multi-file, insert after/before, expectedContext** — Three enhancements to the `xray_edit` MCP tool:
  - **Multi-file editing (`paths` parameter)** — New `paths` array parameter (mutually exclusive with `path`) applies the same edits/operations to multiple files in a single call. Transactional semantics: if any file fails validation or editing, none are written (all-or-nothing). Max 20 files per call. Response includes per-file `results` array and `summary` object with `filesEdited` and `totalApplied` counts.
  - **Insert after/before (`insertAfter`/`insertBefore`)** — New Mode B edit variant for inserting content relative to anchor text without replacing it. `{insertAfter: "using System.IO;", content: "using System.Linq;"}` inserts on the next line after the anchor. `insertBefore` inserts on the line before. Mutually exclusive with `search`/`replace`. Supports `occurrence` for targeting Nth match.
  - **Expected context safety (`expectedContext`)** — New per-edit safety check for Mode B. Verifies that a given text exists within ±5 lines of the match before applying the edit. Prevents editing the wrong match in files with many similar patterns (e.g., multiple `SemaphoreSlim` instances).
  - **Skip if not found (`skipIfNotFound`)** — New per-edit boolean flag. When `true`, silently skips the edit if search/anchor text is not found (instead of aborting the entire operation). Essential for multi-file `paths` where not all files contain the target text. Default: `false` (preserves existing error behavior).
  - **Append mode documented** — Documented existing append capability via Mode A insert: `{startLine: N+1, endLine: N, content: "appended"}` where N is the file's line count.
  - Refactored handler into composable functions: `read_and_validate_file()`, `apply_edits_to_content()`, `write_file_with_endings()`, `handle_single_file_edit()`, `handle_multi_file_edit()`. 56 unit tests (was 27).

- **`xray_edit` MCP tool — reliable file editing** — New MCP tool providing atomic file editing with two modes: **Mode A (line-range operations)** — replace, insert, or delete lines by line number, applied bottom-up to avoid cascade offset failures that plague `apply_diff`; **Mode B (text-match edits)** — find-and-replace with literal or regex patterns, optional occurrence targeting. Returns unified diff (via `similar` crate). Supports `dryRun` for preview without writing, `expectedLineCount` safety check for stale line numbers, CRLF preservation, binary file detection, and both absolute and relative paths. Works on any text file (not limited to `--dir`). Tool count: 15 → 16 (at budget limit). 27 unit tests + 1 E2E test. New dependency: `similar = "2"` (lightweight, ~50KB, zero transitive deps).

---

## 2026-03-03

### Internal

- **Code review small fixes** — Four low-risk code hygiene improvements from full codebase review:
  - `#[non_exhaustive]` on `SearchError` enum (`src/error.rs`) — semver-safe for future error variant additions
  - `#[must_use]` on `ToolCallResult` struct (`src/mcp/protocol.rs`) — compiler warns if handler results are accidentally discarded
  - Extracted `get_pmc()` helper in `src/index.rs` — deduplicates the 15-line Windows FFI `ProcessMemoryCounters` init + call block shared between `log_memory()` and `get_process_memory_info()`
  - Renamed `CommitInfo` → `CachedCommit` in `src/git/cache.rs` — disambiguates from `git/mod.rs::CommitInfo` (different struct with different fields: string date vs i64 timestamp, optional patch vs subject-only)

---

## 2026-03-01

### Features

- **`includeDocComments` in `xray_definitions` and `xray_callers`** — New parameter that expands body output upward to capture doc-comment blocks above definitions. Supports `///` XML doc comments (C#/Rust) and `/** */` JSDoc blocks (TypeScript/JavaScript). Implies `includeBody=true` — no need to specify both. Response includes `docCommentLines` field showing how many lines are doc-comments. Budget-aware: doc-comment lines count against `maxBodyLines` and `maxTotalBodyLines`. Works in all body injection paths: `xray_definitions` (normal search, containsLine mode), `xray_callers` (caller tree nodes, callee tree nodes, rootMethod). Skips blank lines between comment and declaration, stops at first non-comment line, and does NOT capture comments separated by code. 13 new unit tests. Self-review caught and fixed a bug where `build_root_method_info` was not passing the `include_doc_comments` flag.

---

## 2026-02-28

### Features

- **`impactAnalysis` in `xray_callers`** — New parameter that answers "if I change this method, which tests will break?" in a single call. When `impactAnalysis=true` with `direction=up`, the caller tree traversal identifies test methods via attribute detection ([Test], [Fact], [Theory], [TestMethod] for C#; #[test]/#[tokio::test] for Rust) and file-name heuristics (*.spec.ts, *.test.ts for TypeScript). Test methods are marked with `isTest: true` in the call tree and collected in a `testsCovering` summary array with: full file path (for direct `read_file`/`dotnet test --filter`), `depth` (distance from target — depth 1 = direct test, depth 4+ = transitive via helpers), and `callChain` (array of method names from target to test — enables LLM to assess relevance by reading the intermediate call path). Recursion stops at test methods. Works with all existing `xray_callers` features (DI resolution, interface expansion, includeBody). Returns error if used with `direction=down`. 16 new unit tests.

- **`includeBody` in `xray_callers`** — Each node in the call tree can now include the method's source code inline via `includeBody=true` parameter. Supports `maxBodyLines` (default: 30) and `maxTotalBodyLines` (default: 300) for budget control. Works for both `direction=up` (callers) and `direction=down` (callees). Reuses the existing `inject_body_into_obj()` function from `xray_definitions`. When the total body budget is exceeded, remaining nodes get `bodyOmitted` instead of `body`. Eliminates the need for a separate `xray_definitions` call to read caller source code after getting the call tree — one call instead of two. 8 new unit tests.

- **Global 64KB response budget for `includeBody=true`** — When any tool (`xray_callers` or `xray_definitions`) is called with `includeBody=true`, the response byte budget is automatically increased from 16KB to 64KB. This prevents premature truncation of body-rich responses by the progressive truncation mechanism. Tools without `includeBody` continue to use the default 16KB budget. Also retroactively fixes `xray_definitions` with `includeBody=true` which could be truncated on large result sets.

- **`xray_help` response budget increased to 32KB** — The `xray_help` tool response budget was increased from 20KB to 32KB to accommodate the growing parameter examples and tips. Previously, adding new tool parameters could cause best practices tips to be truncated.

### Bug Fixes

- **`xray_grep` non-UTF-8 files now return `lineContent`** — Replaced 4 instances of `std::fs::read_to_string()` with `read_file_lossy()` in grep handler. Previously, Windows-1252, Shift-JIS, and UTF-16LE files silently returned no `lineContent` in search results. Now uses the same lossy reading that the watcher and content indexer already use.

- **Reindex via MCP used hardcoded `min_token_len: 2`** — `handle_xray_reindex` in `handlers/mod.rs` used a literal `2` instead of `DEFAULT_MIN_TOKEN_LEN`. Fixed to use the constant to prevent index divergence.

- **`eprintln!` diagnostic traces in grep handler** — 11 `eprintln!("[substring-trace] ...")` calls fired on every grep request in production, polluting stderr. Replaced with `tracing::debug!()` so they only appear when `RUST_LOG=debug` is set.

- **Unbounded stdin `read_line` could OOM** — `server.rs` read an entire line into memory before checking size. A malicious/buggy client sending gigabytes without a newline could cause OOM. Fixed with `.take(MAX_REQUEST_SIZE + 1)` to cap reading, plus bounded drain loop to discard remaining bytes.

- **Watcher thread infinite loop on poisoned `RwLock`** — If a panic poisoned the content or definition index RwLock, the watcher thread would loop forever logging errors and discarding all file changes. Now `process_batch()` returns `false` on poisoned lock, causing the watcher thread to exit gracefully. 3 new regression tests.

---

## 2026-02-27

### Bug Fixes

- **`xray_grep` substring mode silently returned 0 for terms with punctuation** — When `xray_grep` received terms containing non-token characters (punctuation, brackets, etc.) in substring mode (e.g., `#[cfg(test)]`, `<summary>`, `@Attribute`, `System.IO`), it silently returned 0 results. Root cause: the inverted index tokenizer splits on all non-alphanumeric, non-underscore characters, so no indexed token contains `#`, `[`, `(`, `)`, `]`, `.`, `<`, `>`, `@`, etc. The existing auto-switch for space-containing terms (`auto_switch_to_phrase_if_spaces`) only handled spaces. Fix: extended auto-switch to detect ANY non-token character via new `has_non_token_chars()` helper. When detected, automatically routes to phrase mode (which does raw substring matching on file content for punctuation-containing phrases). Renamed `auto_switch_to_phrase_if_spaces` → `auto_switch_to_phrase_if_needed`. Response includes `searchModeNote` explaining the auto-switch. 11 new unit tests (6 for `has_non_token_chars`, 5 for auto-switch scenarios including punctuation, angle brackets, underscore-only no-switch).

### Features

- **SQL stored procedure call graph in `xray_callers`** — `xray_callers` now supports SQL stored procedure and function call chains via EXEC statements. `direction=up` finds which SPs call a given SP; `direction=down` shows what SPs/functions a given SP calls via EXEC. Tables and views are deliberately excluded from the call graph (data artifacts, not callable code). The `class` parameter maps to SQL schema name (e.g., `class="dbo"`, `class="Sales"`) for disambiguation. Also set `parent` field on SP/SqlFunction definitions to the schema name in the SQL parser, enabling `resolve_call_site` to match EXEC calls across schemas. 8 new unit tests. Cross-language callers (C# → SQL SP via ADO.NET) remain a known limitation.

### Internal
- **Refactored `build_definition_index()` in `src/definitions/mod.rs`** — Decomposed the 388-line monolith (cognitive complexity 102, cyclomatic 56) into 3 focused helper functions: `collect_source_files()` (parallel file walking), `index_file_defs()` (shared index population), `enrich_angular_templates()` (Angular template enrichment). `index_file_defs()` eliminates ~50 lines of duplicated code between `build_definition_index()` and `update_file_definitions()` in `incremental.rs` — both now call the same shared function. Also added `ChunkResult` type alias for readability and removed dead `file_count` AtomicUsize. 14 new unit tests for extracted functions. No behavioral changes — all 1085 unit tests + 62 E2E tests pass.

- **Refactored `handle_xray_grep()` / `handle_substring_search()` in `src/mcp/handlers/grep.rs`** — Extracted 4 shared helper functions to eliminate duplicated code across grep/substring/phrase search modes: `passes_file_filters()` (4→1 occurrences), `finalize_grep_results()` (2→1), `build_grep_base_summary()` (8→1 readErrors/lossyUtf8Files/branchWarning blocks), `ensure_trigram_index()`. 19 new unit tests for extracted functions. No behavioral changes — all 1071 unit tests + 62 E2E tests pass.

- **Refactored `build_caller_tree()` / `build_callee_tree()` in `src/mcp/handlers/callers.rs`** — Introduced `CallerTreeContext` struct reducing parameter count from 13→6 (`build_caller_tree`) and 11→6 (`build_callee_tree`). Extracted `resolve_parent_file_ids()` (parent class file pre-filtering) and `expand_interface_callers()` (90-line deeply-nested interface resolution block → 4-line call). No behavioral changes — all 1071 unit tests + 62 E2E tests pass.

- **Refactored `IndexMeta` — typed `IndexDetails` enum** — Replaced flat `IndexMeta` struct (15 fields, 10 `Option<T>`) with typed `IndexDetails` enum discriminated by `#[serde(tag = "type")]`. Four variants: `Content`, `Definition`, `FileList`, `GitHistory` — each carries only its relevant fields, eliminating `None`-padding anti-pattern. Updated 4 constructors, `meta_to_json()`, `cmd_info` display, and all tests. Added `test_meta_serde_roundtrip_all_variants` covering JSON round-trip for all 4 variants. Note: old `.meta` sidecar files are incompatible — they will be auto-recreated on next `xray info`.

### Performance
- **`Arc<[String]>` for extensions in `build_content_index()`** — Replaced `Vec<String>.clone()` per parallel walker thread with `Arc::clone()` (O(1) vs O(n)). Minimal real-world impact (small vector, few threads), but eliminates an unnecessary allocation anti-pattern.

- **Cognitive complexity reduction for 3 highest-complexity functions** — Reduced cognitive complexity of the 3 remaining functions above the ≤50 threshold via pure extraction refactoring (no behavioral changes):
  - `build_caller_tree()` (callers.rs): **83→45** cognitive complexity. Extracted 4 helpers: `find_target_line()` (overload disambiguation lookup), `collect_definition_locations()` (definition-site exclusion set), `passes_caller_file_filters()` (ext/dir/file filter check), `build_caller_node()` (JSON node construction). Also reused `find_target_line()` and `passes_caller_file_filters()` in `build_callee_tree()`, eliminating duplicated code.
  - `handle_substring_search()` (grep.rs): **80→10** cognitive complexity. Extracted 4 helpers: `auto_switch_to_phrase_if_spaces()` (space detection + phrase delegation), `find_matching_tokens_for_term()` (trigram intersection + verification), `score_token_postings()` (TF-IDF scoring per token), `build_substring_response()` (JSON building with warnings/matchedTokens).
  - `handle_xray_grep()` (grep.rs): **53→18** cognitive complexity. Extracted 4 helpers: `parse_grep_args()` → `ParsedGrepArgs` struct (parameter parsing + validation), `expand_regex_terms()` (regex pattern expansion), `score_normal_token_search()` (TF-IDF scoring for exact tokens), `build_grep_response()` (JSON building with count_only support).
  - 54 new unit tests for all 12 extracted functions. All 1146 unit tests + 62 E2E tests pass.


- **Refactored `cmd_grep()` in `src/cli/mod.rs`** — Decomposed from 320-line monolith (cognitive complexity 294, cyclomatic 100) into thin orchestrator (~45 lines) calling 10 focused sub-functions: `parse_grep_args()`, `load_grep_index()`, `resolve_grep_dir()`, `dispatch_grep_search()`, `run_exact_token_search()`, `run_substring_search()`, `run_phrase_search()`, `run_regex_search()`, `format_grep_results()`, `print_grep_summary()`. Added 38 new unit tests for extracted functions. No behavioral changes — all 1052 unit tests + 62 E2E tests pass.

- **Test file split: handlers_tests.rs (3,364 lines → 6 files) and handlers_tests_csharp.rs (2,977 lines → 2 files)** — Split two oversized test files into focused modules to improve LLM context efficiency, incremental compilation, and merge conflict risk. Zero behavior change — all 1012 tests pass identically. Bytewise verification confirmed every test line matches the original. Test function name diff against git HEAD confirmed perfect match (94/94 + 51/51).
  - `handlers_tests.rs` (core): 29 tests — tool definitions, dispatch, context, readiness gates
  - `handlers_tests_grep.rs` (NEW): 63 tests — grep, substring, phrase, truncation, unicode
  - `handlers_tests_fast.rs` (NEW): 14 tests — xray_fast
  - `handlers_tests_find.rs` (NEW): 2 tests — xray_find
  - `handlers_tests_git.rs` (NEW): 10 tests — git cache, noCache
  - `handlers_tests_misc.rs` (NEW): 24 tests — metrics, security, ranking, validation
  - `handlers_tests_csharp.rs` (definitions): 36 tests — definitions, includeBody, containsLine, audit, reindex
  - `handlers_tests_csharp_callers.rs` (NEW): 23 tests — callers up/down, DI, cycles, overloads
  - `handlers_test_utils.rs` extended with shared `make_empty_ctx()` helper

### Bug Fixes

- **TypeScript `enumMember` extraction broken for enums with explicit values** — Enums with string or numeric values (e.g., `enum Status { Active = "active", Inactive = 0 }`) produced 0 `enumMember` definitions. Root cause: tree-sitter-typescript emits `enum_assignment` nodes for valued members, but the parser only matched `enum_member` and `property_identifier` patterns. Fix: added `"enum_assignment"` to the match arm in `walk_typescript_node_collecting()`. Simple enums without values (`enum Foo { A, B, C }`) were not affected (they use `property_identifier` nodes). 3 new regression tests (string values, numeric values, mixed members). Discovered via large-scale TypeScript E2E testing (449K definitions, 0 `enumMember` results for `parent:"FilteringState"`).

### Features

- **Hint when `kind:"property"` returns 0 results for TypeScript** — When `xray_definitions` with `kind:"property"` returns 0 results and the index contains `field` definitions, the response now includes a `hint` in the summary: "In TypeScript, class members are indexed as kind='field', while only interface property signatures use kind='property'. Try kind='field' instead." Also updated the `kind` parameter documentation in `xray_help` to clarify the property vs field distinction. 2 new unit tests.

- **Rust parser included in default build** — `lang-rust` feature is now part of the default feature set (`lang-csharp`, `lang-typescript`, `lang-sql`, `lang-rust`). All 4 language parsers are compiled and available out of the box. No more `--features lang-rust` needed for Rust support.

### Performance

- **Lazy-compiled regex in SQL parser** — Converted 19 `Regex::new()` calls in `parser_sql.rs` from per-call compilation to `std::sync::LazyLock` module-level statics, compiled once on first use. Eliminates ~9,000 redundant regex compilations when indexing 500 SQL files with ~3 stored procedures each. 1 dynamic regex (using `format!` for `PROC|FUNCTION` keyword) kept as-is. Estimated 5–15% speedup for SQL-heavy codebases.

- **Pre-lowercased exclude lists in `xray_callers`** — `excludeDir` and `excludeFile` parameters are now lowercased once at parse time instead of re-lowercasing on every file comparison inside the recursive `build_caller_tree`/`build_callee_tree` functions. In a depth-3 tree with 10 callers per level × 5 exclude entries, this eliminates ~150 unnecessary `to_lowercase()` string allocations per query.

- **`handle_xray_definitions` refactored into composable functions** — Split the 634-line monolithic `handle_xray_definitions` function (cognitive complexity 269, cyclomatic 136) into 10 focused functions: `parse_definition_args()` → `DefinitionSearchArgs` struct, `handle_audit_mode()`, `handle_contains_line_mode()`, `collect_candidates()`, `apply_entry_filters()`, `apply_stats_filters()`, `compute_term_breakdown()`, `sort_results()`, `format_definition_entry()`, `build_search_summary()`. The orchestrator is now ~60 lines. Each function is independently testable. 36 new unit tests covering: argument parsing (15 tests), candidate collection (9 tests), entry filtering (8 tests), stats filtering (7 tests), term breakdown (5 tests), sort logic (6 tests), format/summary (13 tests), get_sort_value (4 tests). Total tests: 952 → 988.

### Internal

- **Shared tree-sitter utility module** — Extracted 4 duplicated AST helper functions (`node_text`, `find_child_by_kind`, `find_descendant_by_kind`, `find_child_by_field`) from C#, TypeScript, and Rust parsers into a new shared module `src/definitions/tree_sitter_utils.rs`. Eliminates 12 duplicate function definitions across 3 parser files. TypeScript parser keeps a thin 1-line `node_text` wrapper (accepts `&str` instead of `&[u8]`) to avoid changing 50+ call sites. 7 new unit tests for the shared utilities.

- **Unified data-driven `walk_code_stats`** — Replaced 3 near-identical code complexity walker functions (`walk_code_stats_csharp` 109 lines, `walk_code_stats_typescript` 94 lines, `walk_code_stats_rust` 85 lines) with a single `walk_code_stats()` function + 3 static `CodeStatsConfig` structs containing language-specific AST node names. Config covers: branching nodes, else/else-if handling, logical operators, goto, switch cases, return/throw, lambdas, nesting incrementors, and C#-specific if→if flat nesting. Eliminates ~190 lines of duplicated code. Adding a new language parser now requires only a `CodeStatsConfig` definition — no walker code duplication.

- **Parameter structs for grep and server** — Introduced `GrepSearchParams` struct to consolidate 10 positional parameters shared by `handle_substring_search` and `handle_phrase_search` (`ext_filter`, `exclude_dir`, `exclude`, `show_lines`, `context_lines`, `max_results`, `mode_and`, `count_only`, `search_start`, `dir_filter`). Refactored `run_server` from 12 positional parameters to accept `HandlerContext` directly (the struct was already being constructed on the first line).

- **Watcher `process_batch` extraction** — Extracted the core batch update logic (120 lines) from `start_watcher` into 4 focused functions: `process_batch()`, `update_content_index()`, `update_definition_index()`, `shrink_if_oversized()`. The watcher event loop is now 6 lines instead of 120. Added 6 new unit tests covering: empty batch, dirty file update, file removal, mixed dirty+removed, new file addition, and total_tokens consistency.

- **Shared `count_named_children` utility** — Extracted the duplicate "count named children in parameter list" logic from `count_parameters_csharp` (9 lines) and `count_parameters_typescript` (16 lines) into a shared `count_named_children()` function in `tree_sitter_utils.rs`. Both callers now use `.map(count_named_children)` — eliminating 7 lines of duplicated inline closures.

- **Dead code cleanup** — Removed unused `active_definition_count()` function from `incremental.rs`. Removed spurious `#[allow(dead_code)]` from `DEFAULT_MAX_RESPONSE_BYTES` constant (it IS used in production code via `HandlerContext::default()`). Remaining `#[allow(dead_code)]` markers verified as correct: `storage.rs` functions used by binary crate, `protocol.rs` field required for serde, feature-gated functions.

### Features

- **Rust parser (`lang-rust` optional feature)** — New tree-sitter-based parser for `.rs` files, activated via `--features lang-rust` (NOT in default build). Extracts: structs, enums, traits (`Interface`), `impl` block methods (with parent struct association), constructors (`fn new()`/`fn default()`), trait impls (`base_types`), `const`/`static` variables, type aliases, struct fields, enum variants. Call sites: `self.method()`, `self.field.method()`, `Type::method()`, free function calls. Code stats: cyclomatic/cognitive complexity, match arms, `?` operator (early return), closures, nesting depth, params (excluding `self`). Modifiers: `pub`, `async`, `unsafe`, `const`, `mut`. Attributes: `#[test]`, `#[derive(Debug)]`, `#[cfg(test)]`, `#[serde(default)]`. Build with `cargo build --features lang-rust` or `cargo build --no-default-features --features lang-rust` (Rust-only). 24 new tests (18 parser + 6 handler).

- **Configurable language parsers via Cargo features** — Language parsers are now conditionally compiled via Cargo feature flags: `lang-csharp`, `lang-typescript`, `lang-sql`. Default `cargo build` includes all three (backward compatible). Build with `--no-default-features --features lang-csharp` for C#-only, `--features lang-sql` for SQL-only (no tree-sitter dependency), or `--no-default-features` for grep/content-index-only builds. `tree-sitter`, `tree-sitter-c-sharp`, and `tree-sitter-typescript` are now optional dependencies. All tests are gated with `#[cfg(feature = "...")]` — test counts adjust automatically per feature set: 872 (all), 623 (SQL-only), 593 (none). Future parsers (e.g., Rust) can be added as new features without modifying existing code.

### Bug Fixes

- **`xray_grep` multi-phrase OR search — comma-separated phrases silently returned 0 results** — When `xray_grep` received comma-separated phrases with spaces (e.g., `terms="fn handle_foo,fn build_bar"` or `terms="class UserService,class OrderService"`), the auto-switch to phrase mode passed the ENTIRE comma-separated string as a single phrase to `handle_phrase_search()`, which then searched for the literal string `"fn handle_foo,fn build_bar"` — a string that doesn't exist in any file → 0 results. The same bug affected the explicit `phrase: true` path. Fix: both paths now split by commas and search each phrase independently via new `handle_multi_phrase_search()` function, merging results with OR or AND semantics. Single phrases retain existing behavior. `searchMode` reports `"phrase-or"` or `"phrase-and"` for multi-phrase queries. 8 new unit tests + 1 E2E test.

- **`xray_callers` DI resolution for nested class `Owner.m_field` pattern** — When a nested (inner) class accessed DI-injected fields of its outer (parent) class via `Owner.m_field` (ControllerBlock pattern), the receiver type was resolved to the outer class name (e.g., `"OrderControllerBlock"`) instead of the field's interface type (e.g., `"IQueryManager"`). Root cause: the `field_types` map passed to call site extraction only contained fields from the inner class — outer class fields were invisible. Fix: when building `field_types` for methods in a nested class, the parser now merges the outer class's field types into the map (inner class fields take precedence via `or_insert`). This enables `resolve_receiver_type` to find `m_field` in the merged map and resolve it to the correct DI interface type. 2 new unit tests (basic resolution + inner-class-takes-precedence edge case).

- **`xray_callers` DI resolution gap for constructor field assignments** — When a class used DI fields with non-standard naming conventions (e.g., `m_field`, `fld_field`, `this.field`) WITHOUT explicit field declarations, the C# parser couldn't resolve the receiver type. Root cause: the parser only generated `_paramName` and bare `paramName` mappings from constructor parameters, missing any other naming convention. Fix: the parser now parses the constructor body AST for `field = param` assignments (e.g., `m_orderService = orderService`, `this.myRepo = repository`), mapping the assigned field to the parameter's type. This handles ANY naming convention automatically without hardcoding prefixes. Also fixed a secondary bug in `extract_constructor_param_types` where constructor initializers (`: base(logger)`, `: this(x)`) caused incorrect parameter extraction because `rfind(')')` matched the initializer's closing paren instead of the constructor's. Replaced with depth-tracking paren matching. 4 new unit tests.

- **`baseTypeTransitive` BFS cascade bug** — `collect_transitive_base_type_indices()` used substring matching (`key.contains(&current_type)`) at ALL BFS levels, causing a cascade when a descendant class had a short/common name (e.g., `"Service"` matched `"iservice"`, `"webservice"`, `"serviceprovider"`, etc.). This produced ~42,508 results instead of ~828 and took ~29 seconds. Fix: substring matching is now used only at level 0 (seed) for generic type support (`IAccessTable` → `iaccesstable<model>`); levels 1+ use exact HashMap lookup (O(1)). 3 new unit tests.

### Features

- **`termBreakdown` in `xray_definitions` summary for multi-term name queries** — When `name` contains comma-separated terms (e.g., `name="AccessSource,AccessContracts,IAccessTable"`), the summary now includes a `termBreakdown` object showing how many results each term contributed (computed from the full result set before `maxResults` truncation). This helps LLM agents understand result distribution and decide whether to refine their query with `kind` filters or split into separate queries. Only appears for 2+ terms in non-regex mode. 6 new unit tests.

- **Hint when `xray_callers` returns 0 results with class filter** — When `xray_callers` returns an empty call tree and `class` parameter is set, the response now includes a `hint` field suggesting: try without `class` parameter, or use the interface name. Helps LLM agents diagnose why no callers were found. 3 new unit tests.

- **Hint for large `baseTypeTransitive` hierarchies** — When `baseTypeTransitive=true` and `totalResults > 5000`, the `xray_definitions` response includes a `hint` suggesting `kind` or `file` filters to narrow results. 1 new unit test.

### Internal

- **Complete `..Default::default()` boilerplate cleanup** — Replaced ~60 explicit field enumerations in test code with `..Default::default()` for both `HandlerContext` (33 sites) and `DefinitionIndex` (27 sites) across 8 test files. Also ran `cargo fix` to remove 12 unused imports from 8 files. Final pass: replaced 6 remaining cosmetic sites (4 `ContentIndex` + 2 `DefinitionIndex`) in `search_benchmarks.rs`, `handlers_tests_find.rs`, `handlers_tests_misc.rs`, `handlers_tests_grep.rs`, `handlers_tests_typescript.rs`, and `callers_tests.rs`. Removed 2 unused `TrigramIndex` imports. No behavioral changes — purely mechanical cleanup. All 1214 unit tests + 62 E2E tests pass.

---

## 2026-02-26

### Internal

- **`impl Default for ContentIndex` + test boilerplate reduction** — Added `impl Default for ContentIndex` in `src/lib.rs` with compile-time guard test (`test_content_index_field_count_guard`) and default values test (`test_content_index_default_values`). Replaced ~88 test-only `ContentIndex` struct constructions across 13 files with `..Default::default()`, keeping only test-relevant fields explicit. Also replaced ~30 `DefinitionIndex` test constructions (Default already existed). Production code (`build_content_index()`, `serve.rs` empty index) retains explicit fields — compiler enforces conscious field assignment. Adding a new field now requires 3 changes (Default + guard test + production) instead of ~88. 2 new tests, 852 total pass.

### Features

- **`baseTypeTransitive` parameter for `xray_definitions`** — New boolean parameter enables BFS traversal of the inheritance hierarchy. `baseType="BaseService" baseTypeTransitive=true` finds not just direct inheritors (MiddleService) but also grandchildren (ConcreteService) and deeper descendants, up to depth 10. Uses runtime BFS with visited set for cycle safety. Known limitation: name-only matching (no namespace resolution). 4 new unit tests.

- **`baseType` filter now uses substring matching** — `baseType="IAccessTable"` now matches `IAccessTable<Model>`, `IAccessTable<Report>`, `IAccessTable<Dashboard>`, etc. Previously, exact match required the full generic type name including type parameters. This makes generic interface discovery practical — a single query finds all 15+ implementations instead of requiring per-type-parameter queries. Both direct and transitive modes use substring matching.

- **Cross-index diagnostics (`crossValidate` parameter)** — New `crossValidate=true` parameter in `xray_definitions audit=true` mode. Loads the file-list index from disk and compares with the definition index to identify coverage gaps: files in the file-list but missing from definitions (filtered by definition extensions), and files in definitions but missing from the file-list. Graceful handling when file-list index not found on disk. Results capped at 50 samples. 3 new unit tests.

- **Dynamic MCP instructions adapt to server `--ext` configuration** — The `initialize` → `instructions` field now dynamically generates the "NEVER READ" rule based on the intersection of `DEFINITION_EXTENSIONS` (extensions with parser support: cs, ts, tsx, sql) and the server's `--ext` CLI argument. Previously, the instruction was hardcoded to `.cs/.ts/.tsx`, which was misleading when the server was started with `--ext sql` (SQL was missing from the rule) or `--ext xml` (no parser-supported extensions, but the rule was still present). New behavior: `--ext cs,sql` → `"NEVER READ .cs/.sql FILES DIRECTLY"`, `--ext xml` → fallback note that `xray_definitions` is unavailable. Added `DEFINITION_EXTENSIONS` constant in `definitions/mod.rs` as single source of truth. Empty extensions guard prevents malformed instructions. 3 new unit tests.

### Bug Fixes

- **Content index silently swallowed `read_file_lossy` errors** — `build_content_index()` had `Err(_) => {}` in the file walk loop, silently discarding IO errors with no logging, no counters, and no way for users to know files were skipped. Fix: added `read_errors: usize` and `lossy_file_count: usize` fields to `ContentIndex` (with `#[serde(default)]` for backward-compatible deserialization). During build, `AtomicUsize` counters track errors and lossy conversions, with `eprintln!` warnings per file. The `xray_grep` summary now reports `readErrors` and `lossyUtf8Files` (matching the pattern already used by `xray_definitions`). The `.meta` sidecar file also captures these counters. 5 new unit tests.

### Bug Fixes

- **Watcher bulk reindex after `git pull` — minutes delay reduced to seconds** — Two bugs fixed:
  - **Bug 1: `bulk_threshold=100` triggered full reindex on `git pull`** — When `git pull` changed 100+ files, the watcher's bulk threshold (`--bulk-threshold`, default 100) triggered a full `build_content_index()` that re-scanned all ~48K files, taking **minutes**. The bulk path has been **removed entirely** — the watcher now always uses incremental updates regardless of batch size. Additionally, a new `batch_purge_files()` function purges all stale postings in **O(total_postings)** (single pass) instead of **O(N × total_postings)** (N sequential scans), making even 10K-file `git checkout` operations fast (~10s instead of minutes).
  - **Bug 2: Definition index silently skipped in bulk path** — When the bulk threshold was exceeded, the `continue` statement at the end of the bulk path skipped the definition index update (lines 189-203), leaving `xray_definitions` and `xray_callers` with stale data after `git pull`. New methods were invisible until the next small file change triggered incremental update. Fixed by removing the bulk path — the incremental path always updates both content and definition indexes.
  - **Breaking change**: `--bulk-threshold` CLI parameter removed. If present in configuration, the server will fail to start with "unexpected argument" error.
  - Performance: `git pull` (300 files) ~4s, `git checkout` (10K files) ~25s (previously: minutes for both)
  - 3 new unit tests for `batch_purge_files` (multi-file, empty set, equivalence with single purge)


- **Tombstone growth in definition index during `--watch` mode** — When the file watcher incrementally updated definitions, old `DefinitionEntry` objects were never removed from the `definitions` Vec — they became tombstones occupying memory and inflating `totalDefinitions` count. After 100 file updates, the Vec could grow to 3× its active size. Four fixes applied:
  - **Fix 1 (UX):** `totalDefinitions` in `xray_definitions`, `xray_info`, `xray_reindex_definitions`, CLI `info`, and memory estimates now shows active definition count (from `file_index`) instead of `definitions.len()` which included tombstones
  - **Fix 2 (Correctness):** When no `name`/`kind`/`attribute`/`baseType` filter is set, candidate generation now uses `file_index` (active definitions only) instead of `0..definitions.len()` which included tombstones and could produce duplicate results
  - **Fix 3 (Angular):** `remove_file_definitions()` now cleans `selector_index` and `template_children` (previously stale entries accumulated after incremental updates)
  - **Fix 4 (Memory):** Auto-compaction triggers when tombstone ratio exceeds 3× (67% waste). In-place `compact_definitions()` rebuilds the Vec with only active entries and remaps all 9 secondary indexes. ~100ms for 846K definitions, <1MB additional memory
  - 5 new unit tests for compaction (basic, no-op, method_calls/code_stats remapping, auto-trigger, selector/template cleanup)

- **Watcher startup gap: stale cache files invisible to `--watch` mode** — When the MCP server started with `--watch` and loaded a stale index from disk, files added/modified/deleted while the server was offline were permanently invisible. The `notify` file watcher only fires events for changes AFTER it starts — pre-existing files produce no events. Fix: added **reconciliation scan** at watcher startup that walks the filesystem and compares with the cached index using path diff (added/deleted) + mtime comparison (modified files). Runs once before the event loop, inside the watcher thread — filesystem events during reconciliation are buffered in the mpsc channel. Performance: ~15ms for 130 files, ~3.5s for 30K files (one-time startup cost, zero runtime impact). Also added cache age logging at startup. 4 new unit tests.

- **`xray_definitions` `file` and `parent` parameters now support comma-separated OR** — Previously, `file` and `parent` parameters only accepted a single value (substring match), while `name` supported comma-separated OR. This inconsistency caused LLMs to waste queries when trying to search across multiple files or classes at once (e.g., `file: "UserService.cs,OrderService.cs"` returned 0 results). Both parameters now split on commas and match ANY term (OR logic), consistent with `name`. The relevance ranking for `parent` also supports comma-separated terms. 7 new unit tests.

---

## 2026-02-25

### Bug Fixes

- **Stale index cache loaded when extensions change** — When the MCP server was restarted with different `--ext` parameters (e.g., adding `sql` to a previously `cs`-only setup), the fallback index loader (`find_definition_index_for_dir` / `find_content_index_for_dir`) would find and return an old cached index file that was built with the previous extensions. This caused `xray_definitions` to return 0 results for SQL stored procedures even though `sql` was in `--ext` and the SQL parser was fully functional. Root cause: the fallback functions only checked the root directory match but did NOT validate that the cached index's extensions were a superset of the requested extensions. Fix: both functions now accept `expected_exts` parameter and validate that the cached index contains ALL expected extensions (superset check). Stale caches are skipped with a log message, triggering a full rebuild. Same fix applied to content index fallback. 8 new unit tests.

---

## 2026-02-24

### Bug Fixes

- **MCP Server**: Replace all `unwrap()` calls on response serialization with proper error handling — server now returns JSON-RPC `-32603` internal error instead of panicking (audit finding F-07)
- **Call Tree Builder**: Preserve class filter during recursive caller tree building — prevents false positives for common method names like `Process`, `Execute`, `Handle` at recursion depth > 0 (audit finding F-10)

- **SQL parser: files with comment headers before CREATE not parsed** — SQL files starting with comment banners (dashes, copyright notices) before the `CREATE PROCEDURE/TABLE/VIEW/...` statement produced 0 definitions. Root cause: the `CREATE` regex used `^\s*CREATE` with `^` anchored to the start of the batch text (single-line mode). On files without `GO` delimiters, the entire file is one batch, and `^` only matched the first character. Fix: added `(?m)` multiline flag so `^` matches at the start of every line. 1 new unit test.

- **SQL tool description incorrectly stated "SQL parser retained but disabled"** — The `xray_definitions` MCP tool description and `def-index --help` text both incorrectly claimed SQL parsing was disabled. The regex-based SQL parser has been fully active since 2026-02-23. Fixed both descriptions. The LLM was reading these descriptions and incorrectly telling users SQL wasn't supported.

### Features

- **`--debug-log` now logs full response body** — The debug log (`--debug-log` flag) now writes the complete MCP tool response JSON after each `RESP` line, enabling diagnosis of what the server actually returned. Previously only logged the response size (e.g., `0.3KB`).

- **`--debug-log` replaces `--memory-log` (US-17)** — Renamed `--memory-log` CLI flag to `--debug-log` and extended it into a full debug log for the MCP server. The debug log now captures MCP request/response traces (tool name, arguments, elapsed time, response size, Working Set) in addition to the existing memory diagnostics. Log format: ISO 8601 timestamp + type tag (REQ/RESP/MEM) per line. File extension changed from `.memory.log` to `.debug.log`. Breaking change: `--memory-log` flag removed (use `--debug-log` instead). New helper functions: `log_request()`, `log_response()`, `format_utc_timestamp()`. 4 new tests, 4 renamed tests.

### Documentation

- **Per-server memory.log with semantic prefix** — `--memory-log` now writes per-server log files using the same naming convention as index files (e.g., `repos_<repo>_<hash>.memory.log` instead of `memory.log`). Multiple MCP servers running simultaneously no longer overwrite each other's memory logs. 3 new tests.

### Documentation

- **3 tips.rs improvements based on LLM agent UX session analysis** — Added new tip "xray_callers 0 results? Try the interface name" warning that DI calls use interface types (IUserService), not concrete classes (UserService), and suggesting `resolveInterfaces=true`. Added NOTE to `xray_definitions` parameter examples clarifying that `name` searches AST definition names only — NOT string literals or values (use `xray_grep` for string content). Enhanced substring search tip with guidance on short-token noise: `exclude=['pattern']` for filtering, with `dsp_` + ODSP example.

### Bug Fixes

- **xray_grep substring auto-switches to phrase for spaced terms (US-16)** — When `xray_grep` receives terms containing spaces in substring mode (e.g., `"CREATE PROCEDURE"`, `"public class"`), it now auto-switches to phrase search instead of silently returning 0 results. The response includes `searchModeNote` explaining the switch. Previously, spaced terms always returned 0 because the tokenizer splits on spaces and no individual token contains spaces. 4 new tests.

### Documentation

- **Bug report: xray_grep substring mode silently returns 0 for terms with spaces** — Documented P1 UX trap where `terms: "CREATE PROCEDURE"` returns 0 results because the tokenizer splits on spaces, so no individual token contains `"create procedure"`. Fixed via Option A (auto-switch to phrase mode). See `docs/bug-reports/substring-space-in-terms-silent-failure.md`.

---

## 2026-02-23

### Bug Fixes

- **SQL excluded from definition index in MCP server** — The `supported_def_langs` array in `serve.rs` was hardcoded to `["cs", "ts", "tsx"]`, blocking SQL from the definition index even though the regex parser was fully implemented. When starting the server with `--ext cs,sql`, SQL files were silently filtered out and only C# definitions were built. Fixed by adding `"sql"` to the supported languages array. No new tests needed — existing SQL parser tests and E2E tests cover the functionality.

### Features

- **SQL parser** — `xray_definitions` now parses `.sql` files, extracting stored procedures, tables, views, functions, user-defined types, indexes, columns, FK constraints, and call sites (EXEC/FROM/JOIN/INSERT/UPDATE/DELETE from stored procedure bodies). Uses a regex-based parser (no tree-sitter dependency for SQL). Definition kinds: `storedProcedure`, `sqlFunction`, `table`, `view`, `userDefinedType`, `sqlIndex`, `column`. GO-separated batches produce correct per-object line ranges. 29 unit tests.

- **Parent relevance ranking in `xray_definitions`** — When `parent` filter is set, results are now sorted by parent match quality: exact parent match (tier 0) ranks before prefix match (tier 1), which ranks before substring/contains match (tier 2). Previously, all parent substring matches were treated equally, so searching with `parent=UserService` could return members of `UserServiceMock` before members of `UserService` itself. The fix activates relevance sorting when `parent_filter` is set (in addition to the existing `name_filter` path), using `best_match_tier()` as the primary sort key for parent, with name match tier as secondary. 5 new unit tests.

### Documentation

- **Method group/delegate limitation documented in `xray_callers`** — Added a new tip and parameter example documenting that `xray_callers` only detects direct method invocations (`obj.Method(args)`), NOT method group references or delegate passes (e.g., `list.Where(IsValid)`, `Func<bool> f = svc.Check`). Workaround: use `xray_grep` to find all textual references. This is a known parser-level limitation requiring AST changes to fix.

---

## 2026-02-22

### Documentation

- **LLM instructions: "NEVER READ .cs/.ts/.tsx FILES DIRECTLY" rule** — Substantially strengthened the MCP `instructions` field to prevent LLMs from defaulting to `read_file` for C#/TS files when `xray_definitions includeBody=true` is faster. The previous "BEFORE reading, try X first" wording was too soft and lost to Roo's built-in "read all related files together" guidance. New approach uses 4 reinforcement mechanisms: (1) **Absolute prohibition**: `"NEVER READ .cs/.ts/.tsx FILES DIRECTLY"` in ALL CAPS. (2) **Decision trigger**: `"before ANY file read, check each file's extension"` — forces the LLM to evaluate extensions before choosing the tool. (3) **Batch split rule**: `"if you need both .cs and .md files, make TWO calls"` — explicitly resolves the conflict with Roo's "batch all files in one read" advice. (4) **Single exception**: only for editing (need exact line numbers for diffs). Also added anti-pattern in Architecture Exploration strategy and expanded the "Read method source" tip. Root cause: LLMs have a "convenience bias" toward built-in tools (`read_file`) over MCP tools (`xray_definitions`), especially when batch reading mixes indexed and non-indexed file types.

### Features

- **Angular Template Metadata** — Enriched Angular `@Component` definitions with template metadata. `xray_definitions` now returns `selector` and `templateChildren` for Angular components. `xray_callers` supports component tree navigation — `direction='down'` shows child components from HTML templates (recursive), `direction='up'` with a selector finds parent components. Custom elements (tags with hyphens) are extracted from external `.html` templates.

### Breaking Changes

- **Removed `search_git_pickaxe` MCP tool** — The `search_git_pickaxe` tool has been removed. Its use cases (finding when code was introduced) are better served by the `xray_grep` → `xray_git_blame` workflow, which is 780x faster (~200ms vs 156 seconds) and handles file renames correctly. The only unique pickaxe capability (finding deleted code) was rare and can be done via `git log -S` directly if needed. Tool count: 16 → 15. Also removed: `next_day_public()`, `run_git_public()`, `FIELD_SEP_STR/CHAR`, `RECORD_SEP_STR/CHAR` (all were pickaxe-only). Updated "Code History Investigation" strategy recipe to use grep+blame workflow. Removed 14 pickaxe unit tests + 3 helper tests.

### Bug Fixes

- **Angular template upward recursion stopped at level 1** — `xray_callers` with `direction='up'` for Angular selectors only returned direct parent components, ignoring the `depth` parameter. For example, searching up from `operation-button` with `depth=3` found `OperationsBarComponent` (level 1) but NOT its 4 grandparent components (level 2). Root cause: `find_template_parents()` was a flat, non-recursive function — it found direct parents but never recursed to find their parents. Fix: rewrote `find_template_parents()` to accept `max_depth`, `current_depth`, and `visited` set (mirroring the working `build_template_callee_tree()` for downward direction). Grandparents are nested in a `"parents"` field on each parent node. Cycle detection via visited set prevents infinite loops. 4 new unit tests (recursive depth, max_depth respect, cyclic components).

- **`totalCommits` in cache showed truncated count instead of actual total** — When `xray_git_history` used the in-memory cache with `maxResults` limiting output, `totalCommits` in the response equaled the returned (truncated) count instead of the actual total. For example, a file with 18 commits queried with `maxResults: 2` showed `totalCommits: 2` instead of `totalCommits: 18`. This misled LLMs into thinking the file had fewer commits than it actually did. Root cause: `query_file_history()` returned only `Vec<CommitInfo>` (after truncation), and the handler used `.len()` for the total count. Fix: `query_file_history()` now returns `(Vec<CommitInfo>, usize)` where the usize is the count BEFORE truncation. The `hint` field now correctly shows "More commits available..." when `totalCommits > returned`. CLI fallback path was already correct. 4 new unit tests. 1 new E2E regression test (T-GIT-TOTALCOMMITS).

- **E2E structural bug: 2 tests hidden inside catch block** — `T-OVERLOAD-DEDUP-UP` and `T-SAME-NAME-IFACE` E2E tests were nested inside the `catch` block of `T-FIX3-LAMBDA`, meaning they only executed when `T-FIX3-LAMBDA` threw an exception. Since `T-FIX3-LAMBDA` passes normally, both tests were silently skipped on every run. Fixed by moving them to top-level `try/catch` blocks. Also strengthened `T-SAME-NAME-IFACE` assertion: now explicitly asserts `totalNodes=0` instead of only checking for specific caller names, catching any unexpected caller in the tree.

- **`xray_info` memory spike fix — 1.8 GB temporary allocation eliminated** — `xray_info` MCP handler was calling `cmd_info_json()` which fully deserialized ALL index files from `%LOCALAPPDATA%/xray/` (including indexes for repos the server doesn't serve). For a multi-repo setup with multiple indexed directories, this loaded ~1.8 GB into memory temporarily. Since the main thread never exits, mimalloc never decommitted these freed segments back to the OS, causing Working Set to stay at ~4.4 GB instead of ~2.5 GB. **Fix:** Rewrote `handle_xray_info()` to read all statistics from already-loaded in-memory structures (`ctx.index`, `ctx.def_index`, `ctx.git_cache`) via read locks — zero additional allocations. Disk file sizes obtained via `fs::metadata()` only. Removed the `cmd_info_json()` call entirely from the MCP path. Also removed the temporary `force_mimalloc_collect()` workaround from `dispatch_tool()` that was added during diagnosis. Memory log (`--memory-log`) confirms: `xray_info` Δ WS went from +1,799 MB to ~0 MB.

- **CLI `xray info` sidecar `.meta` optimization** — CLI `xray info` previously deserialized entire index files from disk (~1.8 GB for multi-repo setups) just to extract metadata (root, files count, tokens, age). Added sidecar `.meta` JSON files (~200 bytes each) that are written alongside every index file on save. `cmd_info()` and `cmd_info_json()` now read `.meta` files first (instant, zero deserialization), falling back to full deserialization only for old indexes without `.meta`. Affected save functions: `save_content_index()`, `save_index()`, `save_definition_index()`, `GitHistoryCache::save_to_disk()`. Cleanup functions (`cleanup_orphaned_indexes`, `cleanup_indexes_for_dir`) also remove `.meta` sidecars. 4 new unit tests.

### Performance

- **E2E test parallelization (~50% speedup)** — Parallelized 15 independent MCP tests (9 callers + 5 git + 1 help) using PowerShell `Start-Job`. Sequential CLI tests (shared index state) run first, then the parallel batch runs concurrently. Each parallel test uses isolated temp directories or read-only git queries, ensuring no race conditions. Parallel batch completes in ~6s instead of ~52s sequential. Total E2E time reduced from ~2 min to ~1 min. Compatible with PowerShell 5.1+ (uses `Start-Job`, not PS7-only `ForEach-Object -Parallel`).

### Internal

- **Test parallelism race conditions fixed (US-9)** — Migrated 14 unit tests from hardcoded `std::env::temp_dir().join("fixed_name")` to `tempfile::tempdir()` across 4 test files (`definitions_tests.rs`, `definitions_tests_csharp.rs`, `definitions_tests_typescript.rs`, `handlers_tests.rs`). The hardcoded temp directory names caused race conditions when `cargo test` ran tests in parallel (default behavior, 24 threads on this machine), as two tests could simultaneously write/delete the same directory. `tempfile::tempdir()` generates unique OS-guaranteed paths with automatic cleanup on drop. No test logic changed — only the temp directory creation mechanism. All 822 tests pass with 0 failures under full parallelism.

- **6 new E2E tests for previously untested MCP features** — Added `T-SERVE-HELP-TOOLS` (verifies `serve --help` lists key tools), `T-BRANCH-STATUS` (smoke test for `xray_branch_status` MCP tool), `T-GIT-FILE-NOT-FOUND` (nonexistent file returns warning, not error), `T-GIT-NOCACHE` (`noCache` parameter returns valid result), `T-GIT-TOTALCOMMITS` (totalCommits > returned regression test for BUG-2 fix). Total E2E tests: 48 → 55.

- **`definition_index_path_for()` made public** — Renamed `def_index_path_for()` → `definition_index_path_for()` and made it `pub` in `src/definitions/storage.rs` for use by `handle_xray_info()` disk size lookup.
- **`read_root_from_index_file_pub()` added** — Public wrapper for header-only index file reading in `src/index.rs`, used by `handle_xray_info()` to get file-list root directory without full deserialization.

---

## 2026-02-21

### Features

- **Memory diagnostics (`--memory-log`)** — New `--memory-log` CLI flag for `xray serve` writes Working Set / Peak WS / Commit metrics to `memory.log` in the index directory (`%LOCALAPPDATA%/xray/`) at every key pipeline stage. Metrics are captured at: server startup, content/definition index build start/finish, drop/reload cycles, trigram builds, git cache init/ready. When disabled (default), `log_memory()` is a single `AtomicBool` check — zero overhead. Windows-only (uses `K32GetProcessMemoryInfo`); no-op on other platforms. 7 new unit tests.

- **Memory estimates in `xray_info`** — `xray_info` MCP response and CLI `xray info` now include a `memoryEstimate` section with calculated per-component memory estimates: inverted index, trigram tokens/map, files, definitions, call sites, git cache, and process memory (Working Set / Peak / Commit). Estimates use sampling (first 1000 keys) for efficiency. Available on all platforms; process memory info is Windows-only.

### Performance

- **`mi_collect(true)` fix for cold-start memory spike** — After `drop(build_index)` and before `load_from_disk()`, the server now calls mimalloc's `mi_collect(true)` to force decommit of freed segments from abandoned thread heaps. This prevents the build+drop+reload pattern from inflating Working Set by ~1.5 GB. Applied in 3 locations: content index build thread, definition index build thread, and watcher bulk reindex path.

### Bug Fixes

- **Chained method calls missing from call-site index (C# and TypeScript)** — Inner calls in method chains like `service.SearchAsync<T>(...).ConfigureAwait(false)` and `builder.Where(...).OrderBy(...).ToList()` were not extracted. Only the outermost call (e.g., `ConfigureAwait`, `ToList`) was found; all inner calls were silently dropped. Root cause: `walk_for_invocations()` (C#) and `walk_ts_for_invocations()` (TypeScript) only recursed into `argument_list` children of `invocation_expression`/`call_expression` nodes, skipping the `member_access_expression` child where nested invocations live in the AST. The fix recurses into ALL children, capturing every call in the chain. This affects `xray_callers` results for any code using `.ConfigureAwait(false)`, fluent APIs, LINQ chains, or promise chains. 2 new regression tests, 1 existing test strengthened.

- **Generic method call-site indexing in C# parser** — Call sites for generic method invocations like `client.SearchAsync<T>(args)` were stored with `method_name = "SearchAsync<T>"` (including type arguments) instead of `"SearchAsync"`. This caused `verify_call_site_target()` to fail matching when `class` filter was used in `xray_callers`, producing 0 callers for any generic method. The fix adds `extract_method_name_from_name_node()` that strips type arguments from `generic_name` AST nodes in both `extract_member_access_call()` and `extract_conditional_access_call()`. Also fixes `direction=down` callee resolution for generic methods. TypeScript parser was NOT affected (different AST structure). 6 new unit tests.

### Internal

- **Independent audit test suite for code stats and call chains** — Added `src/definitions/audit_tests.rs` with 22 golden fixture tests that independently verify the accuracy of tree-sitter-based code complexity metrics and call chain analysis. Each fixture is hand-crafted code where every metric (cyclomatic complexity, cognitive complexity, nesting depth, param count, return count, call count, lambda count) is manually computed line-by-line. The audit covers: C# code stats (7 tests), TypeScript code stats (5 tests), call site accuracy with receiver type verification (2 tests), multi-class call graph completeness (2 tests), edge cases (4 tests), and statistical consistency checks including axiomatic invariants and cross-language parity (3 tests). Documents known tree-sitter grammar differences between C# and TypeScript (else-if handling, try nesting).

### Bug Fixes

- **UTF-16 BOM detection in `read_file_lossy()`** — Files encoded in UTF-16LE or UTF-16BE (with BOM) were previously read as lossy UTF-8, producing garbled content (`��/ / - - - -`). Tree-sitter received garbage instead of valid source code, resulting in 0 definitions for affected files. The fix adds BOM detection to `read_file_lossy()`: UTF-16LE BOM (`FF FE`) → decode as UTF-16LE, UTF-16BE BOM (`FE FF`) → decode as UTF-16BE, UTF-8 BOM (`EF BB BF`) → strip BOM. All three indexes (content, definitions, callers) benefit from this single-function fix. Affects ~44 files previously reported as `lossyUtf8Files` in audit. 15 new unit tests.

### Performance

- **Optimized MCP tool descriptions for LLM token budget** — Shortened parameter descriptions across all 14 MCP tools (~100 parameters total), reducing the system prompt token footprint by ~30% (~2,000 tokens). Concrete examples moved from inline parameter descriptions to a new `parameterExamples` section in `xray_help` (on-demand via 1 extra call). Critical usage hints preserved (e.g., `class` in `xray_callers`). Tool-level descriptions unchanged. Semantic purpose of each parameter preserved (8-15 words). Added `test_tool_definitions_token_budget` test to prevent description bloat from re-accumulating. Added `test_render_json_has_parameter_examples` test to verify examples are accessible via `xray_help`.

### Documentation

- **Fixed inaccurate Copilot MCP claim in docs** — `README.md` and `docs/mcp-guide.md` incorrectly listed "Copilot" as an MCP-compatible client. GitHub Copilot does not read `.vscode/mcp.json`, does not launch local stdio servers, and is not an MCP client. Changed "(VS Code Roo, Copilot, Claude)" → "(Roo Code, Cline, or any MCP-compatible client)" in both files.

- **CLI help, LLM instructions, and documentation updated for new features** — 6 documentation changes across the codebase:
  1. `src/cli/args.rs` — Added 5 missing tools to AVAILABLE TOOLS list (`xray_git_blame`, `xray_branch_status`, `search_git_pickaxe`, `xray_help`, `xray_reindex_definitions`), bringing the list from 11 to 16 tools
  2. `src/tips.rs` — Added 3 new tips (branch status check, pickaxe usage, noCache parameter), 1 new "Code History Investigation" strategy recipe, git tools brief mention in `render_instructions()`, and `xray_branch_status` in tool priority list
  3. `docs/mcp-guide.md` — Added "File Not Found Warning" section documenting the `warning` field in git tool responses when a file doesn't exist in git
  4. `docs/cli-reference.md` — Added `[GIT]` example output line to `xray info` section
  5. `README.md` — Added "Branch awareness" feature mention for `branchWarning`
  6. `docs/use-cases.md` — Added "When Was This Error Introduced?" use case showing `xray_branch_status` → `search_git_pickaxe` → `xray_git_authors` → `xray_git_diff` workflow

### Features

- **Type inference improvements for `xray_callers` (7 user stories)** — Improved recall for `verify_call_site_target()` by adding 6 new type inference paths for local variables in C#:
  1. **Return type inference (US-1)**: `var stream = GetDataStream()` now resolves to the return type of same-class methods via signature parsing. Uses `parse_return_type_from_signature()` with angle-bracket-aware tokenization for generic types.
  2. **Cast expression (US-2)**: `var reader = (PackageReader)obj` → `reader : PackageReader`
  3. **`as` expression (US-3)**: `var reader = obj as PackageReader` → `reader : PackageReader`
  4. **`await` + Task unwrap (US-5)**: `var stream = await GetStreamAsync()` where return type is `Task<Stream>` → unwraps to `stream : Stream`. Handles `Task<T>` and `ValueTask<T>`.
  5. **Extension method detection (US-6)**: Builds extension method index during definition parsing (static classes with `this` parameter methods). `verify_call_site_target()` accepts extension method calls regardless of receiver type.
  6. **Pattern matching (US-7)**: `if (obj is PackageReader reader)` and `case StreamReader reader:` → extracts type from `declaration_pattern` AST node.

  US-4 (`using var`) was verified to already work — tree-sitter C# parses it as `local_declaration_statement`. 23 new unit tests.

- **`search_git_pickaxe` MCP tool** — New tool that finds commits where specific text was added or removed using git pickaxe (`git log -S`/`-G`). Unlike `xray_git_history` which shows all commits for a file, pickaxe finds exactly the commits where a given string or regex first appeared or was deleted. Supports exact text (`-S`) and regex (`-G`) modes, optional file filter, date range filters, and `maxResults` limit. Patch output truncated to 2000 chars per commit. Tool count: 16. 14 new unit tests.

- **`xray_branch_status` MCP tool** — New tool that shows the current git branch status before investigating production bugs. Returns: current branch name, whether it's main/master, how far behind/ahead of remote main, uncommitted (dirty) files list, last fetch timestamp with human-readable age, and a warning if the index is built on a non-main branch or is behind remote. Fetch age warnings use thresholds: < 1 hour (none), 1–24 hours (info), 1–7 days (outdated), > 7 days (recommend fetch). Tool count: 15. 14 new unit tests (6 handler tests + 8 helper function tests).

- **`branchWarning` in index-based tool responses** — When the MCP server is started on a branch other than `main` or `master`, all index-based tool responses (`xray_grep`, `xray_definitions`, `xray_callers`, `xray_fast`) now include a `branchWarning` field in the `summary` object: `"Index is built on branch '<name>', not on main/master. Results may differ from production."` The branch is detected at server startup via `git rev-parse --abbrev-ref HEAD`. Warning is absent on `main`/`master`, when not in a git repo, or when git is unavailable. Git tools are not affected (they query git directly). 7 new unit tests.

- **Empty results validation in `xray_git_history`** — When `xray_git_history` returns 0 commits, the tool now checks whether the queried file is tracked by git. If the file doesn't exist in git, the response includes a `"warning"` field: `"File not found in git: <path>. Check the path."`. This helps users distinguish between "no commits in the date range" and "wrong file path". Works in both cache and CLI fallback paths. New `file_exists_in_git()` helper function. 5 new unit tests, 2 new E2E test scenarios (T70, T70b).

- **`noCache` parameter for git tools** — Added `noCache` boolean parameter to `xray_git_history`, `xray_git_authors`, and `xray_git_activity`. When `true`, bypasses the in-memory git history cache and queries git CLI directly. Useful when cache may be stale after recent commits. Default is `false` (use cache when available). 5 new unit tests.

### Performance

- **Trigram pre-warming on server start** — Added `ContentIndex::warm_up()` method that forces all trigram index pages into resident memory after deserialization. Previously, the first 1-2 substring queries took ~3.4 seconds due to OS page faults on freshly deserialized memory. Pre-warming touches all trigram posting lists, token strings, and inverted index HashMap buckets in a background thread at server startup, eliminating the cold-start penalty without delaying server readiness. Runs after both the disk-load fast path and the background-build path. Stderr logging: `[warmup] Starting trigram pre-warm...` / `[warmup] Trigram pre-warm completed in X.Xms (N trigrams, M tokens)`. 4 new unit tests.

### Internal

- **Substring search timing instrumentation** — Added `[substring-trace]` `eprintln!` timing traces to `handle_substring_search()` in `grep.rs` for diagnosing slow cold-start substring queries (~3.4s on first 1-2 queries). Traces cover 8 stages: terms parsing, trigram dirty check + rebuild, trigram intersection (per term), token verification (`.contains()`), main index lookups, file filter checks, response JSON building, and total elapsed time. Always-on via stderr (no feature flag), does not interfere with MCP protocol on stdout. Also instruments the trigram rebuild path in `handle_xray_grep()`. E2E test plan updated with T-SUBSTRING-TRACE scenario.

### Features

- **Git history cache in `xray info` / `xray_info`** — The `info` CLI command and MCP `xray_info` tool now display `.git-history` cache files alongside existing index types (`.file-list`, `.word-search`, `.code-structure`). CLI output shows `[GIT]` entries with branch, commit count, file count, author count, HEAD hash (first 8 chars), size, and age. MCP JSON output includes `type: "git-history"` entries with full metadata. Previously, `.git-history` cache files existed on disk but were silently skipped by the info command. 4 new unit tests.

### Bug Fixes

- **File-not-found warning in `xray_git_authors` and `xray_git_activity`** — When these tools return 0 results and a `path`/`file` parameter was provided, they now check whether the path exists in git. If not found, the response includes `"warning": "File not found in git: <path>. Check the path."` — matching the existing behavior of `xray_git_history`. Works in both cache and CLI fallback paths. 4 new unit tests.

- **7 bugs found and fixed via code review** — Comprehensive code review of `callers.rs`, `grep.rs`, and `utils.rs` found 7 bugs (2 major, 4 minor, 1 cosmetic). All fixed with tests:
  - **`is_implementation_of` dead code in production (BUG-CR-2, MAJOR)** — `verify_call_site_target()` lowercased both arguments before calling `is_implementation_of()`, which checks for uppercase `'I'` prefix — always returned false. Fuzzy DI matching (e.g., `IDataModelService` → `DataModelWebService`) never worked in the call verification path. Unit tests passed because they called the function with original-case inputs directly. **Fix:** pass original-case values from `verify_call_site_target()`. 2 new regression tests.
  - **`xray_grep` ext filter single-string comparison (BUG-CR-1)** — `xray_grep` compared the ext filter as a whole string (e.g., `"cs" == "cs,sql"` → false), while `xray_callers` correctly split by comma. Extracted shared `matches_ext_filter()` helper. Also fixed misleading doc: schema said "(default: server's --ext)" but actual default was None. 5 new unit tests.
  - **`inject_body_into_obj` uses `read_to_string` (BUG-CR-6)** — Files with non-UTF-8 content (Windows-1252) failed body reads while the definition index was built with `read_file_lossy`. Now uses `read_file_lossy` for consistency. ~44 lossy files no longer show `bodyError`.
  - **Normal grep mode missing empty terms check (BUG-CR-7)** — `terms: ",,,"` silently returned empty results in normal mode but gave an explicit error in substring mode. Added consistent empty terms check.
  - **`maxTotalNodes: 0` returns empty tree (BUG-CR-3)** — `0 >= 0` was always true, causing immediate return. Now treats 0 as unlimited (`usize::MAX`).
  - **`direction` parameter accepts any value as "down" (BUG-CR-4)** — `"UP"`, `"sideways"`, etc. silently ran as "down". Added validation with case-insensitive comparison.
  - **Warnings array shows only first warning (BUG-CR-5, cosmetic)** — Changed from `summary["warning"]` (singular string) to `summary["warnings"]` (array) for future-proofing. **Breaking change** for consumers reading `warning` key.

- **`xray_grep` substring `matchedTokens` data leak (BUG-7)** — `matchedTokens` in substring search responses was populated from the global trigram index before applying `dir`/`ext`/`exclude` filters, showing tokens from files outside the requested scope. Now `matchedTokens` only includes tokens that have at least one file passing all filters. Affects `countOnly` and full response modes.

- **Input validation hardening (6 bugs fixed)** — Systematic input validation improvements across MCP tools, found via manual fuzzing:
  - `xray_definitions`: `name: ""` now treated as "no filter" instead of returning 0 results (BUG-1)
  - `xray_definitions`: `containsLine: -1` now returns error instead of silently returning ALL definitions (BUG-2, most critical)
  - `xray_callers`: `depth: 0` now returns error instead of empty tree (BUG-3)
  - `xray_git_history`/`xray_git_diff`/`xray_git_activity`: reversed date range (`from > to`) now returns descriptive error instead of silently returning 0 results (BUG-4)
  - `xray_fast`: `pattern: ""` now returns error instead of scanning 97K files for 0 results (BUG-5)
  - `xray_grep`: `contextLines > 0` now auto-enables `showLines: true` instead of silently ignoring context (BUG-6)

- **Panic-safety in background threads** — `.write().unwrap()` on `RwLock` in `serve.rs` (4 places) replaced with `.write().unwrap_or_else(|e| e.into_inner())` to handle poisoned locks gracefully (MAJOR-1). `.join().unwrap()` on thread handles in `index.rs` and `definitions/mod.rs` replaced with `unwrap_or_else` + warning log to survive individual worker thread panics during index building (MAJOR-2).

- **Mutex `into_inner().unwrap()` → graceful recovery** — Added `recover_mutex<T>()` helper in `src/index.rs` that handles poisoned mutex with a warning log instead of panicking. Applied to 3 locations: file index build (`src/index.rs`), content index build (`src/index.rs`), and definition index build (`src/definitions/mod.rs`). Consistent with the `.lock().unwrap_or_else(|e| e.into_inner())` pattern already used for mutex lock operations throughout the codebase.

- **`format_blame_date` timezone offset not applied** — `format_blame_date()` in `src/git/mod.rs` now applies the timezone offset string (e.g., `+0300`, `-0500`, `+0545`) to the Unix timestamp before civil date calculation. Previously, the timezone string was displayed but not used in the date math, causing all blame dates to show UTC time regardless of the author's timezone. Added `parse_tz_offset()` helper. 5 new tests for timezone formatting and 9 assertions for offset parsing.

- **`next_day()` broken fallback** — The `next_day()` function in `src/git/mod.rs` previously appended `T23:59:59` to unparseable date strings, producing invalid git date arguments. Now logs a warning and returns the original date string unchanged. This path is unreachable in practice (`validate_date()` is always called first), but the fix prevents silent corruption if the code path is ever reached. 1 new test for malformed date fallback.

---

## 2026-02-20

### Features

- **Git filter by author** — Added `author` parameter to `xray_git_history`, `xray_git_diff`, and `xray_git_activity`. Case-insensitive substring match against author name or email. Works with both cache and CLI fallback paths. Example: `"author": "alice"` returns only commits by Alice.

- **Git filter by commit message** — Added `message` parameter to `xray_git_history`, `xray_git_diff`, `xray_git_activity`, and `xray_git_authors`. Case-insensitive substring match against commit subject. Combinable with `author` and date filters. Example: `"message": "fix bug"` returns only commits with "fix bug" in the message.

- **Directory ownership in `xray_git_authors`** — `xray_git_authors` now accepts a `path` parameter (file or directory path, or omit for entire repo). `file` remains as a backward-compatible alias. Directory paths return aggregated authors across all files under that directory with proper commit deduplication. Omitting `path` entirely returns authors for the entire repository.

- **`xray_git_blame` tool** — New MCP tool for line-level attribution via `git blame --porcelain`. Parameters: `repo` (required), `file` (required), `startLine` (optional, 1-based), `endLine` (optional). Returns commit hash (8-char short), author name, email, date (with timezone), and line content for each blamed line. Always uses CLI. Total tool count: 14.

### Internal

- **Git feature unit tests** — Added 30 new unit tests across 4 feature areas: (1) Author/message filtering for `query_file_history`, `query_authors`, `query_activity` — 18 tests covering case-insensitive author/email matching, message substring filter, combined filters, and date+author combinations; (2) Directory ownership — 1 test for whole-repo `query_authors`; (3) Git blame — 5 tests for `blame_lines()` (success, single line, nonexistent file, bad repo, content verification); (4) Blame porcelain parser — 4 tests for `parse_blame_porcelain()` (basic, repeated hash reuse, empty input) and `format_blame_date()`. Also made `parse_blame_porcelain` and `format_blame_date` `pub(crate)` for test access, fixed pre-existing tool count assertion (13→14), and updated all existing test call sites to match new 6-arg `query_file_history`, 5-arg `query_authors`, 5-arg `query_activity`, 7-arg `file_history`, 5-arg `top_authors`, 4-arg `repo_activity` signatures.

- **Git cache test coverage** — Closed 5 test coverage gaps in the git history cache module (`src/git/cache_tests.rs`): (1) integration test for `build()` with a real temp git repo (`#[ignore]`), (2) bad timestamp parsing — verifies commits with non-numeric timestamps are skipped, (3) author pool overflow boundary — verifies error at 65536 unique authors and success at 65535, (4) `cache_path_for()` different directories produce different paths, (5) E2E test in `e2e-test.ps1` for `xray_git_history` cache routing. Total: 5 new unit tests + 1 E2E test.

### Bug Fixes

- **Git CLI date filtering timezone fix** — The `add_date_args()` function in `src/git/mod.rs` now appends `T00:00:00Z` to `--after`/`--before` date parameters, forcing UTC interpretation. Previously, bare `YYYY-MM-DD` dates were interpreted in the local timezone by git, causing a ±N hour mismatch with the cache path (which always uses UTC timestamps). This could cause `xray_git_history` CLI fallback to miss commits at day boundaries on non-UTC systems. Affects `xray_git_history`, `xray_git_diff`, `xray_git_authors`, and `xray_git_activity` CLI paths. 23 new diagnostic unit tests added for date conversion, timestamp formatting, and cache query boundary conditions.

- **Git cache progress logging** — The git cache background thread now emits `[git-cache]` progress messages during startup and build, preventing the appearance of a "stuck" server when building the cache for large repos (3+ minutes). Messages include: initialization, branch detection, disk cache validation, build progress every 10K commits, and completion summary.

- **`xray_git_authors` missing `firstChange` on cached path** — The cached code path for `xray_git_authors` now correctly returns the `firstChange` timestamp instead of an empty string. Added `first_commit_timestamp` field to `AuthorSummary` in the cache module.

### Features

- **Git history cache background build + disk persistence (PR 2c)** — The git history cache is now built automatically in a background thread on server startup, saved to disk (`.git-history` file, bincode + LZ4 compressed), and loaded from disk on subsequent restarts (~100 ms vs ~59 sec full rebuild). HEAD validation detects stale caches: if HEAD matches → use disk cache; if HEAD changed (fast-forward) → rebuild; if HEAD changed (force push/rebase) → rebuild; if repo re-cloned → rebuild. Commit-graph hint emitted at startup if `.git/objects/info/commit-graph` is missing. Key changes:
  - Background thread in `serve.rs` following existing content/definition index pattern (copy-paste, no refactor)
  - `save_to_disk()` / `load_from_disk()` methods using atomic write (temp file + rename) and shared `save_compressed()`/`load_compressed()`
  - `cache_path_for()` constructs `.git-history` file path matching existing `.word-search`/`.code-structure` naming convention
  - `is_ancestor()` / `object_exists()` helpers for HEAD validation
  - `run_server()` now accepts `git_cache` and `git_cache_ready` Arc handles from `serve.rs`
  - 12 new unit tests for disk persistence, atomic write, corrupt file handling, format version validation

- **Git history cache handler integration (PR 2b)** — Integrated the git history cache into the MCP handler layer with cache-or-fallback routing. When the cache is ready (populated by background thread in PR 2c), `xray_git_history`, `xray_git_authors`, and `xray_git_activity` use sub-millisecond cache lookups instead of 2-6 sec CLI calls. When cache is not ready, handlers transparently fall back to existing CLI code (zero regression). `xray_git_diff` always uses CLI (cache has no patch data). Cache responses include `"(from cache)"` hint in the summary field. Key changes:
  - `HandlerContext` gains `git_cache: Arc<RwLock<Option<GitHistoryCache>>>` and `git_cache_ready: Arc<AtomicBool>` fields
  - Date conversion helpers: YYYY-MM-DD → Unix timestamp (Howard Hinnant algorithm) for cache query compatibility
  - Path normalization applied to `file` parameter before cache lookup
  - Response format matches CLI output exactly (same JSON structure, field names, date format)

- **Git history cache core module (PR 2a)** — Added `src/git/cache.rs` with compact in-memory cache for git history. Designed for sub-millisecond queries (vs 2-6 sec per file via CLI). Key components:
  - `GitHistoryCache` struct: compact representation (~7.6 MB for 50K commits × 65K files)
  - `CommitMeta`: 40-byte per-commit metadata with `[u8;20]` hash, i64 timestamp, u16 author index, u32 subject pool offset/length
  - Streaming parser: parses `git log --name-only` output line-by-line (no 163 MB in RAM)
  - Query API: `query_file_history()`, `query_authors()`, `query_activity()` with date filtering and path prefix matching
  - Path normalization: `\` → `/`, strip `./`, collapse `//`, `"."` → `""`
  - Serialization: `#[derive(Serialize, Deserialize)]` for reuse with existing `save_compressed()`/`load_compressed()` (bincode v1 + lz4_flex)
  - 49 unit tests covering parser, queries, normalization, edge cases, and serialization roundtrip

- **Git history tools** — 4 new MCP tools for querying git history via git CLI with in-memory cache for sub-millisecond repeat queries. Always available — no flags needed:
  - `xray_git_history` — commit history for a file (hash, date, author, message)
  - `xray_git_diff` — commit history with full diff/patch (truncated to ~200 lines per commit)
  - `xray_git_authors` — top authors for a file ranked by commit count
  - `xray_git_activity` — repo-wide activity (all changed files) for a date range

  All tools support `from`/`to`/`date` filters and `maxResults` (default: 50). Performance: ~2 sec for single file, ~8 sec for full year in a 13K-commit repo. Response truncation via existing `truncate_large_response` mechanism.

- **Code complexity metrics (`includeCodeStats`)** — `xray_definitions` now computes and returns 7 code complexity metrics for methods/functions during AST indexing: cyclomatic complexity, cognitive complexity (SonarSource), max nesting depth, parameter count, return/throw count, call count (fan-out), and lambda count. Always computed when `--definitions` is used (~2-5% CPU overhead, ~7 MB RAM). Query with `includeCodeStats=true` to see metrics, or use `sortBy` (e.g., `sortBy='cognitiveComplexity'`) and `min*` filters (e.g., `minComplexity=10`, `minParams=5`) to find complex methods. Supports C# and TypeScript/TSX.

### Internal

- **Lowercase index filenames** — `sanitize_for_filename()` now lowercases all characters, producing consistent lowercase index filenames (e.g., `repos_myproject_a1b2c3d4.word-search` instead of `Repos_MyProject_a1b2c3d4.word-search`). Follows industry best practices (Cargo, npm, Docker all use lowercase). Prevents duplicate index files when the same path is referenced with different casing on case-insensitive filesystems. Old index files with uppercase names will be re-created automatically.

---

## 2026-02-18

### Features

- **Async MCP server startup** — server responds to `initialize` immediately; indexes are built in background threads. Tools that don't need indexes (`xray_help`, `xray_info`, `xray_find`) work instantly. Index-dependent tools return a "building, please retry" message until ready. ([PR #17](https://github.com/pustynsky/xray/pull/17))

- **Save indexes on graceful shutdown** — when the MCP server receives stdin close (VS Code stop), both content and definition indexes are saved to disk, preserving all incremental watcher updates across restarts. ([PR #18](https://github.com/pustynsky/xray/pull/18))

- **Phrase search with punctuation** — `xray_grep` with `phrase: true` now uses raw substring matching when the phrase contains non-alphanumeric characters (e.g., `</Property>`, `ILogger<string>`), eliminating false positives from tokenization stripping XML/code punctuation. Alphanumeric-only phrases continue to use the existing tokenized regex path. ([PR #19](https://github.com/pustynsky/xray/pull/19))

- **TypeScript call-site extraction for `xray_callers`** — `xray_callers` now works for TypeScript/TSX files. Supports method calls (`this.service.getUser()`), constructor calls (`new UserService()`), static calls, `super` calls, optional chaining (`?.`), and DI constructor parameter properties. Direction `"up"` and `"down"` both supported. ([PR #11](https://github.com/pustynsky/xray/pull/11))

- **TypeScript AST parsing** — added tree-sitter-based TypeScript/TSX definition parsing for `xray_definitions`. Extracts classes, interfaces, methods, properties, fields, enums, constructors, functions, type aliases, and variables. ([PR #9](https://github.com/pustynsky/xray/pull/9))

- **`includeBody` for `xray_definitions`** — returns actual source code inline in definition results, eliminating the need for follow-up `read_file` calls. Controlled via `maxBodyLines` and `maxTotalBodyLines` parameters. ([PR #2](https://github.com/pustynsky/xray/pull/2))

- **Substring search** — `xray_grep` now supports substring matching (enabled by default). Search term `"service"` matches tokens like `userservice`, `servicehelper`, etc. Powered by trigram index for fast lookup. ([PR #3](https://github.com/pustynsky/xray/pull/3))

- **`--metrics` CLI flag** — displays index build metrics (file count, token count, definition count, build time) when building indexes. ([PR #4](https://github.com/pustynsky/xray/pull/4))

- **Benchmarks** — added `benches/search_benchmarks.rs` with criterion-based benchmarks for index operations. ([PR #5](https://github.com/pustynsky/xray/pull/5))

- **LZ4 compression for index files** — all index files (`.idx`, `.cidx`, `.didx`) are now LZ4-compressed on disk, reducing total size by ~42% (566 MB → 327 MB). Backward compatible: legacy uncompressed files are auto-detected on load. ([PR #15](https://github.com/pustynsky/xray/pull/15))

- **`xray_callers` caps** — added `maxCallersPerLevel` and `maxTotalNodes` parameters to prevent output explosion for heavily-used methods. ([PR #12](https://github.com/pustynsky/xray/pull/12))

### Bug Fixes

- **Substring AND-mode false positives** — fixed a bug where AND-mode search (`mode: "and"`) returned false positives when a single search term matched multiple tokens via the trigram index. Now tracks distinct matched term indices per file. ([PR #16](https://github.com/pustynsky/xray/pull/16))

- **Lossy UTF-8 file reading** — files with non-UTF8 bytes (e.g., Windows-1252 `0x92` smart quotes) were silently skipped during indexing. Now uses `String::from_utf8_lossy()` with a warning log, preserving all valid content. ([PR #13](https://github.com/pustynsky/xray/pull/13))

- **Modifier bug** — fixed definition parsing issue with C# access modifiers. ([PR #6](https://github.com/pustynsky/xray/pull/6))

- **Code review fixes** — bounds checking, security validation for path traversal, stable hash for index file paths, underflow protection with `saturating_sub`, and monitoring improvements. ([PR #8](https://github.com/pustynsky/xray/pull/8))

- **Version desync** — MCP protocol version now derives from `Cargo.toml` via `env!("CARGO_PKG_VERSION")` instead of a hardcoded string. ([PR #16](https://github.com/pustynsky/xray/pull/16))

### Performance

- **Memory optimization** — eliminated forward index (~1.5 GB savings in steady-state) and added drop+reload pattern after build (~1.5 GB savings during build). Steady-state memory: ~3.7 GB → ~2.1 GB. ([PR #20](https://github.com/pustynsky/xray/pull/20))

- **Lazy parsers + parallel tokenization** — TypeScript grammars loaded lazily (only when `.ts`/`.tsx` files are encountered); content tokenization parallelized across threads. Index build time: ~150s → ~42s (3.6× faster). ([PR #14](https://github.com/pustynsky/xray/pull/14))

- **Eliminated ~100 MB allocation** — `reindex_definitions` response was serializing the entire index just to get its byte size. Replaced with `bincode::serialized_size()`. ([PR #16](https://github.com/pustynsky/xray/pull/16))

### Internal

- **Module decomposition** — extracted `cli/`, `mcp/handlers/`, and other modules from monolithic `main.rs`. ([PR #7](https://github.com/pustynsky/xray/pull/7))

- **Refactor: type safety and error handling** — introduced `SearchError` enum, eliminated duplicate type definitions, extracted `index.rs` and `error.rs` modules, fixed `total_tokens` drift in incremental updates, reduced binary size from 20.4 MB to 9.8 MB by removing incompatible SQL grammar, added 11 unit tests. ([PR #1](https://github.com/pustynsky/xray/pull/1))

- **Tips updated** — updated MCP server system prompt instructions (`src/tips.rs`). ([PR #10](https://github.com/pustynsky/xray/pull/10))

- **Documentation fixes** — various doc corrections and updates. ([PR #21](https://github.com/pustynsky/xray/pull/21))

- **Git history cache documentation and cleanup (PR 2d)** — Updated all documentation (README, architecture, MCP guide, storage model, E2E test plan, changelog) to reflect the git history cache feature. Added git cache to architecture overview table, module structure, and storage format descriptions. Verified no TODO/FIXME comments in cache module. No Rust code changes.

---

## Summary

| Metric                  | Value                       |
| ----------------------- | --------------------------- |
| Unit tests (latest)     | 1676 (with lang-rust)       |
| E2E tests (latest)      | 72                          |
| Binary size reduction   | 20.4 MB → 9.8 MB (−52%)     |
| Index size reduction    | 566 MB → 327 MB (−42%, LZ4) |
| Memory reduction        | 3.7 GB → 2.1 GB (−43%)      |
| Build speed improvement | 150s → 42s (3.6×)           |
