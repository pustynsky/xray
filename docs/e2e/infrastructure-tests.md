# Infrastructure Tests

Tests for MCP server protocol, async startup, graceful shutdown, LZ4 compression, memory management, tool routing, format versioning, and other cross-cutting concerns.

---

## MCP Server Protocol

### T25: `serve` — MCP server starts and responds to initialize

**Expected:**

- JSON-RPC response with `"serverInfo"` and `"capabilities"`
- Response includes `"tools"` capability

---

### T26: `serve` — MCP tools/list returns all tools

**Expected:**

- 15 tools: `xray_grep`, `xray_fast`, `xray_info`, `xray_reindex`, `xray_reindex_definitions`, `xray_definitions`, `xray_callers`, `xray_edit`, `xray_help`, `xray_git_history`, `xray_git_diff`, `xray_git_authors`, `xray_git_activity`, `xray_git_blame`, `xray_branch_status`
- Each tool has `name`, `description`, `inputSchema`

---

### T39: `serve` — MCP initialize includes `instructions` field

**Expected:**

- `result.instructions` mentions `xray_fast`, `xray_callers`, `includeBody`, `countOnly`
- Provides LLM-readable best practices

**Status:** ✅ Implemented

---

### T39g: `serve-workspace` — startup instructions before the workspace is known

**Expected:**

- Launch directory outside a registered workspace, with MCP roots or from a Git workspace without roots: `result.instructions` is the short language-neutral text. It routes to `xray_fast`, `xray_grep`, `xray_definitions` and `xray_callers` within the first 512 characters and covers `XRAY_SETUP_REQUIRED`
- Launch directory inside a registered workspace: `result.instructions` is the full language-aware `serve` text

**Tests:** `test_workspace_startup_instructions_hold_before_workspace_is_known`, `workspace_profiles_bootstrap_preserves_queued_requests_and_protocol_order`, `workspace_profiles_*` in `tests/shared_backend_stdio.rs`

**Status:** ✅ Implemented

---

### T39a: `serve` — MCP initialize instructions adapt to `--ext` configuration

**Expected:**

- `--ext sql` → `"NEVER READ .sql FILES DIRECTLY"` (only sql)
- `--ext xml` (no parsers) → `"xray_definitions is not available"`
- `--ext cs,ts,sql` → all three in NEVER READ rule

**Unit tests:** `test_render_instructions_empty_extensions`, `test_initialize_def_extension_filtering`

**Status:** ✅ Implemented

---

### T39b: `serve` — MCP initialize instructions include named policy wrapper

**Expected:**

- `result.instructions` starts with `=== XRAY_POLICY ===`
- Ends with `================================`

---

### T39c: `serve` — Adaptive policy reminder and persistent next-step hints

**Expected:**

- Default `adaptive` mode schedules policy reinforcement on the first response, every 25 responses, and after 30 minutes without a response
- `XRAY_POLICY_REMINDER=always|off` forces or suppresses the policy independently of `XRAY_GUIDANCE_PREFIX`; parser unit tests also cover the documented truthy/falsy aliases
- With default text-prefix presentation, a scheduled response carries the framed banner plus the compact enforcement line; later hint/warning-only prefixes are compact and unframed
- With `XRAY_GUIDANCE_PREFIX=0`, the same schedule controls the full `summary.policyReminder` field
- Selected tools keep `nextStepHint` regardless of policy cadence
- JSON error envelopes participate in the same cadence

---

### T39d: `serve` — MCP initialize instructions route by intent

**Goal:** With a source parser active, verify that `initialize.result.instructions` routes directly to Xray without a compulsory overview or help call.

**Expected:**

- `result.instructions` contains `INTENT -> TOOL MAPPING` section with at least these pairs:
  - `xray_grep showLines=true` (context-around-match intent)
  - `xray_definitions name=["X"] includeBody=true` (read source intent)
  - `containsLine=N` (stack-trace intent)
  - `xray_edit with multiple edits` (replace-in-files intent)
  - `xray_fast pattern=["*"] dir='<path>' dirsOnly=true` (list-dir intent)
- Read identified targets directly. Batch compatible names, not versioned targets, continuations or distinct scopes.
- `INTENT -> TOOL MAPPING` precedes `MANDATORY PRE-FLIGHT CHECK`, then `NEVER READ` and `ANTI-PATTERNS`.
- `STRATEGY RECIPES` contains an on-demand `xray_help` reference and conditional steps, prioritizing necessary evidence over a fixed call quota. Individual recipe bracket-labels are not inlined.

**Unit tests:** `test_instructions_has_intent_mapping`, `test_instructions_has_preflight_check`, `test_instructions_prioritize_evidence_over_call_counts`, `test_instructions_section_order`, `test_instructions_strategy_recipes_trimmed`, `test_guidance_keeps_known_reads_direct_and_help_optional`

**Status:** ✅ Implemented (unit test coverage)

---

### T39e: `serve` — full policyReminder contains INTENT->TOOL oneliner

**Goal:** Validate the full policy object used by legacy JSON presentation; default prefix presentation deliberately substitutes the shorter compact enforcement line, while initialize instructions carry the complete routing policy.

**Expected:**

- Every emitted full `summary.policyReminder` contains the substring `INTENT->TOOL:` (`xray_grep`, `xray_definitions`, `xray_callers`, `xray_edit`, `xray_fast`, etc.)
- The oneliner lists at least these intent→tool pairs:
  - `context-around-match->xray_grep showLines`
  - `read-method-body->xray_definitions includeBody`
  - `stack-trace (file:line)->xray_definitions containsLine`
  - `replace-in-files->xray_edit`
  - `list-dir->xray_fast dirsOnly`
  - `find-callers->xray_callers`
- The oneliner is present regardless of whether `--ext` (indexed extensions) is configured
- Error responses include the INTENT oneliner when cadence emits the reminder

**Unit tests:** `test_build_policy_reminder_has_intent_oneliner`, `test_build_policy_reminder_intent_oneliner_without_extensions`

**Status:** ✅ Implemented (unit test coverage)


### T39f: `serve` — MCP initialize instructions contain v3 read/search/edit symmetry (TERMS block, tool-name-agnostic edit rule, MISCONCEPTION ALERT, Q3 pre-flight, EXCEPTIONS)

**Goal:** Verify that `XRAY_POLICY` gives read, search and edit rules equal priority, identifies exceptions and explains how to recover from using the wrong tool.

**Expected:**

- `result.instructions` contains a `=== TERMS ===` definitions block that:
  - defines `"xray tools"` and `"built-in tools"`
  - explicitly notes that built-in tool names differ per LLM host
  - appears BEFORE the `CRITICALLY IMPORTANT` (CRITICAL OVERRIDE) section
- The edit rule is **tool-name-agnostic**:
  - headline reads `NEVER USE your built-in edit tools for EDITING existing text files, regardless of file extension.`
  - explicitly says `xray_edit works on ALL text files (UTF-8), NOT only on indexed extensions`
  - explains `xray_edit operates on BYTES, not on AST` (or equivalent)
- The edit rule contains a `MISCONCEPTION ALERT` block that:
  - quotes the exact wrong pattern (`"this file is not indexed"`)
  - explicitly says `WRONG` and `has NO extension filter`
- The edit rule contains explicit `EXCEPTIONS`:
  - CREATING new files — built-in whole-file-write tool acceptable
  - FULL FILE REWRITE >200 lines — built-in whole-file-write tool acceptable
  - BINARY files / byte-exact preservation — built-in tool with justification
- `MANDATORY PRE-FLIGHT CHECK` covers intent (Q1), READ/SEARCH/EDIT scope (Q2) and justification (Q3). Small edits alone are `UNJUSTIFIED`; habit and familiarity do not qualify. Switch back to Xray after a misstep.
- For both content-only and mixed profiles, check that a permitted exact raw read is limited to context or edit ranges unavailable through structural tools and scoped content search (`test_guidance_raw_read_exception_covers_content_only_files`).
- `xray_edit` instructions explain that editing is independent of indexed extensions and batches are best effort. Check destinations, reported committed paths and retained backups before retrying.
- All three operation rules (READ / SEARCH / EDIT) continue to use `NEVER` at symmetric severity:
  - READ: `NEVER READ .{ext} FILES DIRECTLY`
  - EDIT: `NEVER USE your built-in edit tools for EDITING`
  - SEARCH: `NEVER USE search_files`
- The edit rule appears at full strength even when `--ext` is empty (xray_edit is extension-agnostic)
- The `=== TERMS ===` block is present regardless of `--ext` configuration

**Unit tests:** `test_instructions_has_terms_block`, `test_instructions_terms_block_before_critical_override`, `test_instructions_edit_rule_is_tool_name_agnostic`, `test_instructions_edit_rule_has_misconception_alert`, `test_instructions_edit_rule_has_exceptions`, `test_instructions_preflight_has_q3_justification`, `test_instructions_preflight_q1_q2_q3_symmetric`, `test_instructions_anti_pattern_extension_based_edit`, `test_instructions_cost_reality_has_multiblock_example`, `test_instructions_symmetric_severity_across_operations`, `test_instructions_no_hardcoded_builtin_names_in_edit_rule`, `test_instructions_edit_rule_works_without_def_extensions`, `test_instructions_terms_block_always_present`

**Status:** ✅ Implemented (unit test coverage)

---


### T40a: `serve` — `xray_help` includes policy reminder but omits next-step hint

**Expected:**

- `summary.policyReminder` present
- `summary.nextStepHint` absent

---

## Tips / Help

### T40: `serve` — MCP xray_help returns best practices

**Expected:**

- `bestPractices` array (6 items)
- `performanceTiers` object
- `toolPriority` array

---

### T42: `tips` / `xray_help` — Strategy recipes present

**Expected:**

- "Architecture Exploration", "Call Chain Investigation", "Stack Trace / Bug Investigation" recipes
- `strategyRecipes` array with 3+ entries

---

### T42b: `tips` / `xray_help` — Query budget and multi-term tips

---

### T42c: `tips` / `xray_help` — Code Review strategy recipe

---

### T-DYNAMIC-HELP: `xray_help` dynamic language scope

**Expected:**

- `bestPractices` contains actual language names ("Rust") instead of generic text

**Covered by:** `test_tips_no_hardcoded_language_lists`

---

### T107: `xray_help` — Response structure validation

**Unit test:** `test_xray_help_response_structure`

---

### T108: `xray_info` — Response structure validation

**Unit test:** `test_xray_info_response_structure`

---

## Dynamic Tool Descriptions

### T-DYNAMIC-DESCS: Dynamic tool descriptions based on active extensions

**Expected:**

- `--ext rs` → descriptions contain "Rust", not "C#" or "TypeScript"
- `--ext xml` (no parsers) → descriptions contain "not available"
- `--ext cs,rs,sql` → descriptions contain "C# and Rust" + SQL note

**Unit tests:** `test_tool_definitions_rust_only`, `test_tool_definitions_empty_extensions`, `test_format_supported_languages_*` (16 tests)

**Status:** ✅ Implemented

---

## Token Budget

### T-TOKEN-BUDGET: Tool definitions stay within token budget

**Expected:**

- Total word count < 4,125 words (~5,500 tokens)
- `xray_help` has `parameterExamples`

**Unit tests:** `test_tool_definitions_token_budget`, `test_render_json_has_parameter_examples`

**Status:** ✅ Implemented

---

## LZ4 Compression

### T-LZ4: LZ4 index compression and backward compatibility

**Expected:**

- Index files start with `LZ4S` magic bytes
- stderr shows compression ratio log
- Legacy uncompressed files still loadable

**Unit tests:** `test_save_load_compressed_roundtrip`, `test_load_compressed_legacy_uncompressed`, `test_compressed_file_smaller_than_uncompressed`

---

## Async MCP Server Startup

### T-ASYNC-01: `xray_grep` returns "building" when content index not ready

**Expected:** `isError: true`, message: "being built in the background"

**Unit test:** `test_dispatch_grep_while_content_index_building`

---

### T-ASYNC-02: `xray_definitions` returns "building" when def index not ready

**Unit test:** `test_dispatch_definitions_while_def_index_building`

---

### T-ASYNC-03: `xray_callers` waits for both indexes

**Expected:** `INDEX_BUILDING` with `phase: "definition"` while definitions load,
then `phase: "content"` if content is still loading. Once both are ready, retrying
the same request finds the caller.

**Unit tests:** `test_dispatch_callers_while_def_index_building`, `test_dispatch_callers_waits_for_content_then_finds_caller`

---

### T-ASYNC-04: `xray_fast` returns "building" when content index not ready

**Unit test:** `test_dispatch_fast_while_content_index_building`

---

### T-ASYNC-05: `xray_reindex` blocked only by `content_building` flag (not `content_ready`)

After the workspace-switch fix, `xray_reindex` is NOT blocked by `content_ready=false` —
it can run even when no index is loaded (needed for workspace switch). Concurrent build
protection uses a separate `content_building` flag with `compare_exchange`.

**Unit tests:** `test_dispatch_reindex_not_blocked_when_content_not_ready`, `test_dispatch_reindex_blocked_when_content_building`, `test_dispatch_reindex_definitions_blocked_when_def_building`

---

### T-ASYNC-06: `xray_help` and `xray_info` work during index build

**Unit test:** `test_dispatch_help_works_while_index_building`

---

### T-ASYNC-08: Tools work normally after background build completes

---

### T-ASYNC-09: Pre-built index loads synchronously

---

## Graceful Shutdown

### T-SHUTDOWN: Save-on-shutdown — indexes persist after graceful server stop

**Expected:**

- The watched edit is searchable before EOF, but the fixture's seeded cache has not changed yet.
- The server exits cleanly after EOF without a forced stop and updates the fixture's cache.
- A new server without a watcher loads that cache from disk, finds the edited token in the
  fixture, and no longer finds the original token.

**Unit test:** `test_watch_index_survives_save_load_roundtrip`

---

### T-CTRLC: Graceful shutdown on Ctrl+C (SIGTERM/SIGINT)

**Expected:**

- Server prints save message, exits with code 0
- No panic or error messages

**Note:** Manual test only.

---

## Serialization Safety

### T-F07-SERIALIZATION: MCP server handles serialization errors gracefully

**Expected:**

- Server does NOT panic on serialization failure
- Returns JSON-RPC `-32603` internal error

**Unit tests:** `test_safe_to_value_returns_error_on_serialization_failure`

---

## Memory Management

### T-DEBUG-LOG: `serve --debug-log` — Debug logging

**Expected:**

- stderr contains `[debug-log]` and `[memory]` lines
- File `%LOCALAPPDATA%/xray/<prefix>.debug.log` created

**Unit tests:** `test_create_debug_log_file_creates_file_with_header`, `test_log_request_format`, `test_log_response_format`

---

### T-MEMORY-ESTIMATE: `xray_info` — Memory estimates in response

**Expected:**

- `memoryEstimate.contentIndex` with `invertedIndexMB`, `trigramTokensMB`, etc.
- `memoryEstimate.definitionIndex` with `definitionsMB`, `callSitesMB`, etc.
- `memoryEstimate.process` with `workingSetMB`, `peakWorkingSetMB`, `commitMB`

**Unit tests:** `test_estimate_content_index_memory_empty`, `test_estimate_content_index_memory_nonempty`

---

### T-MI-COLLECT: `mi_collect(true)` — Memory decommit after build+drop+reload

**Expected:**

- WS after `mi_collect` < WS after `drop`
- WS after `reload` < WS at `finished`

**Unit test:** `test_force_mimalloc_collect_does_not_panic`

---

### T-MI-COLLECT-REINDEX: Memory decommit after MCP reindex

**Expected:**

- `rebuildTimeMs` includes drop+reload overhead
- Working Set returns to near-baseline after reindex

---

## Format Versioning

### T-FORMAT-VERSION: Index format version validation

**Expected:**

- The server explicitly rejects the fixture's version-0 content cache and rebuilds it
  from source. An MCP query finds the new token and not the original token.
- A second server loads the replacement cache without rebuilding and returns the
  same query results, proving valid-cache reuse.

**Unit tests:** multiple tests across `index_tests.rs`, `storage_tests.rs`, and `cache_tests.rs` (e.g. `test_load_index_rejects_format_version_mismatch`, `test_def_index_format_version_legacy_zero_returns_err`, `test_content_index_format_version_mismatch_returns_err`, `test_is_valid_for_checks_format_version`)

---

### T-STALE-CACHE: Stale index cache skipped when extensions change

**Expected:**

- stderr: `Skipping — extensions mismatch`
- Server rebuilds with correct extensions

**Unit tests:** `test_find_def_index_skips_stale_extensions`, `test_find_content_index_skips_stale_extensions`

**Status:** ✅ Covered by 2 unit tests

---

## Watcher / Incremental Updates

### T-TOMBSTONE: Definition index tombstone compaction during `--watch`

**Expected:**

- `totalDefinitions` reflects active definitions only (not Vec length with tombstones)
- Auto-compaction after stable batches when tombstones reach 50% of retained definitions

**Unit tests:** `test_compact_removes_tombstones`, `test_auto_compact_waits_until_50_percent_tombstones`

---

### T-RECONCILE: Watcher startup reconciliation — catches stale cache files

**Expected:**

- Added/modified/deleted files while server was offline are detected and fixed
- stderr: `Definition index reconciliation complete` with `added`, `modified`, `removed` counts
- Lock-free parsing (Phase 3 without lock, Phase 4 write lock <500ms)

**Unit tests:** `test_reconcile_adds_new_file`, `test_reconcile_removes_deleted_file`, `test_reconcile_detects_modified_file`, `test_reconcile_skips_unchanged_files` (in `src/definitions/definitions_tests.rs`)

---

### T-WATCHER-DEBOUNCE: Watcher debounce starvation fix (2026-03-16)

**Scenario:** Watcher flushes within 3s even under continuous file changes

1. Start server with `--watch`
2. Create 100 files in rapid succession (interval < 500ms each)
3. Verify that the content index is updated within 3-5 seconds (not waiting for complete silence)

**Expected:** `MAX_ACCUMULATE` (3s) forces batch processing even when events arrive continuously.
**Regression:** Previously, continuous events prevented the debounce timeout from firing.

---

## Changes Not CLI-Testable (Covered by Unit Tests)

| Change | Unit Test | Description |
|--------|-----------|-------------|
| `.git/` filtering in watcher | `test_is_inside_git_dir` | Watcher skips `.git/` directory |
| `batch_purge_files` | `test_batch_purge_files_*` (3 tests) | Single-pass batch purge for git pull scenarios |
| `shrink_to_fit()` after `retain()` | (behavioral) | Release excess capacity |
| `sorted_intersect` | (behavioral) | Better cache locality in `callers.rs` |

---

## Chunked Build

### T-CHUNKED-BUILD: Chunked build for peak memory reduction

**Expected:**

- Files processed in macro-chunks of 4096
- Same results as non-chunked build
- `force_mimalloc_collect()` after each chunk

**Unit tests:** `test_chunked_def_build_multiple_files_correct_counts`, `test_chunked_def_build_single_vs_multi_thread_consistency`, `test_chunked_content_build_multiple_files_correct_file_ids`, `test_chunked_content_build_single_vs_multi_thread`

---

## Tool Routing

### T-ROUTING-01: Source code exploration → xray_definitions

**Expected tool:** `xray_definitions` with `includeBody=true`, NOT built-in file reading

---

### T-ROUTING-02: Call chain investigation → xray_callers

**Expected tool:** `xray_callers` with `class`, NOT `xray_grep`

---

### T-ROUTING-03: File editing → xray_edit

**Expected tool:** `xray_edit`, NOT `apply_diff`

---

### T-ROUTING-04: Content search → xray_grep

**Expected tool:** `xray_grep`, NOT built-in regex search

---

### T-ROUTING-05: Non-indexed file → xray_grep or built-in

**Expected:** `xray_grep` for content index files, built-in for others

---

### T-ROUTING-06: Instructions structure validation (automated)

**Unit tests:** `test_task_routing_*`, `test_routing_critical_tools_have_hints`, `test_instructions_token_budget`

---

## Reindex Operations

### T85: `xray_reindex_definitions` — Successful reindex

**Expected:**

- `status: "ok"` with metrics

**Unit test:** `test_reindex_definitions_success`

---

### T86: `xray_reindex` — Invalid directory error

**Expected:**

- `isError: true` for non-existent directory

**Unit test:** `test_xray_reindex_invalid_directory`

---

### T-REINDEX-SECURITY: Invalid or outside directory

**Expected:**

- `isError: true` for directory outside `--dir` scope

---

### T-VAL-05: `xray_fast` — Empty pattern returns error

**Unit test:** `test_xray_fast_empty_pattern_returns_error`


---

## Workspace Switch (2026-03-16)

### T-WS-UNRESOLVED: Server started without `--dir`, CWD has no source files

**Scenario (manual — requires Cline/Roo):**
1. Configure MCP without `--dir`: `{ "command": "xray", "args": ["serve", "--ext", "rs", "--definitions"] }`
2. Start server from a CWD without `.rs` files (e.g., VS Code install dir)

**Expected:**
- stderr: `Workspace UNRESOLVED`
- `xray_definitions` returns `WORKSPACE_UNRESOLVED` error with hint
- `xray_reindex` is NOT blocked (can be called to fix workspace)
- `content_ready = false`, `def_ready = false`
- No indexes built, no watcher started, no git cache built

**Unit tests:** `test_determine_initial_binding_dot_without_sources`, `test_dispatch_reindex_not_blocked_when_content_not_ready`

---

### T-WS-MISSING-DIR: Explicit `--dir` does not exist or points to a file

**Scenario (stdio JSON-RPC, including the default shared-backend entry point):**
1. Confirm `C:\Repos\DoesNotExist_XrayE2E` does not exist.
2. Start `xray serve --dir C:\Repos\DoesNotExist_XrayE2E --ext rs,md --definitions`.
3. Send `initialize` without capabilities, then `notifications/initialized`.
4. Call `xray_grep {"terms":["xray"],"countOnly":true}`.
5. Try `xray_reindex {"dir":"<another-missing-directory>"}`, then `xray_reindex {}`. After each error, repeat the grep and confirm it still reports `WORKSPACE_UNRESOLVED`. Then call `xray_reindex {"dir":"<repo>\docs"}` and repeat the grep.
6. In a fresh process, initialize with `capabilities.roots.listChanged=true`.
7. Answer the server's `roots/list` request with `{"roots":[{"uri":"file:///<repo>/docs"}]}`.
8. Call `xray_reindex {}`.
9. Repeat the initial error check with `--dir` pointing to an existing file.

**Expected:**
- Startup succeeds in private, unresolved mode without a shared backend, index build or watcher.
- stderr contains `workspace UNRESOLVED` with `reason="directory does not exist"`.
- The first grep returns `isError: true`, `WORKSPACE_UNRESOLVED` and `does not exist`, not `INDEX_BUILDING` or a misleading `--dir .` message.
- Manual reindex returns `status: "ok"` and `files > 0`; the next grep has `summary.totalOccurrences > 0`.
- The roots-capable session receives `roots/list`; after the reply, reindex returns `status: "ok"` and `summary.serverDir` points to `<repo>\docs`.
- Neither recovery path requires restarting the server.
- A failed reindex preserves the previous workspace status, including unresolved startup and an unfinished roots-based switch.
- An existing explicit directory, even an empty one, remains pinned and resolved.

**Unit tests:** `test_determine_initial_binding_explicit_path`, `test_determine_initial_binding_missing_explicit_path_is_unresolved`, `test_determine_initial_binding_explicit_file_path_is_unresolved`, `test_unresolved_missing_dir_reports_missing_directory`, `test_unresolved_existing_dir_reports_no_source_files`.

**Integration tests:** `missing_explicit_dir_uses_private_server_and_recovers`, `explicit_file_dir_uses_private_unresolved_server`.

**Rollback tests:** `test_rollback_workspace_state_restores_all_fields`, `test_workspace_switch_panic_guard_preserves_unresolved_and_reindexing_status`, `test_definition_reindex_publish_failure_preserves_unresolved_workspace`.

---

### T-WS-ROOTS-LIST: Workspace switch via roots/list resets ready flags

**Scenario (manual — requires MCP client with roots support):**
1. Start server with `--dir .` (Unresolved)
2. Client responds to `roots/list` with project directory
3. LLM calls `xray_reindex`

**Expected:**
- After roots/list: `ws.status = Reindexing`, `content_ready = false`, `def_ready = false`
- `xray_definitions` returns `WORKSPACE_REINDEXING` error (not 0 results!)
- After `xray_reindex`: content + def indexes loaded, `ws.status = Resolved`
- Response includes `defIndexAction` (`loaded_cache`, `background_build`, or `build_in_progress` when an active worker will rebuild the latest workspace)

---

### T-WS-CROSS-LOAD: xray_reindex cross-loads definition index on workspace switch

**Scenario (manual):**
1. Server running on Project A with both indexes loaded
2. LLM calls `xray_reindex(dir=ProjectB)`

**Expected:**
- Content index loaded for Project B
- Definition index cross-loaded from cache (if available)
- If no def cache: background build started, `def_ready = false`
- Watcher restarted for new directory (if `--watch`)
- Git cache cleared and rebuilt in background
- File-list index invalidated

---

### T-WS-WATCHER-RESTART: Watcher generation-based restart

**Scenario (manual):**
1. Server running with `--watch` on Project A
2. LLM calls `xray_reindex(dir=ProjectB)`
3. Modify a file in Project B

**Expected:**
- Old watcher stops (generation mismatch detected at next timeout)
- New watcher starts for Project B
- File changes in Project B are tracked
- stderr: `Watcher generation changed, exiting` + `File watcher restarted for new workspace`

---

### T-WS-SEQUENTIAL: Multiple sequential workspace switches

**Scenario (manual):**
1. `xray_reindex(dir=A)` → workspace A
2. `xray_reindex(dir=B)` → workspace B
3. `xray_reindex(dir=C)` → workspace C

**Expected:**
- Each switch loads correct indexes
- Old watchers exit (generation counter increments)
- No resource leaks (old threads exit cleanly)

---

### T-AGE-HOURS-FRESHNESS: `ageHours` measures time since the index scan watermark

**Scenario:**
1. Start server with `--watch`, load cached index with old `created_at`
2. Modify a file → watcher incremental update fires
3. Call `xray_info` → check `ageHours`

**Expected:**
- After successful reconciliation with changes, age is measured from the scan start.
- A targeted watcher update does not reset age. Verify the changed results and, for definitions and callers, the new `resultStatus.indexGeneration`.
- Reconciliation without changes does not reset age.
- Reconciliation uses `walk_start` (not `now()`) to avoid race condition with files modified during tokenization phase

**Unit tests:** `test_reconcile_adds_new_file`, `test_reconcile_skips_unchanged_files`, `test_reconcile_nonblocking_adds_new_files`, `test_reconcile_nonblocking_no_changes`, `test_process_batch_dirty_file` (content watermark preserved), `watcher_targeted_definition_update_preserves_missed_edit` (definition generation advances without hiding a missed edit).

**E2E tests:** `T-RECONCILE` (watcher-startup-reconciliation), `T-BATCH-WATCHER` (batch-watcher-multi-file-update)

---

### T-WORKER-PANICS: worker_panics observability in xray_info (P0-1, 2026-04-18)

**What changed:** `ContentIndex` and `DefinitionIndex` now track `worker_panics: usize` — incremented when a worker thread panics during parallel index build. `xray_info` exposes `workerPanics` and `degraded: true` for any index with panics > 0.

**Manual test scenario:**
1. Start xray server normally
2. Call `xray_info` — verify `workerPanics` field is absent (or 0) and `degraded` is absent
3. (Inject panic via unit test) verify `workerPanics=N` and `degraded=true` appear in content index entry
4. Save/load index round-trip — verify `worker_panics` value is preserved

**Unit tests:** `test_worker_panics_preserved_in_serialization_roundtrip`, `test_worker_panics_default_is_zero`, `test_xray_info_worker_panics_shows_degraded`, `test_xray_info_no_degraded_when_no_panics`

---

### T-RENAME-INVALIDATION: File rename triggers file index rebuild (P0-2, 2026-04-18)

**What changed:** `should_invalidate_file_index()` helper in `watcher.rs` now correctly matches `Modify(Name(_))` (cross-platform rename event) in addition to `Create`, `Remove`, and `Modify(Any)`. Previously only `Modify(Any)` was matched, so rename events on Linux/inotify were silently dropped. Subsequently (MCP-WCH-001) the helper was widened further: data-only modifications (`Modify(Data)`, `Modify(Other)`, `Modify(Metadata)`) also invalidate, because notify-rs delivers those event kinds for newly-created files on Windows/macOS — strict filtering hid them from `xray_fast` until the periodic rescan ran. Access events still do NOT invalidate.

**Manual test scenario:**
1. Start xray server in watch mode: `xray serve --dir <dir> --watch`
2. Rename a file: `mv old.rs new.rs`
3. Call `xray_fast pattern='new'` — verify `new.rs` appears in results
4. Call `xray_fast pattern='old'` — verify `old.rs` no longer appears

**Unit tests:** `test_should_invalidate_file_index_create`, `test_should_invalidate_file_index_remove`, `test_should_invalidate_file_index_rename_triggers_rebuild`, `test_should_invalidate_file_index_modify_any`, `test_should_invalidate_file_index_data_change_invalidates`, `test_should_invalidate_file_index_modify_other_and_metadata_invalidate`, `test_should_invalidate_file_index_access_does_not_invalidate`

---

### T-REINDEX-ROLLBACK: Workspace state rollback on failed reindex (P0-3, 2026-04-18)

**What changed:** `handle_xray_reindex_inner()` now calls `rollback_workspace_state()` on both error paths (first build failure and reload→rebuild failure). Previously a failed reindex left the server bound to the new (invalid) directory with a corrupt index.

**Manual test scenario:**
1. Start xray server bound to `dir_A`
2. Call `xray_reindex dir=<nonexistent_path>` — expect error response
3. Verify server is still bound to `dir_A` (call `xray_info` and check `directory` field)
4. Verify subsequent `xray_grep` still returns results from `dir_A`

**Unit tests:** `test_xray_reindex_invalid_directory`

---

### T-CLIPPY-GATE: CI clippy gate (P0-4, 2026-04-18)

**What changed:** `.github/workflows/clippy.yml` added — runs `cargo clippy --workspace -- -D warnings` on every push and PR. Also fixed all existing clippy warnings: empty doc comment lines, unnecessary_unwrap, explicit_counter_loop, manual_unwrap_or_default, too_many_arguments.

**Verification:** Push any branch — GitHub Actions runs clippy job. Any new warning fails the build.

**Unit tests:** N/A (CI gate)

---

### T-SYMLINK-SUBDIR: Symlinked subdirectory operations across MCP path checks (2026-04-20)

**What changed:** Five MCP-tool path checks (`classify_for_sync_reindex` in `edit.rs`, `dir_is_outside` in `fast.rs`, `validate_search_dir` + `resolve_dir_to_absolute` in `utils.rs`, `subdir_entry_filter` in `fast.rs`) previously called `std::fs::canonicalize()` for path comparison. Since the indexer uses logical paths via `WalkBuilder::follow_links(true)`, canonicalize-based checks falsely rejected symlinked subdirectories (the canonical real path lies outside the workspace root). All five sites now use logical-first comparison via the new `code_xray::is_path_within` helper (with canonical fallback only for 8.3 short names and `..` traversal protection). `subdir_entry_filter` builds its prefix from logical `clean_path`, with a canonical-equivalence fallback only for the boolean "is dir ≡ root?" decision.

**Manual test scenario:**
1. Create a symlinked subdirectory under the workspace root:
   ```powershell
   # As Administrator (or with developer mode enabled)
   New-Item -ItemType SymbolicLink -Path C:\Repos\Xray\docs\personal -Target D:\Personal\xray-notes
   ```
2. Add a `.md` file inside the symlink target.
3. With xray serving `C:\Repos\Xray`, run from an MCP client:
   - `xray_edit path='docs/personal/note.md' operations=[...]` — must succeed (no `skippedReason: outsideServerDir`); response includes `contentIndexUpdated: true`.
   - `xray_fast pattern='*' dir='docs/personal'` — must return the file (no `dir_is_outside`).
   - `xray_grep terms='...' dir='docs/personal'` — must search the symlinked tree (no `directory is outside workspace`).

**Expected:** All three calls succeed against the symlinked subdir, mirroring behavior on regular subdirectories. The `xray_edit` real-write path also performs sync reindex (response includes `contentIndexUpdated: true`).

**Unit tests:** `test_is_path_within_exact_root_accepted`, `test_is_path_within_relative_dotdot_resolving_inside_accepted`, `test_is_path_within_through_symlinked_subdir`, `test_is_path_within_traversal_rejected`, `test_is_path_within_relative_dotdot_escape_still_rejected`, `test_classify_for_sync_reindex_through_symlinked_subdir`, `test_validate_search_dir_through_symlinked_subdir`, `test_resolve_dir_to_absolute_through_symlinked_subdir`, `test_xray_fast_subdir_filter_through_symlinked_subdir` (gated on `#[cfg(windows)]` where they create real symlinks via `std::os::windows::fs::symlink_dir`). The `dir_is_outside` boolean used by `xray_fast` is exercised end-to-end via `test_xray_fast_subdir_filter_through_symlinked_subdir`.

---
