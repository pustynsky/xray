//! MCP tool handlers — dispatches tool calls to specialized handler modules.

mod advisory_hints;
mod callers;
mod csharp_receiver_types;
mod arg_validation;
mod definitions;
mod edit;
mod file_scope;
mod fast;
mod git;
mod grep;
mod info_coverage;
pub(crate) mod token_regex;
pub(crate) use grep::{schedule_watcher_trigram, start_warm_trigram_index, warm_trigram_index};
pub(crate) mod utils;
mod body_delivery;
pub(crate) use body_delivery::transport_limit as response_transport_limit;
#[cfg(test)]
pub(crate) use body_delivery::with_transport_limit;
#[cfg(feature = "lang-xml")]
mod xml_on_demand;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tracing::{info, warn};

use crate::mcp::protocol::{ToolCallResult, ToolDefinition};
use crate::{
    build_content_index, clean_path, load_content_index, find_content_index_for_dir,
    ContentIndex, ContentIndexArgs, FileIndex,
    DEFAULT_MIN_TOKEN_LEN,
};
use crate::definitions::DefinitionIndex;
use crate::git::cache::GitHistoryCache;
use self::info_coverage::ReadStatus;

// Re-export for use by tests (crate-internal only)
#[cfg(test)]
pub(crate) use self::callers::find_containing_method;
#[cfg(test)]
pub(crate) use self::callers::resolve_call_site;

#[cfg(test)]
pub(crate) static PROCESS_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Number of tools advertised by `tools/list`.
/// Keep this in sync with `tool_definitions_with_runtime`; server protocol trace
/// uses it to avoid rebuilding full tool descriptions during initialize logging.
pub const TOOL_DEFINITION_COUNT: usize = 15;

/// Return all tool definitions for tools/list.
/// `def_extensions` — file extensions with definition parser support (e.g., ["cs", "rs"]).
/// Used to dynamically generate language lists in xray_definitions and xray_callers descriptions.
pub fn tool_definitions(def_extensions: &[String]) -> Vec<ToolDefinition> {
    tool_definitions_with_runtime(def_extensions, false)
}

pub fn tool_definitions_with_runtime(def_extensions: &[String], xml_on_demand_available: bool) -> Vec<ToolDefinition> {
    let lang_list = crate::tips::format_supported_languages(def_extensions);
    let xml_definition_note = if xml_on_demand_available {
        " XML on-demand: use one file (.xml, .config, .csproj, .vbproj, .fsproj, .vcxproj, .nuspec, .vsixmanifest, .manifestxml, .appxmanifest, .props, .targets, .resx), not a directory (use xray_fast). Supply containsLine or name. Element names take priority over leaf text (>=3 chars, matchedBy='textContent'). Leaf matches promote to the parent, grouped by parent with matchedChild or matchedChildren."
    } else {
        ""
    };
    // Single source of truth for the closed `kind` enum exposed via
    // `xray_definitions.kind`. Derived from `DefinitionKind::ALL_KINDS` so the
    // schema and the runtime validator (`utils::read_kind_array`) cannot drift.
    let kind_enum: Vec<&'static str> = crate::definitions::DefinitionKind::ALL_KINDS
        .iter()
        .map(|k| k.as_str())
        .collect();
    let mut tools = vec![
        ToolDefinition {
            name: "xray_grep".to_string(),
            description: "PREFERRED content search. ALWAYS use instead of built-in or shell text search (grep, rg, search_files) for indexed files. Built-in fallback: hidden, ignored or unindexed files. Language-agnostic. Supports token, substring (default), regex, phrase, and lineRegex modes; multi-term OR/AND; scope and exclusion filters. Results use deterministic relevance ranking. Pagination runs after ranking and substring-OR auto-balance but before previews; `maxResults` is page size and `continuationToken` advances by complete files actually returned. `countOnly` is global and rejects cursors. Narrow with dir/ext/excludeDir for focused results. Each `terms` array entry is preserved, including literal commas.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "terms": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Search terms, one entry per term; OR/AND via mode. Dedup: case-insensitive token/substring/phrase, exact token-regex/lineRegex source. Commas within entries are preserved."
                    },
                    "dir": {
                        "type": "string",
                        "description": "Directory to search (default: server's --dir). Supports both absolute and relative paths — relative paths are resolved against server_dir. If a FILE path is passed, it is auto-converted to its parent directory + file= basename filter; the response includes a `dirAutoConverted` note explaining the conversion. To narrow to a specific file, prefer `file='<name>'` directly."
                    },
                    "file": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Match any path/basename substring (case-insensitive; slash/backslash equivalent). AND with dir/ext/excludeDir."
                    },
                    "ext": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "File extension filter. Each array entry is one extension (without dot); multiple entries = OR — e.g., [\"rs\",\"toml\"]. Default: all indexed."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["or", "and"],
                        "description": "Multi-term mode: 'or' = ANY term (default), 'and' = ALL terms."
                    },
                    "regex": {
                        "type": "boolean",
                        "description": "Whole-token regex, including alternatives. Preserves source syntax; case-insensitive by default, overridable with inline flags."
                    },
                    "phrase": {
                        "type": "boolean",
                        "description": "Exact phrase match on raw file content (default: false). Matches literal strings including XML tags, angle brackets, slashes — no escaping needed. Example: terms=['<MaxRetries>3</MaxRetries>'], phrase=true finds the exact XML tag. Multi-phrase OR/AND via the `terms` array."
                    },
                    "lineRegex": {
                        "type": "boolean",
                        "description": "Line-anchored regex search (default: false). Auto-enables regex=true and disables substring. Unlike default regex (which matches against tokenized index entries — alphanumeric+underscore only), lineRegex applies the pattern to each line of file content with `multi_line=true` and `crlf=true`, so `^` and `$` anchor to logical line boundaries on BOTH `\\n` (Unix) and `\\r\\n` (Windows/CRLF) input — `terms=[\"\\}$\"]` matches lines ending in `}` even on Windows-edited files. Patterns may contain spaces, punctuation, brackets, etc. Required for: markdown headings (`^## `), C# attributes (`^\\s*\\[Test\\]`), function signatures (`^pub fn`), end-of-line braces (`\\}$`). Each `terms` array entry is one regex pattern, taken verbatim — literal `,` inside a pattern is preserved (CSV-shape, log prefixes). Whitespace inside patterns is significant — patterns are NOT trimmed. Case-SENSITIVE by default; use inline flag `(?i)` for case-insensitive (e.g. `terms=[\"(?i)^todo:\"]`). Include a distinctive word of 3+ characters, anywhere in the pattern and in every alternative of a `|`, so that only files containing it are read; otherwise every file in scope is read from disk, so narrow it via ext/dir/file. Mutually exclusive with phrase=true."
                    },
                    "showLines": {
                        "type": "boolean",
                        "description": "Include source lines (default: false). Ignored by filesOnly/invert; preview reads and stale-line checks are skipped."
                    },
                    "contextLines": {
                        "type": "integer",
                        "description": "Context lines before/after each match, requires showLines (default: 0)"
                    },
                    "maxResults": {
                        "type": "integer",
                        "description": "Page size after final stable ranking (default: 50, 0=all remaining)"
                    },
                    "offset": {
                        "type": "integer",
                        "description": "Ranked file offset (default: 0). Cannot be combined with continuationToken or countOnly."
                    },
                    "continuationToken": {
                        "type": "string",
                        "description": "Next page: repeat this query with the token, omit offset; stop when absent. Cannot be combined with countOnly."
                    },
                    "excludeDir": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Directory names to exclude"
                    },
                    "exclude": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Path substrings to exclude (case-insensitive; slash/backslash equivalent)."
                    },
                    "countOnly": {
                        "type": "boolean",
                        "description": "Return counts only (default: false)"
                    },
                    "substring": {
                        "type": "boolean",
                        "description": "Within-token matching; disabled by regex/phrase. Mixed OR and AND plan per term: identifiers use substring matching and terms with whitespace or punctuation use literal phrase matching. Mixed responses report execution.perTermModes."
                    },
                    "autoBalance": {
                        "type": "boolean",
                        "description": "Auto-balance multi-term substring-OR and mixed-OR results (default: true). When ONE term has >10× more occurrences than the rarest matched term, dominant-only files are trimmed beyond an auto-derived cap (`min(100, max(20, 2*second_max))`) so rare-term matches stay visible. Files matching ≥2 terms are always kept. Set false to opt out (return raw TF-IDF order). No effect on AND mode, regex, phrase-only, or single-term queries."
                    },
                    "maxOccurrencesPerTerm": {
                        "type": "integer",
                        "description": "Explicit cap (in dominant-only files) for auto-balance. Default 0 = derived from `2 * second_max` clamped to [20, 100]. Only consulted when autoBalance triggers."
                    },
                    "filesOnly": {
                        "type": "boolean",
                        "description": "Paths only (`grep -l`)."
                    },
                    "invert": {
                        "type": "boolean",
                        "description": "Files NOT matching (`grep -L`). Implies filesOnly; requires scope; excludes countOnly."
                    }
                },
                "required": ["terms"]
            }),
        },

        ToolDefinition {
            name: "xray_fast".to_string(),
            description: "PREFERRED file lookup (auto-builds index). ALWAYS use instead of built-in or shell file search and listing (glob, list_files, list_directory), for any extension. Built-in fallback: hidden, ignored or out-of-workspace paths. Batch patterns with OR; list with pattern=['*'] or [] plus dir; dirsOnly=true sorts by fileCount. Results are unbounded by default: use countOnly for existence, scope large searches with dir/ext or cap with maxResults.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "array", "items": { "type": "string" }, "description": "File name substring or glob pattern(s). Each array entry is one pattern; multiple entries = OR. Glob characters (* and ?) are auto-detected and converted to regex (e.g., 'Order*' finds files starting with Order, 'Use?Service' matches single char). Without glob chars, uses substring matching. Use ['*'] to list all entries. Empty array with `dir` also lists all." },
                    "dir": { "type": "string", "description": "Directory to search. Supports both absolute and relative paths. Relative paths are resolved against server_dir (e.g., 'src/services' resolves to server_dir/src/services)." },
                    "ext": { "type": "array", "items": { "type": "string" }, "description": "File extension filter. Each array entry is one extension (without dot); multiple entries = OR — e.g., [\"rs\",\"toml\"]." },
                    "regex": { "type": "boolean", "description": "Treat as regex" },
                    "ignoreCase": { "type": "boolean", "description": "Case-insensitive" },
                    "dirsOnly": { "type": "boolean", "description": "Show only directories. Returns directories sorted by fileCount descending (largest first). Useful for identifying important modules. Works with both wildcard (pattern=['*']) and filtered patterns (e.g., ['Storage','Redis']). ext filter is ignored (directories have no extension)" },
                    "filesOnly": { "type": "boolean", "description": "Show only files" },
                    "countOnly": { "type": "boolean", "description": "Count only" },
                    "maxDepth": { "type": "integer", "description": "Max directory depth for dirsOnly results (1=immediate children only). Default: unlimited" },
                    "maxResults": { "type": "integer", "description": "Max results to return (0=unlimited, default: 0). Use to limit response size for large directories." }
                },
                "required": ["pattern"]
            }),
        },
        ToolDefinition {
            name: "xray_info".to_string(),
            description: "Show index status, sizes, and age. With `file=[\"path\",...]`: returns metadata without file content. `coverage.content`, `.definitions`, and `.fileList` report published membership and readiness independently; `indexedByFileList` confirms ready file-list membership without building the index. Legacy `indexed`/`indexedByContent`, `indexedByDefinitions`, and `excludedReason` describe eligibility, not snapshot membership. `symbolReadableViaDefinitions` includes XML on-demand capability. Use lineCount to compose `xray_edit` ranges, including append-EOF (`startLine: lineCount+1, endLine: lineCount`). A trailing newline terminates the last line rather than adding one.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "file": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Files to inspect (absolute or workspace-relative). Returns size, line and reachability metadata. Omit for the index summary."
                    }
                },
                "required": []
            }),
        },
        ToolDefinition {
            name: "xray_reindex".to_string(),
            description: "Force rebuild the content index and reload it into the server's in-memory cache. By default, reindexing the *current* workspace re-walks the live filesystem (indexAction=\"rebuilt\", rebuiltFromDisk=true) so freshness is guaranteed; pass useCache=true to opt into the legacy cache-load fast path (indexAction=\"loaded_cache\", rebuiltFromDisk=false) when cold-rebuild latency matters more than freshness. Workspace switches (dir argument pointing to a different directory) keep the cache fast path because they are a binding action. Also rebinds workspace when dir parameter switches to a different directory, unless the server was started with a pinned --dir. If the server is pinned and you want to rebuild that same workspace, omit dir; pass dir only when intentionally rebinding an unpinned/unresolved workspace. Response includes workspaceChanged, previousServerDir, indexAction, rebuiltFromDisk, forceRebuild fields. When workspace is UNRESOLVED (wrong CWD), call this with dir=<project_path> to fix it.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string", "description": "Directory to reindex. Omit this when rebuilding the current pinned --dir workspace." },
                    "ext": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "File extensions, e.g., [\"rs\",\"toml\"]"
                    },
                    "useCache": {
                        "type": "boolean",
                        "description": "Opt in to the cache-load fast path for the *current* workspace (default: false = force rebuild from live filesystem). Ignored when dir points to a different workspace, where the cache fast path is always tried first."
                    }
                },
                "required": []
            }),
        },
        ToolDefinition {
            name: "xray_reindex_definitions".to_string(),
            description: if def_extensions.is_empty() {
                "Definition index not available. Start server with --definitions flag.".to_string()
            } else {
                format!(
                    "Force rebuild the definition index and reload it into the server's in-memory cache. \
                     Supports {}. For servers started with a pinned --dir, omit dir when rebuilding the current workspace; \
                     pass dir only when intentionally rebinding an unpinned/unresolved workspace. \
                     Returns build metrics: files parsed, definitions extracted, call sites, codeStatsEntries \
                     (methods with complexity metrics), parse errors, build time, and index size. \
                     After rebuild, code stats are available for includeCodeStats/sortBy/min* queries. \
                     Requires server started with --definitions flag.",
                    lang_list
                )
            },
            input_schema: json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string", "description": "Directory to reindex. Omit this when rebuilding the current pinned --dir workspace." },
                    "ext": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Default: definition-parser extensions/first compiled parser. CSV/trim/lowercase; reject empty segments/no compiled bulk parser (XML excluded) before mutation."
                    }
                },
                "required": []
            }),
        },
        ToolDefinition {
            name: "xray_definitions".to_string(),
            description: if def_extensions.is_empty() {
                if xml_on_demand_available {
                    format!(
                        "Definition parsers are not active for ordinary source files, but XML on-demand parsing is available.{} Requires server started with --definitions flag. Use xray_grep for content search over indexed extensions.",
                        xml_definition_note
                    )
                } else {
                    "Definition index not available for current file extensions. Use xray_grep for content search.".to_string()
                }
            } else {
                format!(
                    "PREFERRED for code exploration and source-body reading. \
                     ALWAYS use instead of built-in file reads (view, read_file) for indexed definitions; \
                     raw reads only when Xray cannot supply required context or edit ranges. \
                     Read identified symbols or containsLine targets directly with includeBody=true; no overview required. \
                     Verify file/signature/range. Bodies are not whole files; containers overlap members. \
                     For autoSummary, narrow metadata queries or use offset=0 for a list. \
                     Line and byte caps apply; follow returned bodyContinuation args for more source. \
                     Property/field valueSourceHint gives attribute literals to grep in config, not proof of binding. \
                     Requires --definitions. Supports {}; use xray_grep for other indexed content.{}",
                    lang_list,
                    xml_definition_note,
                )
            },
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Names (substring). Non-regex entries are OR, not file/name pairs; page/body limits are shared. Regex: use one alternation pattern."
                    },
                    "kind": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": kind_enum
                        },
                        "description": "Filter by definition kind(s). Each array entry is one kind. Empty/omitted = all kinds."
                    },
                    "attribute": {
                        "type": "string",
                        "description": "Filter by C# attribute name. Omit this parameter when unset; empty strings are invalid."
                    },
                    "baseType": {
                        "type": "string",
                        "description": "Filter by exact outer base-type/interface name, case-insensitive. 'IFoo' matches IFoo<T>/Contracts.IFoo<T>, not Base<IFoo<T>>/IFooFactory. Qualified queries use written qualification; explicit generic arguments must match. Omit this parameter when unset; empty strings are invalid."
                    },
                    "baseTypeTransitive": {
                        "type": "boolean",
                        "description": "With baseType, follow outer-type inheritance edges (BFS, max depth 10). Generic arguments create no edges. Descendant lookup is name-only, without namespace resolution or generic substitution. Default: false."
                    },
                    "file": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Filter by file path. Directories resolving under the canonical index root use boundary matching; aliases, unresolved paths, and other terms use substring matching. Multiple entries = OR."
                    },
                    "parent": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Filter by parent/containing class name(s). Each array entry is one term; multiple entries = OR."
                    },
                    "containsLine": {
                        "type": "integer",
                        "description": "Definitions containing this line (minimum 1). Use one resolved file path; basenames can match several. Ignores name. For index-backed definitions, kind/parent still filter; only the innermost body is emitted and parents are metadata."
                    },
                    "regex": {
                        "type": "boolean",
                        "description": "Treat name as regex (default: false). Pass one pattern; use alternation for multiple names."
                    },
                    "exactNameOnly": {
                        "type": "boolean",
                        "description": "Match names exactly, case-insensitively; overloads can still match. Disables XML text-content matching, auto-correction, fuzzy name suggestions and nearest-match name hints (default: false)."
                    },
                    "autoCorrect": {
                        "type": "boolean",
                        "description": "Allow best-effort kind/name correction when the initial search returns no definitions. Set false to keep not_found exact. Ignored when exactNameOnly=true. (default: true)"
                    },
                    "maxResults": {
                        "type": "integer",
                        "description": "Shared page size (default: 100, 0=all remaining); not input-name ordering."
                    },
                    "offset": {
                        "type": "integer",
                        "description": "Sorted result offset (default: 0). Cannot be combined with continuationToken."
                    },
                    "continuationToken": {
                        "type": "string",
                        "description": "List continuation: repeat the query with this token, omit offset. Prefer returned resultStatus.page.nextArgs. Body continuation is separate."
                    },
                    "excludeDir": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Directory names to exclude"
                    },
                    "includeBody": {
                        "type": "boolean",
                        "description": "Include source code body in results. Use maxBodyLines to control size. (default: false)"
                    },
                    "includeDocComments": {
                        "type": "boolean",
                        "description": "Expand body upward to include doc-comments (/// in C#/Rust, /** */ JSDoc in TypeScript). Implies includeBody=true. Adds 'docCommentLines' field showing how many lines are comments. Budget-aware: respects maxBodyLines. (default: false)"
                    },
                    "maxBodyLines": {
                        "type": "integer",
                        "description": "Source-line cap per definition (default: 100). 0 disables only this cap; shared line and response byte budgets still apply."
                    },
                    "maxTotalBodyLines": {
                        "type": "integer",
                        "description": "Shared body-line cap across results (default: 500). 0 disables only this cap; response byte budgets still apply."
                    },
                    "bodyLineStart": {
                        "type": "integer",
                        "description": "Body range start (absolute file line, 1-based, inclusive), clamped to each selected definition. Overrides anchor centering; pair with bodyLineEnd. Not a raw-file slice."
                    },
                    "bodyLineEnd": {
                        "type": "integer",
                        "description": "Body range end (absolute file line, 1-based, inclusive), clamped to each selected definition. Pair with bodyLineStart."
                    },
                    "bodyTarget": {
                        "type": "object",
                        "description": "Versioned body continuation target returned by Xray. Requires one exact file/name and includeBody; incompatible with containsLine and list cursors.",
                        "properties": {
                            "sourceHash": { "type": "string", "pattern": "^sha256:[0-9a-fA-F]{64}$" },
                            "startLine": { "type": "integer", "minimum": 1 },
                            "endLine": { "type": "integer", "minimum": 1 }
                        },
                        "required": ["sourceHash", "startLine", "endLine"],
                        "additionalProperties": false
                    },
                    "audit": {
                        "type": "boolean",
                        "description": "Return index coverage report instead of search results. (default: false)"
                    },
                    "auditMinBytes": {
                        "type": "integer",
                        "description": "Min file size to flag as suspicious in audit (default: 500)"
                    },
                    "crossValidate": {
                        "type": "boolean",
                        "description": "When used with audit=true, compares definition index files against file-list index to find coverage gaps. Loads file-list index from disk. (default: false)"
                    },
                    "includeCodeStats": {
                        "type": "boolean",
                        "description": "Include complexity metrics (cyclomatic, cognitive, nesting, params, returns, calls, lambdas). Auto-enabled by sortBy/min*/paramCount. (default: false)"
                    },
                    "sortBy": {
                        "type": "string",
                        "enum": ["cyclomaticComplexity", "cognitiveComplexity", "maxNestingDepth", "paramCount", "returnCount", "callCount", "lambdaCount", "lines"],
                        "description": "Sort by metric descending (worst first). Auto-enables includeCodeStats."
                    },
                    "minComplexity": {
                        "type": "integer",
                        "description": "Min cyclomatic complexity. Auto-enables includeCodeStats. Multiple min* combine with AND."
                    },
                    "minCognitive": {
                        "type": "integer",
                        "description": "Min cognitive complexity. Auto-enables includeCodeStats."
                    },
                    "minNesting": {
                        "type": "integer",
                        "description": "Min nesting depth. Auto-enables includeCodeStats."
                    },
                    "paramCount": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 254,
                        "description": "Exact C#/TS/TSX/Rust parameter count. Search-only; enables includeCodeStats."
                    },
                    "minParams": {
                        "type": "integer",
                        "description": "Min parameter count. Auto-enables includeCodeStats."
                    },
                    "minReturns": {
                        "type": "integer",
                        "description": "Min return/throw count. Auto-enables includeCodeStats."
                    },
                    "minCalls": {
                        "type": "integer",
                        "description": "Min call count (fan-out). Auto-enables includeCodeStats."
                    },
                    "includeUsageCount": {
                        "type": "boolean",
                        "description": "Add usageCount to each definition — number of files containing this name in content index (not call count). Useful for dead code detection (usageCount=0 or 1). Counts ALL text occurrences including comments and strings. (default: false)"
                    }
                },
                "required": []
            }),
        },
        ToolDefinition {
            name: "xray_callers".to_string(),
            description: if def_extensions.is_empty() {
                "Call chain analysis not available — definition index not configured. Start server with --definitions flag.".to_string()
            } else {
                format!(
                    "PREFERRED for finding callers and callees; use before text search. DI-aware trees with signatures, paths and lines. Supports {} with --definitions. \
                     Specify class when known to avoid mixing names. AST matching supports direct receivers, injected fields, \
                     typed C#/TypeScript parameters and compatible ternary/coalescing receivers, but can miss locals or dynamic calls. \
                     For TSX, query an exact symbolId to navigate statically bound JSX components up or down. JSX edges include \
                     jsxCallSites with kind, workspace-relative file, 1-based line and UTF-8 byte column of the opening tag. \
                     jsxCallSitesTruncated indicates additional openings on the same edge; unsupported bindings can make results partial. \
                     Upward advisories may suggest an interface class or xray_grep cross-check for 1-3 callers; suppressed on truncation. \
                     productionOnly=true excludes tests from the tree and resultStatus. For perLevelTruncated=true, \
                     reduce depth or narrow class/excludeDir instead of raising maxCallersPerLevel.",
                    lang_list
                )
            },
            input_schema: json!({
                "type": "object",
                "properties": {
                    "method": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Method name(s) to find callers/callees for. Each array entry is one method; multiple entries = batch (e.g., [\"Foo\",\"Bar\",\"Baz\"]). Each method gets an independent call tree. Single-element array returns {callTree: [...]}, multi-element returns {results: [{method, callTree}, ...]}."
                    },
                    "targets": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "symbolId": {
                                    "type": "string",
                                    "description": "Versioned callable ID returned by xray_definitions: cs:v1 or ts:v1 followed by a colon and 64 lowercase hex characters."
                                }
                            },
                            "required": ["symbolId"],
                            "additionalProperties": false
                        },
                        "description": "Exact C# or TypeScript callable symbolId root; incompatible with method/class. One target is supported."
                    },
                    "class": {
                        "type": "string",
                        "description": "STRONGLY RECOMMENDED: Parent class name to scope the search. Without this, callers of ALL methods with this name across the entire codebase are found, which may mix results from unrelated classes and produce misleading call trees. Always specify when you know the containing class. DI-aware: automatically includes callers that use the interface (e.g., class='UserService' also finds callers using IUserService)."
                    },
                    "depth": {
                        "type": "integer",
                        "description": "Max recursion depth (default: 3, max: 10)"
                    },
                    "direction": {
                        "type": "string",
                        "enum": ["up", "down"],
                        "description": "'up' = callers (default), 'down' = callees."
                    },
                    "ext": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "File extension filter. Each array entry is one extension (without dot); multiple entries = OR — e.g., [\"cs\",\"sql\"]. Default: server's --ext."
                    },
                    "excludeDir": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Directory names to exclude"
                    },
                    "excludeFile": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Path substrings to exclude (case-insensitive; slash/backslash equivalent)."
                    },
                    "maxCallersPerLevel": {
                        "type": "integer",
                        "description": "Max callers per tree node (default: 10)"
                    },
                    "maxResults": {
                        "type": "integer",
                        "description": "Top-level roots or methods per page (default: 0, all remaining)"
                    },
                    "offset": {
                        "type": "integer",
                        "description": "Top-level root or method offset (default: 0). Cannot be combined with continuationToken."
                    },
                    "continuationToken": {
                        "type": "string",
                        "description": "Next page: repeat this query with the token, omit offset; stop when absent."
                    },
                    "maxTotalNodes": {
                        "type": "integer",
                        "description": "Max total nodes in call tree (default: 200)"
                    },
                    "resolveInterfaces": {
                        "type": "boolean",
                        "description": "Interface resolution policy: false keeps direct interface nodes only; true also expands implementation callers/callees. Echoed as query.resolveInterfaces. (default: true)"
                    },
                    "includeBody": {
                        "type": "boolean",
                        "description": "Include source code body of each method in the call tree, plus a 'rootMethod' object with the searched method's own body. Eliminates the need for a separate xray_definitions call. (default: false)"
                    },
                    "includeDocComments": {
                        "type": "boolean",
                        "description": "Expand body upward to include doc-comments (/// in C#/Rust, /** */ JSDoc in TypeScript). Implies includeBody=true. Adds 'docCommentLines' field. (default: false)"
                    },
                    "maxBodyLines": {
                        "type": "integer",
                        "description": "Max source lines per method when includeBody=true (default: 30, 0=unlimited)"
                    },
                    "maxTotalBodyLines": {
                        "type": "integer",
                        "description": "Max total body lines across all methods in the tree (default: 300, 0=unlimited)"
                    },
                    "bodyLineStart": {
                        "type": "integer",
                        "description": "Filter rootMethod body to start at this absolute file line number (1-based). Only affects rootMethod body, not caller bodies."
                    },
                    "bodyLineEnd": {
                        "type": "integer",
                        "description": "Filter rootMethod body to end at this absolute file line number (1-based). Use with bodyLineStart for precise extraction."
                    },
                    "impactAnalysis": {
                        "type": "boolean",
                        "description": "When true with direction='up', identifies test methods in the caller chain. Test methods (detected via [Test]/[Fact]/[Theory]/[TestMethod]/#[test] attributes or *.spec.ts/*.test.ts file patterns) are marked with isTest=true and collected in a 'testsCovering' array with full file path, depth (distance from target), and callChain (array of method names from target to test). Recursion stops at test methods. (default: false)"
                    },
                    "productionOnly": {
                        "type": "boolean",
                        "description": "When true, excludes test files and test methods from caller/callee trees and marks resultStatus.scope.productionOnly=true. (default: false)"
                    },
                    "ambiguityPolicy": {
                        "type": "string",
                        "enum": ["report", "legacy"],
                        "description": "C#/TypeScript root ambiguity: report (default) or unsafe legacy fan-out."
                    },

                    "includeGrepReferences": {
                        "type": "boolean",
                        "description": "Add grepReferences[] for method text outside the graph. In-scope definition-indexed refs set resultStatus.safeForExhaustiveClaims=false (grep_references_outside_call_graph). Test refs stay advisory only with productionOnly=true; excluded/text-only refs stay advisory. Skips names shorter than 4 characters. (default: false)"
                    }
                },
                "required": [],
                "anyOf": [
                    { "required": ["method"] },
                    { "required": ["targets"] }
                ]
            }),
        },
        ToolDefinition {
            name: "xray_edit".to_string(),
            description: format!("ALWAYS USE THIS instead of apply_diff, search_and_replace, or insert_content for text edits. PREFERRED even for unindexed extensions. Absolute or relative paths, not limited to --dir. Invalid UTF-8 is rejected. Mode A (operations): bottom-up line ranges; create missing files with startLine:1,endLine:0. Mode B (edits): sequential text/regex replacements or anchored inserts. Returns unified diff; dryRun=true creates no files or directories. For multiple files use paths. {} \
                Mode B tries exact, stripped trailing whitespace, then trimmed blank lines. Whitespace collapsing requires expectedContext; otherwise unmatched text returns `Text not found` with a hint. \
                Aliases (oldText/newText, oldString/newString, old_str/new_str, find/with, pattern/replacement, after/before/text) normalize before validation; conflicts with canonical fields are rejected. \
                Adjacent duplicate inserts are skipped (skippedDetails[].reason: alreadyApplied). applied excludes skips and counts in-memory changes, not writes. \
                editResults lists idx and matchCount per input in order: replacements for Mode B, 1 applied or 0 skipped for Mode A. \
                >2,000-line files return bounded, non-patchable hunks; rendered diffs >256 KB are truncated. Mixed LF/CRLF files are rejected before dryRun/write. lineEnding reports LF or CRLF. \
                Byte-identical results skip staging, replacement and reindex (writeStatus=unchanged). Per-file replacements use unique temp files, fsync and rename; post-write byte mismatch is an error. \
                Check reindexStatus (completed/pending/skipped), reindexSkipReason and reindexWarning before relying on index freshness. defIndexUpdated requires a complete delta; definitionGeneration tracks the index version. \
                A poisoned lock warning follows a completed write; the watcher reconciles the index. dryRun omits reindex fields. Multi-file results report per-file outcomes and summary.reindexElapsedMs. See xray_help for skip reasons.", crate::tips::EDIT_BATCH_GUIDANCE),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "File path — absolute or relative to server --dir. Mutually exclusive with 'paths'."
                    },
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": format!("Array of file paths for multi-file editing. Same edits/operations applied to ALL files. {} Max 20 files. Mutually exclusive with 'path'.", crate::tips::EDIT_BATCH_GUIDANCE)
                    },
                    "operations": {
                        "type": "array",
                        "description": "Line-range edits (Mode A). Mutually exclusive with 'edits'. Applied bottom-up.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "startLine": {
                                    "type": "integer",
                                    "description": "1-based start line (inclusive). To APPEND after EOF: startLine = lineCount+1, endLine = lineCount (use xray_info file=[X] to fetch lineCount)."
                                },
                                "endLine": {
                                    "type": "integer",
                                    "description": "1-based end line (inclusive). Set endLine = startLine-1 to INSERT before startLine without deleting."
                                },
                                "content": {
                                    "type": "string",
                                    "description": "Replacement content. Empty string deletes the line range. Newlines create multiple output lines."
                                }
                            },
                            "required": ["startLine", "endLine", "content"]
                        }
                    },
                    "edits": {
                        "type": "array",
                        "description": "Text-match edits (Mode B). Mutually exclusive with 'operations'. Applied sequentially. Each edit is either search/replace OR insertAfter/insertBefore.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "search": {
                                    "type": "string",
                                    "description": "Text to find (literal or regex). Mutually exclusive with insertAfter/insertBefore."
                                },
                                "replace": {
                                    "type": "string",
                                    "description": "Replacement text. Supports $1, $2 capture groups when regex=true."
                                },
                                "occurrence": {
                                    "type": "integer",
                                    "description": "1-based occurrence to target. 0 or omitted = ALL occurrences (search/replace) or first occurrence (insertAfter/insertBefore)."
                                },
                                "insertAfter": {
                                    "type": "string",
                                    "description": "Anchor text — insert content on next line after this text. Mutually exclusive with search/replace and insertBefore. Idempotent: if `content` is already present immediately after the anchor line, the edit is skipped (skippedDetails[].reason = 'alreadyApplied: ...')."
                                },
                                "insertBefore": {
                                    "type": "string",
                                    "description": "Anchor text — insert content on line before this text. Mutually exclusive with search/replace and insertAfter. Idempotent: if `content` is already present immediately before the anchor line, the edit is skipped (skippedDetails[].reason = 'alreadyApplied: ...')."
                                },
                                "content": {
                                    "type": "string",
                                    "description": "Content to insert (required with insertAfter/insertBefore)."
                                },
                                "expectedContext": {
                                    "type": "string",
                                    "description": "Safety check: verify this text exists within ±5 lines of the match. Aborts if not found."
                                },
                                "expectedMatchCount": {
                                    "type": "integer",
                                    "minimum": 0,
                                    "description": "Expected applied count."
                                },
                                "skipIfNotFound": {
                                    "type": "boolean",
                                    "description": "If true, silently skip this edit when search/anchor text is not found (default: false). Useful with multi-file 'paths' where not all files contain the target text."
                                }
                            }
                        }
                    },
                    "regex": {
                        "type": "boolean",
                        "description": "Treat edit search strings as regex (default: false). Only for Mode B search/replace."
                    },
                    "dryRun": {
                        "type": "boolean",
                        "description": "Preview diff without writing (default: false)"
                    },
                    "expectedLineCount": {
                        "type": "integer",
                        "description": "Safety check: if file has a different line count, abort. Counts the same way editors and xray_definitions/xray_grep do (1-based, trailing newline = terminator, NOT an extra empty line). Reusable from a previous response's `newLineCount`. Honored in both Mode A and Mode B."
                    },
                    "allowBreakHardLinks": {
                        "type": "boolean",
                        "description": "Permit hard-link breakage (default false)."
                    },
                    "allowGitInternals": {
                        "type": "boolean",
                        "description": "Permit .git writes (default false)."
                    },
                    "expectedHash": {
                        "type": "string",
                        "description": "Single-file precondition: must match a prior sourceHash."
                    },
                    "lineEnding": {
                        "type": "string",
                        "enum": ["preserve", "auto", "lf", "crlf"],
                        "description": "Line endings written: 'auto' (default for a new file) follows the line ending Git would put in the working tree, so the file survives 'git add' under core.safecrlf; 'preserve' (default for an existing file; error if the file is new); 'lf'; 'crlf'. Newlines inside `content` never override it. Converting an existing file counts as a change. Per-file for 'paths'. Response fields: see xray_help."
                    }
                },
                "required": []
            }),
        },
        ToolDefinition {
            name: "xray_help".to_string(),
            description: "Show best practices and usage tips for xray tools. Call this when unsure which tool to use or how to optimize queries. Returns a concise guide with tool selection priorities, performance tiers, and common pitfalls.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tool": {
                        "type": "string",
                        "description": "Optional: return help for a single tool only (e.g. 'xray_edit', 'xray_grep'). Omit to get the full reference catalog."
                    }
                },
                "required": []
            }),
        },
    ];

    // Git history tools (always available)
    tools.extend(git::git_tool_definitions());

    tools
}

/// How the workspace directory was determined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceBindingMode {
    /// `--dir /explicit/path` — nothing overrides this.
    PinnedCli,
    /// `roots/list` response from MCP client — authoritative.
    ClientRoots,
    /// `xray_reindex dir=X` — explicit LLM/user action.
    ManualOverride,
    /// `--dir .` in a CWD that has source files — temporary until roots.
    DotBootstrap,
    /// Workspace not determined (--dir . in wrong CWD, no roots yet).
    Unresolved,
}

impl std::fmt::Display for WorkspaceBindingMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PinnedCli => write!(f, "pinned_cli"),
            Self::ClientRoots => write!(f, "client_roots"),
            Self::ManualOverride => write!(f, "manual_override"),
            Self::DotBootstrap => write!(f, "dot_bootstrap"),
            Self::Unresolved => write!(f, "unresolved"),
        }
    }
}

/// Current workspace status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceStatus {
    /// Workspace determined, indexes ready.
    Resolved,
    /// Workspace switching / indexes building.
    Reindexing,
    /// Workspace not determined, workspace-dependent tools blocked.
    Unresolved,
}

impl std::fmt::Display for WorkspaceStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Resolved => write!(f, "resolved"),
            Self::Reindexing => write!(f, "reindexing"),
            Self::Unresolved => write!(f, "unresolved"),
        }
    }
}

/// Workspace binding state — tracks how the server's working directory was determined
/// and whether it's ready for use.
pub struct WorkspaceBinding {
    /// Current workspace path.
    pub dir: String,
    /// Cached canonicalized form of `dir` (computed once on set, avoids ~1-5ms syscall per request).
    pub canonical_dir: String,
    /// How the workspace was determined.
    pub mode: WorkspaceBindingMode,
    /// Current status.
    pub status: WorkspaceStatus,
    /// Incremented on every workspace directory change (for generation-safe commits).
    pub generation: u64,
}

impl WorkspaceBinding {
    /// Create a new resolved workspace binding (PinnedCli mode).
    pub fn pinned(dir: String) -> Self {
        let canonical_dir = Self::compute_canonical(&dir);
        Self {
            dir,
            canonical_dir,
            mode: WorkspaceBindingMode::PinnedCli,
            status: WorkspaceStatus::Resolved,
            generation: 1,
        }
    }

    /// Create a new DotBootstrap workspace binding.
    pub fn dot_bootstrap(dir: String) -> Self {
        let canonical_dir = Self::compute_canonical(&dir);
        Self {
            dir,
            canonical_dir,
            mode: WorkspaceBindingMode::DotBootstrap,
            status: WorkspaceStatus::Resolved,
            generation: 1,
        }
    }

    /// Create an unresolved workspace binding.
    pub fn unresolved(dir: String) -> Self {
        let canonical_dir = Self::compute_canonical(&dir);
        Self {
            dir,
            canonical_dir,
            mode: WorkspaceBindingMode::Unresolved,
            status: WorkspaceStatus::Unresolved,
            generation: 0,
        }
    }

    /// Compute canonical form of a path (once, at bind time).
    fn compute_canonical(dir: &str) -> String {
        std::fs::canonicalize(dir)
            .map(|p| crate::clean_path(&p.to_string_lossy()))
            .unwrap_or_else(|_| dir.replace('\\', "/"))
    }

    /// Update dir and recompute canonical form. Use instead of `ws.dir = ...` directly.
    pub fn set_dir(&mut self, dir: String) {
        self.canonical_dir = Self::compute_canonical(&dir);
        self.dir = dir;
    }
}

// Context for tool handlers -- shared state
/// Quick check: does a directory contain any files with the given extensions?
/// Uses a shallow walk (max_depth levels) with early exit on first match.
/// Returns `true` if at least one matching file is found.
pub fn has_source_files(dir: &str, extensions: &[String], max_depth: usize, respect_git_exclude: bool) -> bool {
    use ignore::WalkBuilder;
    let walker = WalkBuilder::new(dir)
        .follow_links(true)
        .git_exclude(respect_git_exclude)
        .max_depth(Some(max_depth))
        .hidden(false)
        .build();
    for entry in walker {
        if let Ok(entry) = entry
            && entry.file_type().is_some_and(|ft| ft.is_file())
                && let Some(ext) = entry.path().extension().and_then(|e| e.to_str())
                    && extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
                        return true;
                    }
    }
    false
}

/// Determine the initial WorkspaceBindingMode based on --dir argument.
/// - Explicit non-dot path to an existing directory → PinnedCli
/// - Explicit missing or non-directory path → Unresolved
/// - Dot path with source files → DotBootstrap
/// - Dot path without source files → Unresolved
pub fn determine_initial_binding(dir: &str, extensions: &[String], respect_git_exclude: bool) -> WorkspaceBinding {
    let is_dot = dir == "." || dir == "./" || dir == ".\\";
    if !is_dot {
        if std::path::Path::new(dir).is_dir() {
            WorkspaceBinding::pinned(dir.to_string())
        } else {
            WorkspaceBinding::unresolved(dir.to_string())
        }
    } else {
        // Dot path — check if CWD has source files
        let canonical = std::fs::canonicalize(dir)
            .map(|p| crate::clean_path(&p.to_string_lossy()))
            .unwrap_or_else(|_| dir.to_string());
        if has_source_files(&canonical, extensions, 3, respect_git_exclude) {
            WorkspaceBinding::dot_bootstrap(canonical)
        } else {
            WorkspaceBinding::unresolved(canonical)
        }
    }
}

/// Per-workspace cache of `git rev-parse --abbrev-ref HEAD` results, keyed by
/// workspace dir; see [`HandlerContext::current_branch_cache`].
pub type CurrentBranchCache =
    Arc<RwLock<std::collections::HashMap<String, (Instant, Option<String>)>>>;

#[derive(Clone)]
pub struct HandlerContext {
    pub index: Arc<RwLock<ContentIndex>>,
    pub def_index: Option<Arc<RwLock<DefinitionIndex>>>,
    /// Workspace binding state: directory, mode, status, generation.
    pub workspace: Arc<RwLock<WorkspaceBinding>>,
    pub server_ext: String,
    pub metrics: bool,
    /// Base directory for index file storage.
    /// Production: `index_dir()` (`%LOCALAPPDATA%/xray`).
    /// Tests: test-local temp directory (prevents orphan files).
    pub index_base: PathBuf,
    /// Maximum response size in bytes before truncation kicks in. 0 = no limit.
    pub max_response_bytes: usize,
    /// Whether the content index has been fully built/loaded.
    /// Tools return a "building" message when false.
    pub content_ready: Arc<AtomicBool>,
    /// Whether the definition index has been fully built/loaded.
    /// Tools return a "building" message when false.
    pub def_ready: Arc<AtomicBool>,
    /// Completion of initial builds, including failures; never reset by reindex.
    pub content_build_terminal: Arc<AtomicBool>,
    pub def_build_terminal: Arc<AtomicBool>,
    /// Git history cache — populated by background thread (PR 2c).
    /// `None` until cache is built; queries fall back to CLI.
    pub git_cache: Arc<RwLock<Option<GitHistoryCache>>>,
    /// Fast readiness check for git cache (avoids RwLock contention).
    pub git_cache_ready: Arc<AtomicBool>,
    /// Current checked-out branch name (detected at server startup).
    /// Used to inject branchWarning into index-based tool responses.
    pub current_branch: Option<String>,
    /// File extensions with definition parser support (e.g., ["cs", "ts", "tsx", "rs"]).
    /// Computed as intersection of --ext and definition_extensions() at startup.
    /// Used to dynamically generate tool descriptions with correct language lists.
    pub def_extensions: Vec<String>,
    /// In-memory cache for file-list index (used by xray_fast).
    /// `None` means not yet built (lazy initialization on first xray_fast call).
    pub file_index: Arc<RwLock<Option<FileIndex>>>,
    /// Advanced under the file-list write lock when publishing a replacement.
    pub(crate) file_index_generation: Arc<AtomicU64>,
    pub(crate) grep_extension_scope: Arc<std::sync::Mutex<Option<Arc<grep::ExtensionScope>>>>,
    /// Dirty flag for file-list index. Set by watcher on any FS create/delete/rename.
    /// When true, xray_fast rebuilds the file index before serving results.
    ///
    /// **Atomic ordering note (MINOR-6):** all reads/writes of this flag use
    /// `Ordering::Relaxed`. This is intentional and correct because the flag
    /// is a pure *signal* — it tells a reader "something changed, rebuild on
    /// your next call" but is **not** used as a happens-before edge for any
    /// other data. The rebuild itself walks the filesystem from scratch and
    /// does not rely on memory synchronization with the writer. Contrast with
    /// `content_ready` / `def_ready` / `bg_ready` (see [`serve::cmd_serve`])
    /// which publish newly-built index data and therefore require
    /// `Release`/`Acquire` pairs.
    pub file_index_dirty: Arc<AtomicBool>,
    /// Whether a content index build is currently in progress (background thread or reindex).
    /// Used to prevent concurrent builds. Different from `content_ready` which means
    /// "index is available for queries".
    pub content_building: Arc<AtomicBool>,
    /// Explicit failure of a particular binding; roots awaiting reindex are not failures.
    pub content_build_failure: Arc<RwLock<Option<ContentBuildFailure>>>,
    /// Whether a definition index build is currently in progress.
    /// Used to prevent concurrent builds. Different from `def_ready`.
    pub def_building: Arc<AtomicBool>,
    /// Incremented after content/definition index mutations. Continuation tokens
    /// are bound to this epoch so pages cannot cross index snapshots.
    pub index_epoch: Arc<AtomicU64>,
    /// Generation counter for the file watcher. Each watcher thread receives its
    /// generation at start, and exits when the counter changes (workspace switch).
    /// Supports unlimited sequential workspace switches (unlike a boolean stop flag).
    pub watcher_generation: Arc<AtomicU64>,
    /// Whether --watch was requested at startup. Needed to know whether to
    /// restart the watcher on workspace switch.
    pub watch_enabled: bool,
    /// Debounce milliseconds for the file watcher.
    pub watch_debounce_ms: u64,
    /// Whether to respect .git/info/exclude when rebuilding content / file-list
    /// indexes via MCP (xray_reindex, workspace switch, file-list auto-rebuild).
    /// Initialized from `ServeArgs.respect_git_exclude` at server startup.
    pub respect_git_exclude: bool,
    /// Lock-free counters describing what the file watcher has observed
    /// since startup. Exposed via `xray_info` for diagnosing missed events
    /// (see `docs/bug-reports/bug-2026-04-21-watcher-misses-new-files-both-indexes.md`).
    pub watcher_stats: Arc<crate::mcp::watcher::WatcherStats>,
    /// Whether the periodic-rescan fail-safe is enabled. Needed so
    /// `restart_watcher_for_workspace` can respawn the rescan thread
    /// after a workspace switch — the thread self-exits on generation
    /// change, and the original spawn site in `cmd_serve` only runs once.
    pub periodic_rescan_enabled: bool,
    /// Interval in seconds between periodic rescans. Clamped to
    /// `MIN_RESCAN_INTERVAL_SEC` by `start_periodic_rescan`.
    pub rescan_interval_sec: u64,
    /// PERF-02: per-repo cache of `detect_main_branch_name` result.
    ///
    /// Lookup key is the raw repo string the caller passed (no
    /// canonicalisation — canonicalisation would itself spawn a syscall on
    /// Windows). Value is `Some("main"|"master")` if the probe found one.
    ///
    /// **Negative results are NOT cached** (PERF-02 follow-up). Caching
    /// `Some(None)` permanently poisoned paths probed before their repo
    /// existed (e.g. probe runs against an empty workspace, then user runs
    /// `git init` + creates `main`) — they would forever return None until
    /// server restart. The map's `Option<String>` value type is kept for
    /// internal `clone()` ergonomics on cache hits; `None` simply never
    /// appears as a stored value.
    ///
    /// **Invalidation:** keyed by repo path, so workspace switches
    /// naturally miss-then-repopulate (the new repo is a different key).
    /// Known limitation: if a long-running session does
    /// `git branch -d main` after the cache populated, the next
    /// `xray_branch_status` will still report `mainBranch="main"` until
    /// the server restarts. Acceptable trade-off because the destructive
    /// rename is a manual one-shot action; the previous behaviour spawned
    /// up to 4 sequential `git rev-parse` per request indefinitely.
    pub branch_name_cache: Arc<RwLock<std::collections::HashMap<String, Option<String>>>>,
    /// Per-workspace TTL cache for the live current-branch probe used by
    /// `branch_warning` (bug-report 2026-04-28). Without this, every
    /// `xray_grep`/`xray_definitions`/`xray_callers`/`xray_fast` call would
    /// spawn a fresh `git rev-parse --abbrev-ref HEAD` (5–20 ms on Windows).
    ///
    /// Key: workspace directory string (matches `server_dir()`); value:
    /// `(probed_at, branch_name_or_none)`. TTL is enforced inside
    /// [`utils::current_branch_cached`] (default 5 s) — short enough that
    /// `git checkout main` is reflected within seconds, long enough that
    /// repeated tool calls don't fork a subprocess each time.
    ///
    /// **Invalidation:** keyed by workspace directory, so a workspace switch
    /// (`xray_reindex` with a new `dir`) naturally misses-then-repopulates.
    /// `handle_xray_reindex_inner` also explicitly clears the entry for the
    /// outgoing workspace so a stale probe cannot leak across switches.
    ///
    /// **Probe failure** (`git` missing, not a repo, detached HEAD): falls
    /// back to [`HandlerContext::current_branch`] (the value captured at
    /// server startup) so behaviour is never worse than before this cache
    /// existed.
    pub current_branch_cache: CurrentBranchCache,
    /// Whether `branch_warning` should perform the live `git rev-parse` probe
    /// described above. Set to `true` by [`crate::cli::serve::cmd_serve`] for
    /// long-running MCP servers; left `false` for tests and CLI subcommands
    /// so they keep using the static `current_branch` field without spawning
    /// `git` on every call.
    pub live_branch_probe_enabled: bool,
    /// PERF-08: single-flight gate for `xray_fast`'s lazy file-index rebuild.
    ///
    /// **Problem fixed:** the previous code did
    /// `if needs_rebuild { build_index(...); store(...); }` with no
    /// mutual exclusion. Under N concurrent `xray_fast` calls on a cold
    /// or dirty context, every thread saw `needs_rebuild=true` (because
    /// the others hadn't finished writing yet) and **each one ran a
    /// full filesystem walk + 8 MB allocation + on-disk save in
    /// parallel**. On a 100k-file repo with 4-8 concurrent LLM tool
    /// calls this multiplied cold-start cost by ~N.
    ///
    /// **Fix:** explicit single-flight via `Mutex<bool> + Condvar`.
    /// Exactly one thread runs `build_index`; the rest sleep on the
    /// condvar and wake up to read the freshly-built index. The mutex
    /// is held only across cheap state inspection — the actual build
    /// runs lock-free, so other unrelated `xray_fast` requests against
    /// an already-built index never touch this gate.
    ///
    /// **Reset semantics:** the gate is a transient guard — it does
    /// not own the index. After build completion the gate returns to
    /// `building=false` and the next dirty signal from the watcher
    /// (which sets `file_index_dirty=true`) re-triggers exactly one
    /// rebuild, giving the same single-flight guarantee on every
    /// invalidation cycle. (`tokio::sync::OnceCell` was rejected
    /// precisely because it lacks reset semantics.)
    ///
    /// **Panic safety:** the builder thread holds an RAII guard that
    /// resets `building=false` and `notify_all`s on drop, so a panic
    /// inside `build_index` cannot strand waiters forever — they wake,
    /// see `file_index` still `None`, and one of them retakes the
    /// build slot.
    pub file_index_build_gate: Arc<utils::FileIndexBuildGate>,
    /// Single-flight gate for trigram rebuilds after content-index mutations.
    pub trigram_build_gate: Arc<utils::TrigramRebuildGate>,
    /// Cross-thread dirty flag: set by `xray_edit` (handler thread) after
    /// `reindex_paths_sync` mutates the in-memory indexes. Read by the
    /// watcher thread to prevent clearing `have_unsaved` when the snapshot
    /// that was just saved is already stale. Without this, a force-kill
    /// after edit-then-autosave loses the edit's index mutations.
    ///
    /// **Ordering:** `Relaxed` — same rationale as `file_index_dirty`.
    /// Pure signal, not a happens-before edge for data.
    pub autosave_dirty: Arc<AtomicBool>,
    /// Policy reminder mode captured when the server context is created.
    pub policy_reminder_mode: utils::PolicyReminderMode,
    /// Shared cadence state for the adaptive policy reminder.
    pub policy_reminder_state: Arc<utils::PolicyReminderState>,
    pub(crate) updates: crate::mcp::updates::Session,
}

impl HandlerContext {
    /// Convenience accessor: read the current workspace directory.
    /// This replaces direct access to the old `server_dir` field.
    pub fn server_dir(&self) -> String {
        self.workspace.read().unwrap_or_else(|e| e.into_inner()).dir.clone()
    }

    /// Cached canonical form of server_dir (computed once at workspace bind time).
    /// Avoids ~1-5ms canonicalize() syscall per request on Windows.
    pub fn canonical_server_dir(&self) -> String {
        self.workspace.read().unwrap_or_else(|e| e.into_inner()).canonical_dir.clone()
    }
}

impl Default for HandlerContext {
    fn default() -> Self {
        HandlerContext {
            index: Arc::new(RwLock::new(ContentIndex::default())),
            def_index: None,
            workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(".".to_string()))),
            server_ext: "cs".to_string(),
            metrics: false,
            index_base: PathBuf::from("."),
            max_response_bytes: utils::DEFAULT_MAX_RESPONSE_BYTES,
            content_ready: Arc::new(AtomicBool::new(true)),
            def_ready: Arc::new(AtomicBool::new(true)),
            content_build_terminal: Arc::new(AtomicBool::new(true)),
            def_build_terminal: Arc::new(AtomicBool::new(true)),
            git_cache: Arc::new(RwLock::new(None)),
            git_cache_ready: Arc::new(AtomicBool::new(false)),
            current_branch: None,
            def_extensions: Vec::new(),
            file_index: Arc::new(RwLock::new(None)),
            file_index_generation: Arc::new(AtomicU64::new(0)),
            grep_extension_scope: Arc::default(),
            file_index_dirty: Arc::new(AtomicBool::new(true)),
            content_building: Arc::new(AtomicBool::new(false)),
            content_build_failure: Arc::new(RwLock::new(None)),
            def_building: Arc::new(AtomicBool::new(false)),
            index_epoch: Arc::new(AtomicU64::new(1)),
            watcher_generation: Arc::new(AtomicU64::new(0)),
            watch_enabled: false,
            watch_debounce_ms: 500,
            respect_git_exclude: false,
            watcher_stats: Arc::new(crate::mcp::watcher::WatcherStats::new()),
            periodic_rescan_enabled: false,
            rescan_interval_sec: 300,
            branch_name_cache: Arc::new(RwLock::new(std::collections::HashMap::new())),
            current_branch_cache: Arc::new(RwLock::new(std::collections::HashMap::new())),
            live_branch_probe_enabled: false,
            file_index_build_gate: Arc::new(utils::FileIndexBuildGate::new()),
            trigram_build_gate: Arc::new(utils::TrigramRebuildGate::new()),
            autosave_dirty: Arc::new(AtomicBool::new(false)),
            policy_reminder_mode: utils::policy_reminder_mode(),
            policy_reminder_state: Arc::new(utils::PolicyReminderState::new()),
            updates: crate::mcp::updates::Session::default(),
        }
    }
}

/// Build a structured JSON error envelope when a tool's gate rejects the
/// request because the required index is still building in the background.
///
/// `phase` must be `"content"` or `"definition"` — it identifies which
/// readiness flag (`content_ready` / `def_ready`) triggered the gate so the
/// agent can decide which `xray_info.indexes[]` entry to poll.
///
/// `filesIndexedSoFar` is the live file count of the in-memory index at the
/// moment of the gate; it can legitimately be `0` when the build hasn't
/// published any files yet (cold start, very early in the workspace switch).
///
/// Why structured (vs the previous plain-text `"... Please retry in a few
/// seconds."` message): the old text forced agents into blind retry loops with
/// arbitrary sleep durations — an agent could not tell `phase`, could not see
/// build progress, and had no reliable polling target. With this envelope the
/// agent knows to poll `xray_info` and check `indexes[].status != "building"`
/// for the right phase, which is the **only** authoritative readiness signal
/// the server publishes.
fn build_index_not_ready_response(ctx: &HandlerContext, phase: &'static str) -> ToolCallResult {
    let files_so_far: usize = match phase {
        "content" => ctx
            .index
            .try_read()
            .map(|i| i.live_file_count())
            .unwrap_or(0),
        "definition" => ctx
            .def_index
            .as_ref()
            .and_then(|arc| arc.try_read().ok().map(|i| i.live_file_count()))
            .unwrap_or(0),
        _ => 0,
    };
    let phase_capitalized = if phase == "content" {
        "Content"
    } else {
        "Definition"
    };
    let failure = if phase == "content" { current_content_build_failure(ctx) } else { None };
    let body = serde_json::json!({
        "error": if failure.is_some() { "INDEX_BUILD_FAILED" } else { "INDEX_BUILDING" },
        "phase": phase,
        "message": failure.clone().unwrap_or_else(|| format!(
            "{} index is being built in the background.",
            phase_capitalized
        )),
        "filesIndexedSoFar": files_so_far,
        "hint": if failure.is_some() {
            "Retry xray_reindex for the current workspace. Polling xray_info does not retry a failed build."
        } else {
            "Poll xray_info — wait until the matching indexes[] entry has no 'status' field. An entry with 'status: \"building\"' means that index is not ready yet."
        },
    });
    ToolCallResult::error(utils::json_to_string(&body))
}

/// Message returned when xray_reindex is called while a background build is in progress.
const ALREADY_BUILDING_MSG: &str =
    "Index is already being built in the background. Please wait for it to finish.";

/// Minimum response budget for xray_help (32KB).
/// xray_help returns reference content (best practices, strategies, parameter examples)
/// that exceeds the default 16KB search-result budget (~20KB as of 23 tips + parameter examples).
/// 48KB gives comfortable headroom for adding more tips and parameter examples.
const XRAY_HELP_MIN_RESPONSE_BYTES: usize = 49_152;

/// Minimum response budget for tools called with includeBody=true (64KB).
/// When includeBody is true, responses contain source code of methods which
/// can easily exceed the default 16KB budget. 300 body lines × ~80 chars ≈ 24KB
/// plus metadata ≈ 30-35KB. 64KB gives comfortable headroom.
/// Applies globally to any tool with includeBody (currently xray_definitions
/// and xray_callers). Users can increase further via --max-response-kb CLI flag.
const INCLUDE_BODY_MIN_RESPONSE_BYTES: usize = 65_536;

/// Per-method response budget scaling for multi-method batch callers (32KB per method).
/// E.g., 3 methods → max(base, 32KB × 3) = 96KB, capped at 128KB.
const MULTI_METHOD_RESPONSE_BYTES_PER: usize = 32_768;

/// Maximum response budget cap for multi-method batch (128KB).
const MULTI_METHOD_RESPONSE_MAX: usize = 131_072;

/// Returns true when a tool requires the content index to be ready.
fn requires_content_index(ctx: &HandlerContext, tool_name: &str) -> bool {
    // Note: xray_fast uses its own file-list index, not the content index.
    // xray_reindex is NOT included here — it needs to run even when content_ready=false
    // (e.g., after workspace switch). Concurrent build protection is handled by
    // content_building flag inside handle_xray_reindex.
    // Without --definitions the callers handler must report that configuration error.
    tool_name == "xray_grep" || (tool_name == "xray_callers" && ctx.def_index.is_some())
}

/// Returns true when a tool requires the definition index to be ready.
fn requires_def_index(tool_name: &str) -> bool {
    // xray_reindex_definitions is NOT included — it needs to run even when def_ready=false.
    // Concurrent build protection is handled by def_building flag inside the handler.
    matches!(tool_name, "xray_definitions" | "xray_callers")
}

/// Dispatch a tool call to the right handler.
/// When `ctx.metrics` is true, injects performance metrics into the response summary.
/// Public entry point for tool dispatch. Delegates to [`dispatch_inner`] for
/// gate checks + handler invocation, then **always** runs the response pipeline
/// ([`finalize_response`]) — even when a gate rejects the request early.
///
/// Phase 2 fix: before this refactor, 6 dispatch-level early-return sites
/// (workspace gate, index gate, strict-args, unknown tool) bypassed
/// `inject_response_guidance` / `inject_metrics`, so their error responses
/// carried no `totalTimeMs`, `policyReminder`, or workspace metadata.
pub fn dispatch_tool(
    ctx: &HandlerContext,
    tool_name: &str,
    arguments: &Value,
) -> ToolCallResult {
    let dispatch_start = Instant::now();
    tracing::info!(tool = tool_name, "[dispatch-trace] dispatch entered");
    let (result, unknown_args_report, git_search_time) = dispatch_inner(ctx, tool_name, arguments);
    finalize_response(result, ctx, tool_name, arguments, dispatch_start, unknown_args_report, git_search_time)
}

/// All gate checks + handler dispatch. May `return` early from any gate —
/// the caller ([`dispatch_tool`]) guarantees the pipeline always runs.
fn dispatch_inner(
    ctx: &HandlerContext,
    tool_name: &str,
    arguments: &Value,
) -> (ToolCallResult, Option<arg_validation::UnknownArgsReport>, Option<Duration>) {
    // Workspace gate: always-available tools bypass the workspace check
    let is_workspace_independent = matches!(tool_name,
        "xray_info" | "xray_help" | "xray_reindex" | "xray_reindex_definitions"
    );
    if !is_workspace_independent {
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        match ws.status {
            WorkspaceStatus::Unresolved => {
                let message = if std::path::Path::new(&ws.dir).is_dir() {
                    format!("Server started with --dir . which resolved to '{}' — no source files found.", ws.dir)
                } else {
                    format!("Server --dir '{}' does not exist or is not a directory.", ws.dir)
                };
                let error_msg = serde_json::json!({
                    "error": "WORKSPACE_UNRESOLVED",
                    "message": message,
                    "hint": "Call xray_reindex with dir parameter pointing to your project: xray_reindex dir=C:/Projects/MyApp",
                    "serverDir": ws.dir,
                    "workspaceStatus": "unresolved"
                });
                return (ToolCallResult::error(error_msg.to_string()), None, None);
            }
            WorkspaceStatus::Reindexing => {
                let error_msg = serde_json::json!({
                    "error": "WORKSPACE_REINDEXING",
                    "message": format!("Workspace is switching to '{}'. Indexes are not ready yet.", ws.dir),
                    "hint": "Call xray_reindex to complete the workspace switch and build indexes.",
                    "serverDir": ws.dir,
                    "workspaceStatus": "reindexing"
                });
                return (ToolCallResult::error(error_msg.to_string()), None, None);
            }
            WorkspaceStatus::Resolved => { /* proceed */ }
        }
    }

    // Check readiness: if the required index is still building, return early.
    // Note: xray_reindex and xray_reindex_definitions are NOT in these guards —
    // they need to run even when ready=false (e.g., after workspace switch).
    // Their concurrent build protection uses content_building/def_building flags.
    if requires_def_index(tool_name) && !ctx.def_ready.load(Ordering::Acquire) {
        return (build_index_not_ready_response(ctx, "definition"), None, None);
    }
    if requires_content_index(ctx, tool_name) && !ctx.content_ready.load(Ordering::Acquire) {
        return (build_index_not_ready_response(ctx, "content"), None, None);
    }

    // Strict args validation: detect unknown/aliased keys before dispatch.
    // - Default: silently collect into `unknown_args_report`, inject as
    //   `summary.unknownArgsWarning` after the handler runs.
    // - With `XRAY_STRICT_ARGS=1`: short-circuit with a hard error so the
    //   caller (CI, scripted agent) cannot proceed against an ignored arg.
    let unknown_args_report = arg_validation::check_unknown_args(tool_name, arguments);
    if let Some(ref rep) = unknown_args_report
        && arg_validation::strict_args_enabled()
    {
        // Return None for unknown_args: strict_error_response already embeds
        // the full warning — inject_warning would duplicate it.
        return (arg_validation::strict_error_response(tool_name, rep), None, None);
    }

    let result = match tool_name {
        "xray_grep" => grep::handle_xray_grep(ctx, arguments),
        "xray_fast" => fast::handle_xray_fast(ctx, arguments),
        "xray_info" => handle_xray_info(ctx, arguments),
        "xray_reindex" => handle_xray_reindex(ctx, arguments),
        "xray_reindex_definitions" => handle_xray_reindex_definitions(ctx, arguments),
        "xray_definitions" => definitions::handle_xray_definitions(ctx, arguments),
        "xray_callers" => callers::handle_xray_callers(ctx, arguments),
        "xray_edit" => edit::handle_xray_edit(ctx, arguments),
        "xray_help" => handle_xray_help(ctx, arguments),
        // Git history tools
        "xray_git_history" | "xray_git_diff" | "xray_git_authors" | "xray_git_activity" | "xray_git_blame" | "xray_branch_status" => {
            let (result, elapsed) = git::dispatch_git_tool(ctx, tool_name, arguments);
            return (result, unknown_args_report, Some(elapsed));
        }
        _ => return (ToolCallResult::error(format!("Unknown tool: {}", tool_name)), None, None),
    };

    (result, unknown_args_report, None)
}

/// Response pipeline: guidance → unknown-args warning → metrics/truncation → optional guidance prefix.
/// Runs on **every** response (success, handler error, AND gate error).
fn finalize_response(
    result: ToolCallResult,
    ctx: &HandlerContext,
    tool_name: &str,
    arguments: &Value,
    dispatch_start: Instant,
    unknown_args_report: Option<arg_validation::UnknownArgsReport>,
    git_search_time: Option<Duration>,
) -> ToolCallResult {
    // Guidance injection: adaptive policy reminder, nextStepHint, workspace metadata.
    let was_error = result.is_error;
    let include_policy_reminder = ctx.policy_reminder_state.should_emit(
        ctx.policy_reminder_mode,
        utils::current_unix_time_secs(),
    );
    let result = utils::inject_response_guidance_with_timing(
        result,
        tool_name,
        &ctx.server_ext,
        ctx,
        Some(arguments),
        git_search_time,
    );
    let result = if was_error {
        ToolCallResult { is_error: true, ..result }
    } else {
        result
    };

    // Inject unknown-args warning into summary (after guidance so summary exists).
    let result = match unknown_args_report {
        Some(ref rep) => arg_validation::inject_warning(result, rep),
        None => result,
    };

    let transport_limit = match body_delivery::transport_limit() {
        Ok(limit) => limit,
        Err(error) => return error,
    };
    let result = body_delivery::prepare(result, tool_name, arguments);

    // Determine effective response budget:
    // - xray_help: 48KB (static reference content)
    // - Multi-method callers: 32KB × N, capped at 128KB
    // - Any tool with includeBody=true: 64KB (source code is large)
    // - Everything else: default (16KB)
    let has_include_body = arguments
        .get("includeBody")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || arguments
            .get("includeDocComments")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

    // Count methods for multi-method budget scaling.
    let method_count = if tool_name == "xray_callers" {
        arguments.get("method")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter()
                .filter_map(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .count())
            .filter(|n| *n > 0)
            .unwrap_or(1)
    } else {
        1
    };

    let effective_max = if tool_name == "xray_help" {
        ctx.max_response_bytes.max(XRAY_HELP_MIN_RESPONSE_BYTES)
    } else if tool_name == "xray_callers" && method_count > 1 {
        let scaled = MULTI_METHOD_RESPONSE_BYTES_PER * method_count;
        ctx.max_response_bytes.max(scaled.min(MULTI_METHOD_RESPONSE_MAX))
    } else if has_include_body {
        ctx.max_response_bytes.max(INCLUDE_BODY_MIN_RESPONSE_BYTES)
    } else {
        ctx.max_response_bytes
    };

    let effective_max = transport_limit.map(|limit| {
        if effective_max == 0 { limit } else { effective_max.min(limit) }
    }).unwrap_or(effective_max);

    let grep_preview_source = if tool_name == "xray_grep" && effective_max > 0 {
        result.content.first()
            .filter(|content| content.text.contains("\"lineContent\":"))
            .map(|content| content.text.clone())
    } else {
        None
    };
    let result = if ctx.metrics {
        if tool_name == "xray_help" {
            utils::truncate_response_if_needed(result, effective_max)
        } else {
            utils::inject_metrics(result, ctx, dispatch_start)
        }
    } else {
        utils::truncate_response_if_needed(result, effective_max)
    };

    let mut result = utils::render_guidance_prefix_for_policy_with_budget(
        result,
        tool_name,
        include_policy_reminder,
        effective_max,
    );
    if let Some(source) = grep_preview_source {
        utils::restore_grep_response_previews(&mut result, &source, effective_max);
    }
    if transport_limit.is_some_and(|limit| result.content.iter().map(|content| content.text.len()).sum::<usize>() > limit) {
        body_delivery::budget_error()
    } else {
        ctx.updates.attach_notice(result, effective_max)
    }
}

// ─── Small inline handlers ──────────────────────────────────────────

fn handle_xray_help(ctx: &HandlerContext, arguments: &Value) -> ToolCallResult {
    match arguments.get("tool") {
        Some(Value::String(tool_name)) => {
            match crate::tips::tool_help(tool_name, &ctx.def_extensions) {
                Ok(help) => ToolCallResult::success(utils::json_to_string(&help)),
                Err(msg) => ToolCallResult::error(msg),
            }
        }
        Some(_) => ToolCallResult::error(
            "Parameter 'tool' must be a string (e.g. 'xray_edit'). Omit it to get the full reference catalog.".to_string()
        ),
        None => {
            let help = crate::tips::render_json(&ctx.def_extensions);
            ToolCallResult::success(utils::json_to_string(&help))
        }
    }
}

/// Build xray_info response from in-memory indexes only.
/// Previous implementation called `cmd_info_json()` which deserialized ALL index
/// files from disk (~1.8 GB for multi-repo setups), causing a massive memory spike.
/// This version reads stats directly from the already-loaded in-memory structures
/// via read locks — zero additional allocations.
fn handle_xray_info(ctx: &HandlerContext, args: &Value) -> ToolCallResult {
    // Per-file metadata mode: when caller passes `file=["path", ...]` we skip
    // the index-summary aggregation and return cheap-to-compute metadata for
    // each requested path (lineCount/byteSize/extension/reachability/lineEnding).
    // Closes docs/user-stories/todo_2026-04-25_xray-edit-append-and-line-staleness.md §2.3
    // — without this, agents fall back to `Get-Content | Measure-Object` to
    // discover line count before composing an `xray_edit` call.
    let files: Vec<String> = match utils::read_string_array(args, "file") {
        Ok(v) => v,
        Err(e) => return ToolCallResult::error(e),
    };
    if !files.is_empty() {
        return handle_xray_info_files(ctx, &files);
    }
    let mut indexes = Vec::new();
    let mut memory_estimate = json!({});

    // ── Content index (in-memory) ──
    if ctx.content_ready.load(Ordering::Acquire) {
        if let Ok(idx) = ctx.index.read() {
            let live_files = idx.live_file_count();
            {
                // Get disk file size without loading
                let exts_str = idx.extensions.join(",");
                let disk_path = crate::index::content_index_path_for(&idx.root, &exts_str, &ctx.index_base);
                let size_mb = std::fs::metadata(&disk_path)
                    .map(|m| (m.len() as f64 / 1_048_576.0 * 10.0).round() / 10.0)
                    .unwrap_or(0.0);

                let age_secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or(std::time::Duration::ZERO)
                    .as_secs()
                    .saturating_sub(idx.created_at);

                let mut content_info = json!({
                    "type": "content",
                    "root": idx.root,
                    "files": live_files,
                    "uniqueTokens": idx.index.len(),
                    "totalTokens": idx.total_tokens,
                    "extensions": idx.extensions,
                    "sizeMb": size_mb,
                    "ageHours": (age_secs as f64 / 3600.0 * 10.0).round() / 10.0,
                    "inMemory": true,
                });
                if idx.worker_panics > 0 {
                    content_info["workerPanics"] = json!(idx.worker_panics);
                    content_info["degraded"] = json!(true);
                }
                indexes.push(content_info);
            }
            memory_estimate["contentIndex"] = crate::index::estimate_content_index_memory(&idx);
        }
    } else {
        let failure = current_content_build_failure(ctx);
        let mut entry = json!({
            "type": "content",
            "status": if failure.is_some() { "failed" } else { "building" },
        });
        if let Some(error) = failure {
            entry["error"] = json!(error);
            entry["hint"] = json!("Retry xray_reindex for the current workspace. Polling does not retry failed builds.");
        }
        indexes.push(entry);
    }

    // ── Definition index (in-memory) ──
    if let Some(ref def_arc) = ctx.def_index {
        if ctx.def_ready.load(Ordering::Acquire) {
            if let Ok(idx) = def_arc.read() {
                let live_files = idx.live_file_count();
                if live_files > 0 {
                    let disk_path = crate::definitions::definition_index_path_for(
                        &idx.root, &idx.extensions.join(","), &ctx.index_base,
                    );
                    let size_mb = std::fs::metadata(&disk_path)
                        .map(|m| (m.len() as f64 / 1_048_576.0 * 10.0).round() / 10.0)
                        .unwrap_or(0.0);

                    let age_secs = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or(std::time::Duration::ZERO)
                        .as_secs()
                        .saturating_sub(idx.created_at);

                    let call_sites: usize = idx.method_calls.values().map(|v| v.len()).sum();
                    let active_defs: usize = idx.file_index.values().map(|v| v.len()).sum();
                    let mut def_info = json!({
                        "type": "definition",
                        "root": idx.root,
                        "files": live_files,
                        "definitions": active_defs,
                        "callSites": call_sites,
                        "extensions": idx.extensions,
                        "sizeMb": size_mb,
                        "ageHours": (age_secs as f64 / 3600.0 * 10.0).round() / 10.0,
                        "inMemory": true,
                    });
                    if idx.parse_errors > 0 {
                        def_info["readErrors"] = json!(idx.parse_errors);
                    }
                    if idx.lossy_file_count > 0 {
                        def_info["lossyUtf8Files"] = json!(idx.lossy_file_count);
                    }
                    if idx.worker_panics > 0 {
                        def_info["workerPanics"] = json!(idx.worker_panics);
                        def_info["degraded"] = json!(true);
                    }
                    indexes.push(def_info);
                }
                memory_estimate["definitionIndex"] = crate::index::estimate_definition_index_memory(&idx);
            }
        } else {
            indexes.push(json!({
                "type": "definition",
                "status": "building",
            }));
        }
    }

    // ── File list index (disk metadata only — small file, no full deserialization) ──
    {
        let file_index_path = crate::index::index_path_for(&ctx.server_dir(), &ctx.index_base);
        if file_index_path.exists()
            && let Some(root) = crate::index::read_root_from_index_file_pub(&file_index_path) {
                let size_mb = std::fs::metadata(&file_index_path)
                    .map(|m| (m.len() as f64 / 1_048_576.0 * 10.0).round() / 10.0)
                    .unwrap_or(0.0);
                indexes.push(json!({
                    "type": "file-list",
                    "root": root,
                    "sizeMb": size_mb,
                }));
            }
    }

    // ── Git cache (in-memory) ──
    if ctx.git_cache_ready.load(Ordering::Acquire)
        && let Ok(guard) = ctx.git_cache.read()
            && let Some(ref cache) = *guard {
                let cache_path = crate::git::cache::GitHistoryCache::cache_path_for(&ctx.server_dir(), &ctx.index_base);
                let size_mb = std::fs::metadata(&cache_path)
                    .map(|m| (m.len() as f64 / 1_048_576.0 * 10.0).round() / 10.0)
                    .unwrap_or(0.0);

                indexes.push(json!({
                    "type": "git-history",
                    "commits": cache.commits.len(),
                    "files": cache.file_commits.len(),
                    "authors": cache.authors.len(),
                    "branch": cache.branch,
                    "headHash": cache.head_hash,
                    "sizeMb": size_mb,
                    "inMemory": true,
                }));
                memory_estimate["gitCache"] = crate::index::estimate_git_cache_memory(cache);
            }

    // ── Process memory info (Windows only) ──
    let process_memory = crate::index::get_process_memory_info();
    if !process_memory.as_object().is_none_or(|m| m.is_empty()) {
        memory_estimate["process"] = process_memory;
    }

    // Workspace state
    let workspace_state = {
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        json!({
            "dir": ws.dir,
            "mode": ws.mode.to_string(),
            "status": ws.status.to_string(),
            "generation": ws.generation,
        })
    };

    let trigram = ctx.trigram_build_gate.snapshot(&ctx.index);
    let mut info = json!({
        "directory": ctx.index_base.display().to_string(),
        "workspace": workspace_state,
        "indexes": indexes,
        "trigram": {
            "status": trigram.status.as_str(),
            "lastDirtyTrigger": trigram.last_dirty_trigger.as_str(),
            "lastBuildTrigger": trigram.last_build_trigger.as_str(),
            "lastBuildMs": trigram.last_build_ms,
            "lastReadyAtMs": trigram.last_ready_at_ms,
        },
    });

    // ── Watcher observability (Phase 0 of periodic-rescan rollout) ──
    // Only emitted when --watch is enabled. Counters help diagnose missed
    // events: a non-zero `eventsEmptyPaths` is a strong signal that the
    // notify backend dropped path metadata; index drift between filesystem
    // and indexes can occur silently in such cases.
    if ctx.watch_enabled {
        let effective_rescan = if ctx.periodic_rescan_enabled {
            Some(ctx.rescan_interval_sec.max(crate::mcp::watcher::MIN_RESCAN_INTERVAL_SEC))
        } else {
            None
        };
        info["watcher"] = json!({
            "eventsTotal": ctx.watcher_stats.events_total.load(Ordering::Relaxed),
            "eventsEmptyPaths": ctx.watcher_stats.events_empty_paths.load(Ordering::Relaxed),
            "eventsErrors": ctx.watcher_stats.events_errors.load(Ordering::Relaxed),
            "periodicRescanTotal": ctx.watcher_stats.periodic_rescan_total.load(Ordering::Relaxed),
            "periodicRescanDriftEvents": ctx.watcher_stats.periodic_rescan_drift_events.load(Ordering::Relaxed),
            "periodicRescanEnabled": ctx.periodic_rescan_enabled,
            // Effective value after clamp to MIN_RESCAN_INTERVAL_SEC; null when rescan is disabled.
            "effectiveRescanIntervalSec": effective_rescan,
        });
    }

    if !memory_estimate.as_object().is_none_or(|m| m.is_empty()) {
        info["memoryEstimate"] = memory_estimate;
    }

    ToolCallResult::success(utils::json_to_string(&info))
}
// ─── Per-file metadata mode for `xray_info` ──────────────────────────
//
// Returns cheap-to-compute file metadata (lineCount/byteSize/extension/index
// reachability/lineEnding) WITHOUT putting file content into the response. The intended
// caller is an LLM agent that needs to know the line count of a file before
// composing an `xray_edit` call (notably for the append-EOF idiom
// `startLine: lineCount+1, endLine: lineCount`).
//
// `lineCount` semantics MUST match `xray_edit`'s `count_lines` (see
// edit.rs::count_lines): split on '\n' and subtract 1 if the file ends with
// '\n'. This way `xray_info` -> `xray_edit` round-trips without off-by-one.
//
// Security: paths must resolve INSIDE the workspace root; out-of-workspace
// paths return a per-file error instead of metadata. Oversized files
// (>MAX_INDEX_FILE_BYTES) also return an error, mirroring `read_file_lossy`.
fn handle_xray_info_files(ctx: &HandlerContext, files: &[String]) -> ToolCallResult {
    let (server_dir, canonical_server_dir, generation) = {
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        (ws.dir.clone(), ws.canonical_dir.clone(), ws.generation)
    };
    let server_exts: Vec<String> = ctx
        .server_ext
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let def_exts = ctx.def_extensions.clone();
    let xml_on_demand_available = cfg!(feature = "lang-xml") && ctx.def_index.is_some();
    let paths: Vec<(PathBuf, PathBuf)> = files
        .iter()
        .map(|raw_path| resolve_info_paths(raw_path, &server_dir, &canonical_server_dir))
        .collect();
    let index_rules_paths: Vec<PathBuf> = paths
        .iter()
        .map(|(_, index_rules_path)| index_rules_path.clone())
        .collect();
    let content_included = crate::mcp::watcher::included_paths_by_index_rules(
        &canonical_server_dir,
        &index_rules_paths,
        ctx.respect_git_exclude,
        false,
    );
    let definitions_included = crate::mcp::watcher::included_paths_by_index_rules(
        &canonical_server_dir,
        &index_rules_paths,
        ctx.respect_git_exclude,
        true,
    );

    let mut entries = Vec::with_capacity(files.len());
    for (raw_path, (resolved, index_rules_path)) in files.iter().zip(&paths) {
        let path_key = crate::path_identity_key(index_rules_path);
        let reachability = InfoFileReachability {
            resolved,
            index_rules_path,
            included_by_content_rules: content_included.contains(&path_key),
            included_by_definition_rules: definitions_included.contains(&path_key),
        };
        entries.push(file_metadata_entry(
            raw_path,
            &server_dir,
            &canonical_server_dir,
            &server_exts,
            &def_exts,
            xml_on_demand_available,
            reachability,
        ));
    }

    info_coverage::attach_coverage(ctx, &canonical_server_dir, generation, &paths, &mut entries);
    let entries: Vec<_> = entries.into_iter().map(|(entry, _)| entry).collect();
    let summary = json!({
        "requested": files.len(),
        "returned": entries.len(),
    });
    let output = json!({ "files": entries, "summary": summary });
    ToolCallResult::success(utils::json_to_string(&output))
}


/// Resolve the read path and its equivalent canonical-root walker path.
fn resolve_info_paths(
    raw_path: &str,
    server_dir: &str,
    canonical_server_dir: &str,
) -> (PathBuf, PathBuf) {
    let path = Path::new(raw_path);
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        Path::new(server_dir).join(path)
    };
    let index_rules_path = if path.is_absolute() {
        let resolved_key = crate::path_identity_key(&resolved);
        let server_key = crate::path_identity_key(Path::new(server_dir));
        resolved_key
            .strip_prefix(&server_key)
            .map(|relative| Path::new(canonical_server_dir).join(relative))
            .unwrap_or_else(|_| resolved.clone())
    } else {
        Path::new(canonical_server_dir).join(path)
    };
    (resolved, index_rules_path)
}

struct InfoFileReachability<'a> {
    resolved: &'a Path,
    index_rules_path: &'a Path,
    included_by_content_rules: bool,
    included_by_definition_rules: bool,
}

/// Compute metadata or a per-file error for one requested path.
fn file_metadata_entry(
    raw_path: &str,
    server_dir: &str,
    canonical_server_dir: &str,
    server_exts: &[String],
    def_exts: &[String],
    xml_on_demand_available: bool,
    reachability: InfoFileReachability<'_>,
) -> (Value, ReadStatus) {
    let InfoFileReachability {
        resolved,
        index_rules_path,
        included_by_content_rules,
        included_by_definition_rules,
    } = reachability;
    let resolved_str = crate::clean_path(&resolved.to_string_lossy());

    // Workspace boundary check. Use the same logical-path comparison the edit
    // handler uses so symlinked subdirectories within the workspace are
    // accepted, but symlink targets outside are rejected.
    if !crate::is_path_within(&resolved_str, server_dir)
        && !crate::is_path_within(&resolved_str, canonical_server_dir)
    {
        return (json!({
            "path": raw_path,
            "resolvedPath": resolved_str,
            "error": "path is outside the workspace root; pass an absolute path inside the workspace or a workspace-relative path",
        }), ReadStatus::OutsideWorkspace);
    }

    // Stat first to surface size / not-found errors before reading bytes.
    let meta = match std::fs::metadata(resolved) {
        Ok(m) => m,
        Err(e) => {
            let status = if e.kind() == std::io::ErrorKind::NotFound {
                ReadStatus::NotFound
            } else {
                ReadStatus::Failed
            };
            return (json!({
                "path": raw_path,
                "resolvedPath": resolved_str,
                "error": format!("cannot stat file: {}", e),
            }), status);
        }
    };
    if !meta.is_file() {
        return (json!({
            "path": raw_path,
            "resolvedPath": resolved_str,
            "error": "path is not a regular file (use xray_fast dir=<path> for directory listings)",
        }), ReadStatus::NotRegularFile);
    }
    let byte_size = meta.len();
    if byte_size > crate::MAX_INDEX_FILE_BYTES {
        return (json!({
            "path": raw_path,
            "resolvedPath": resolved_str,
            "byteSize": byte_size,
            "error": format!(
                "file is {} bytes, exceeds MAX_INDEX_FILE_BYTES ({} bytes); xray refuses to read it",
                byte_size,
                crate::MAX_INDEX_FILE_BYTES,
            ),
        }), ReadStatus::TooLarge);
    }

    // Reachability is derived from the resolved path using the same extension,
    // hidden, ignore, and git-exclude rules as content/definition indexing.
    let extension = resolved
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let content_extension_enabled = !extension.is_empty()
        && server_exts.iter().any(|e| e == &extension);
    let definition_parser_active = !extension.is_empty()
        && def_exts.iter().any(|e| e.eq_ignore_ascii_case(&extension));
    let inside_git_dir = crate::is_inside_git_dir(index_rules_path);
    let indexed_by_content = content_extension_enabled
        && !inside_git_dir
        && included_by_content_rules;
    let indexed_by_definitions = definition_parser_active
        && !inside_git_dir
        && included_by_definition_rules;
    let excluded_reason = if inside_git_dir {
        Some("insideGitDir")
    } else if !content_extension_enabled {
        Some("extensionNotIndexed")
    } else if !indexed_by_content {
        Some("ignoredByIndexRules")
    } else {
        None
    };
    let indexed = indexed_by_content;
    let xml_on_demand_active = xml_on_demand_available && xml_on_demand_active_for_extension(&extension);
    let symbol_readable_via_definitions = indexed_by_definitions || xml_on_demand_active;
    let apply_index_metadata = |entry: &mut Value| {
        entry["indexedByContent"] = json!(indexed_by_content);
        entry["indexedByDefinitions"] = json!(indexed_by_definitions);
        if let Some(reason) = excluded_reason {
            entry["excludedReason"] = json!(reason);
        }
    };

    // Read content via `read_file_lossy` so BOM detection / UTF-16 decoding
    // matches what `xray_grep`/`xray_edit` see. lineEnding detection runs on
    // the raw bytes (before BOM stripping) so CRLF status reflects the file
    // on disk, not the decoded representation.
    let raw = match std::fs::read(resolved) {
        Ok(b) => b,
        Err(e) => {
            let mut entry = json!({
                "path": raw_path,
                "resolvedPath": resolved_str,
                "byteSize": byte_size,
                "extension": extension,
                "indexed": indexed,
                "definitionParserActive": definition_parser_active,
                "xmlOnDemandActive": xml_on_demand_active,
                "symbolReadableViaDefinitions": symbol_readable_via_definitions,
                "error": format!("cannot read file: {}", e),
            });
            apply_index_metadata(&mut entry);
            return (entry, ReadStatus::Failed);
        }
    };
    let line_ending = detect_line_ending(&raw);

    let (content, was_lossy) = match crate::read_file_lossy(resolved) {
        Ok(pair) => pair,
        Err(e) => {
            let mut entry = json!({
                "path": raw_path,
                "resolvedPath": resolved_str,
                "byteSize": byte_size,
                "extension": extension,
                "indexed": indexed,
                "lineEnding": line_ending,
                "definitionParserActive": definition_parser_active,
                "xmlOnDemandActive": xml_on_demand_active,
                "symbolReadableViaDefinitions": symbol_readable_via_definitions,
                "error": format!("cannot decode file: {}", e),
            });
            apply_index_metadata(&mut entry);
            return (entry, ReadStatus::Failed);
        }
    };
    let line_count = count_lines_for_info(&content);

    let mut entry = json!({
        "path": raw_path,
        "resolvedPath": resolved_str,
        "lineCount": line_count,
        "byteSize": byte_size,
        "extension": extension,
        "indexed": indexed,
        "definitionParserActive": definition_parser_active,
        "xmlOnDemandActive": xml_on_demand_active,
        "symbolReadableViaDefinitions": symbol_readable_via_definitions,
        "lineEnding": line_ending,
    });
    apply_index_metadata(&mut entry);
    if was_lossy {
        entry["lossyUtf8"] = json!(true);
    }
    if indexed_by_definitions {
        entry["hint"] = json!(
            "AST-readable via xray_definitions: request metadata for structure, or read an identified symbol/line directly. containsLine selects by line and needs one resolved file path; bodies are not a verbatim file read."
        );
    } else if xml_on_demand_active {
        entry["hint"] = json!(format!(
            "{} is XML-on-demand parseable. Use xray_definitions file=[\"{}\"] containsLine=N or name=[\"ElementOrText\"] instead of raw read_file scans.",
            raw_path, raw_path
        ));
    }
    (entry, ReadStatus::Readable)
}

fn xml_on_demand_active_for_extension(extension: &str) -> bool {
    #[cfg(feature = "lang-xml")]
    {
        crate::definitions::parser_xml::is_xml_extension(extension)
    }
    #[cfg(not(feature = "lang-xml"))]
    {
        let _ = extension;
        false
    }
}

/// Mirror of `edit::count_lines` so `xray_info`'s `lineCount` matches
/// `xray_edit`'s `originalLineCount`/`newLineCount` exactly. Trailing newline
/// is treated as a terminator, not a line.
fn count_lines_for_info(s: &str) -> usize {
    if s.is_empty() {
        0
    } else {
        s.split('\n').count() - usize::from(s.ends_with('\n'))
    }
}

/// Inspect raw file bytes and report the dominant line-ending style.
/// Returns one of: `"NONE"` (no `\n` at all), `"LF"`, `"CRLF"`, or `"MIXED"`
/// when both LF and CRLF appear. `"MIXED"` is a useful diagnostic — agents can
/// avoid line-based edits on such files until normalised.
///
/// UTF-16 (LE/BE) files are recognised by their BOM and scanned at u16-code-unit
/// granularity so that on-disk CRLF (`00 0D 00 0A` BE / `0D 00 0A 00` LE) is
/// reported as `"CRLF"` instead of being misclassified as `"LF"` because the
/// 0x0A byte is not preceded by a 0x0D byte at byte granularity.
fn detect_line_ending(bytes: &[u8]) -> &'static str {
    // UTF-16 BOM detection — must precede the byte-oriented scan because
    // the byte preceding 0x0A in UTF-16 CRLF is the high half of a NUL
    // code unit, not 0x0D.
    if bytes.len() >= 2 {
        match (bytes[0], bytes[1]) {
            (0xFF, 0xFE) => return detect_line_ending_utf16(&bytes[2..], false),
            (0xFE, 0xFF) => return detect_line_ending_utf16(&bytes[2..], true),
            _ => {}
        }
    }
    let mut has_lf = false;
    let mut has_crlf = false;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            if i > 0 && bytes[i - 1] == b'\r' {
                has_crlf = true;
            } else {
                has_lf = true;
            }
        }
        i += 1;
    }
    match (has_lf, has_crlf) {
        (false, false) => "NONE",
        (true, false) => "LF",
        (false, true) => "CRLF",
        (true, true) => "MIXED",
    }
}

/// Scan UTF-16 code units (after the BOM has been stripped by the caller)
/// looking for `\n` (U+000A) optionally preceded by `\r` (U+000D).
/// `big_endian` selects the byte order for u16 reconstruction.
fn detect_line_ending_utf16(body: &[u8], big_endian: bool) -> &'static str {
    let mut has_lf = false;
    let mut has_crlf = false;
    let mut prev: Option<u16> = None;
    let mut i = 0;
    while i + 1 < body.len() {
        let cu = if big_endian {
            u16::from_be_bytes([body[i], body[i + 1]])
        } else {
            u16::from_le_bytes([body[i], body[i + 1]])
        };
        if cu == 0x000A {
            if prev == Some(0x000D) {
                has_crlf = true;
            } else {
                has_lf = true;
            }
        }
        prev = Some(cu);
        i += 2;
    }
    match (has_lf, has_crlf) {
        (false, false) => "NONE",
        (true, false) => "LF",
        (false, true) => "CRLF",
        (true, true) => "MIXED",
    }
}

/// Drop-resets an `AtomicBool` build flag to `false`. Used by reindex
/// handlers so a panic in the inner build path — caught by
/// `dispatch_request_with_panic_guard` — cannot leave the flag stuck at
/// `true` and block every subsequent reindex with `ALREADY_BUILDING_MSG`.
struct BuildingFlagGuard<'a> {
    flag: &'a std::sync::atomic::AtomicBool,
}

impl<'a> BuildingFlagGuard<'a> {
    fn new(flag: &'a std::sync::atomic::AtomicBool) -> Self {
        Self { flag }
    }
}

impl Drop for BuildingFlagGuard<'_> {
    fn drop(&mut self) {
        self.flag.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Drop-rolls-back workspace state when the reindex handler unwinds via
/// panic. Pairs with `dispatch_request_with_panic_guard` so a panic mid
/// `handle_xray_reindex(_definitions)_inner` cannot leave the workspace
/// stuck in `WorkspaceStatus::Reindexing` (and, on workspace-switch, pinned
/// to a half-built directory) for the lifetime of the server.
///
/// Existing explicit error branches keep their own `rollback_workspace_state`
/// calls. This guard only fires when `std::thread::panicking()` is true at
/// Drop time, so normal early-returns are a no-op.
struct WorkspaceSwitchPanicGuard<'a> {
    ctx: &'a HandlerContext,
    previous_dir: String,
    old_mode: WorkspaceBindingMode,
    old_status: WorkspaceStatus,
    old_generation: u64,
    dismissed: bool,
    expected: (String, u64),
}

impl<'a> WorkspaceSwitchPanicGuard<'a> {
    fn new(
        ctx: &'a HandlerContext,
        previous_dir: String,
        old_mode: WorkspaceBindingMode,
        old_status: WorkspaceStatus,
        old_generation: u64,
        _workspace_changed: bool,
    ) -> Self {
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        Self { ctx, previous_dir, old_mode, old_status, old_generation, dismissed: false,
            expected: (ws.dir.clone(), ws.generation) }
    }

    /// Disarm the guard once the new index has been published and the
    /// workspace is in a coherent committed state. After this, a panic in
    /// best-effort post-commit work (cross-load definitions, watcher
    /// restart, git-cache rebuild) will NOT roll back the now-correct
    /// workspace fields and create an index/workspace mismatch.
    fn dismiss(&mut self) {
        self.dismissed = true;
    }

    fn rollback(&self) {
        rollback_workspace_state(
            self.ctx, (&self.expected.0, self.expected.1), &self.previous_dir,
            self.old_mode, self.old_status, self.old_generation,
        );
    }
}

impl Drop for WorkspaceSwitchPanicGuard<'_> {
    fn drop(&mut self) {
        if self.dismissed || !std::thread::panicking() {
            return;
        }
        self.rollback();
    }
}


fn handle_xray_reindex(ctx: &HandlerContext, args: &Value) -> ToolCallResult {
    // Concurrent build protection: prevent two reindex calls from running simultaneously.
    // Uses compare_exchange for atomic "test-and-set" — only one caller wins.
    if ctx.content_building.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return ToolCallResult::error(ALREADY_BUILDING_MSG.to_string());
    }

    // RAII reset: covers normal return, ?-early-return, AND panics caught
    // upstream by `dispatch_request_with_panic_guard`. Without the guard a
    // handler panic would leave `content_building=true` forever and block
    // every future reindex until process restart.
    let guard = BuildingFlagGuard::new(&ctx.content_building);
    let result = handle_xray_reindex_inner(ctx, args);
    let superseded = result.is_error && result.content.first()
        .and_then(|content| serde_json::from_str::<Value>(&content.text).ok())
        .is_some_and(|body| body["error"] == "WORKSPACE_SUPERSEDED");
    let ws = ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
    let follow = superseded && ws.status == WorkspaceStatus::Resolved && !ctx.content_ready.load(Ordering::Acquire);
    let latest = (ws.dir.clone(), ws.generation);
    drop(guard);
    drop(ws);
    if follow {
        cross_load_content_index_with_options(ctx, &latest.0, 0, None, Some(latest.1));
    }
    result
}

/// Rolls back workspace state to pre-switch values after a failed reindex.
/// Call this in every error branch when `workspace_changed` is true.
fn rollback_workspace_state(
    ctx: &HandlerContext,
    expected: (&str, u64),
    previous_dir: &str,
    old_mode: WorkspaceBindingMode,
    old_status: WorkspaceStatus,
    old_generation: u64,
) {
    let mut ws = ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
    if ws.generation != expected.1 || !code_xray::path_eq(&ws.dir, expected.0) { return; }
    ws.set_dir(previous_dir.to_string());
    ws.mode = old_mode;
    ws.generation = old_generation;
    ws.status = old_status;
}

/// Build or load a content index for the given directory.
///
/// Returns `(index, action_str)` on success. `action_str` is `"loaded_cache"`
/// when an existing on-disk index was reused (only possible when
/// `force_rebuild == false`), or `"rebuilt"` when a fresh index was built
/// from the live filesystem.
///
/// `force_rebuild` is the bug-report 2026-04-28 fix: `xray_reindex` against
/// the current workspace passes `true` so the user-visible “refresh” action
/// actually re-walks the filesystem instead of silently re-loading the same
/// on-disk cache that was already in memory. Workspace-switch cross-loads
/// keep `false` because their cache fast path is a documented binding
/// optimisation, not a freshness guarantee.
fn build_or_load_content_index(
    dir: &str,
    ext: &str,
    index_base: &std::path::Path,
    respect_git_exclude: bool,
    force_rebuild: bool,
) -> Result<(ContentIndex, &'static str, Option<crate::index::PreparedContentIndex>), String> {
    let extensions: Vec<String> = ext.split(',').map(|s| s.trim().to_lowercase()).collect();
    let ext = extensions.join(",");

    if !force_rebuild {
        let loaded = load_content_index(dir, &ext, index_base)
            .ok()
            .or_else(|| find_content_index_for_dir(dir, index_base, &extensions).unwrap_or_else(|err| {
                warn!(error = %err, "existing content cache unusable; rebuilding with explicit MCP options");
                None
            }));

        if let Some(idx) = loaded {
            return Ok((idx, "loaded_cache", None));
        }
    }

    // Build from scratch
    let idx = build_content_index(&ContentIndexArgs {
        dir: dir.to_string(),
        ext: ext.clone(),
        max_age_hours: 24,
        hidden: false,
        no_ignore: false, respect_git_exclude,
        threads: 0,
        min_token_len: DEFAULT_MIN_TOKEN_LEN,
    }).map_err(|e| format!("Failed to build content index: {}", e))?;

    let prepared = match crate::index::prepare_content_index(&idx, index_base) {
        Ok(prepared) => prepared,
        Err(error) => {
            warn!(%error, "Failed to prepare reindexed content on disk; keeping in-memory index");
            return Ok((idx, "rebuilt", None));
        }
    };

    // Reload our own staged shard; the active cache may already be newer.
    let root = idx.root.clone();
    drop(idx);
    crate::index::force_mimalloc_collect();
    crate::index::log_memory("reindex: after drop+mi_collect (content)");

    let (reloaded, prepared) = match prepared.reload(&root) {
        Ok(idx) => (idx, Some(prepared)),
        Err(e) => {
            warn!(error = %e, "Failed to reload content index from disk after reindex, rebuilding");
            let rebuilt = build_content_index(&ContentIndexArgs {
                dir: dir.to_string(), ext: ext.clone(),
                max_age_hours: 24, hidden: false, no_ignore: false, respect_git_exclude,
                threads: 0, min_token_len: DEFAULT_MIN_TOKEN_LEN,
            }).map_err(|e2| format!("Failed to rebuild content index: {}", e2))?;
            (rebuilt, None)
        }
    };
    Ok((reloaded, "rebuilt", prepared))
}

pub(crate) fn effective_definition_build_extensions(ctx: &HandlerContext) -> Vec<String> {
    if !ctx.def_extensions.is_empty() {
        // Keep the startup selection, including opted-in Angular host markup.
        let requested: Vec<&str> = ctx.server_ext.split(',').map(str::trim)
            .filter(|extension| extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm"))
            .chain(ctx.def_extensions.iter().map(String::as_str))
            .collect();
        let mut extensions = ctx.def_extensions.clone();
        extensions.extend(
            crate::definitions::definition_index_extensions(&requested)
                .into_iter()
                .filter(|extension| extension == "html" || extension == "htm"),
        );
        return extensions;
    }

    crate::definitions::definition_extensions()
        .first()
        .map(|extension| vec![(*extension).to_string()])
        .unwrap_or_else(|| vec!["cs".to_string()])
}


/// Cross-load definition index on workspace switch.
/// Returns "loaded_cache", "background_build", "build_in_progress", or None.
#[cfg(test)]
fn cross_load_definition_index(ctx: &HandlerContext, dir: &str) -> Option<&'static str> {
    let generation = ctx.workspace.read().unwrap_or_else(|e| e.into_inner()).generation;
    cross_load_definition_index_at_generation(ctx, dir, generation)
}

#[cfg(test)]
struct DefinitionCrossBuildBarrier {
    reached: std::sync::mpsc::Sender<()>,
    resume: std::sync::mpsc::Receiver<()>,
    completed: std::sync::mpsc::Sender<()>,
    panic_after_resume: bool,
}

#[cfg(test)]
impl Drop for DefinitionCrossBuildBarrier {
    fn drop(&mut self) {
        let _ = self.completed.send(());
    }
}

#[cfg(test)]
static DEFINITION_CROSS_BUILD_BARRIERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, DefinitionCrossBuildBarrier>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

fn cross_load_definition_index_at_generation(ctx: &HandlerContext, dir: &str, expected_generation: u64) -> Option<&'static str> {
    let def_arc = ctx.def_index.as_ref()?;
    let def_ext_vec = effective_definition_build_extensions(ctx);
    let def_ext_str = def_ext_vec.join(",");

    // Try cache load
    let def_loaded = crate::definitions::load_definition_index(dir, &def_ext_str, &ctx.index_base).ok()
        .or_else(|| crate::definitions::find_definition_index_for_dir(dir, &ctx.index_base, &def_ext_vec));

    if let Some(mut idx) = def_loaded {
        idx.shrink_maps();
        let mut current = def_arc.write().unwrap_or_else(|e| e.into_inner());
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        if ws.generation != expected_generation || !code_xray::path_eq(&ws.dir, dir) {
            return Some("superseded");
        }
        crate::definitions::replace_live_definition_index(&mut current, idx);
        ctx.def_ready.store(true, Ordering::Release);
        info!(dir = %dir, "Definition index cross-loaded from cache on workspace switch");
        return Some("loaded_cache");
    }

    let ws = ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
    if ws.generation != expected_generation || !code_xray::path_eq(&ws.dir, dir) {
        return Some("superseded");
    }
    ctx.def_ready.store(false, Ordering::Release);
    if ctx.def_building.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
        info!(dir = %dir, "Definition index background build will follow the current workspace");
        return Some("build_in_progress");
    }
    let mut build_generation = ws.generation;
    drop(ws);
    let bg_def = Arc::clone(def_arc);
    let mut bg_dir = dir.to_string();
    let bg_ext = def_ext_str;
    let bg_idx_base = ctx.index_base.clone();
    let bg_ready = Arc::clone(&ctx.def_ready);
    let bg_building = Arc::clone(&ctx.def_building);
    let bg_workspace = Arc::clone(&ctx.workspace);
    let bg_respect = ctx.respect_git_exclude;
    let mut retry_cache: Option<crate::definitions::DefinitionIndex> = None;
    std::thread::spawn(move || {
        #[cfg(test)]
        let test_barrier = DEFINITION_CROSS_BUILD_BARRIERS.lock().unwrap().remove(&bg_dir);
        let building_guard = BuildingFlagGuard::new(&bg_building);
        #[cfg(test)]
        if let Some(barrier) = &test_barrier {
            barrier.reached.send(()).unwrap();
            barrier.resume.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            assert!(!barrier.panic_after_resume, "simulated definition companion panic");
        }
        loop {
        info!(dir = %bg_dir, "Building definition index in background (workspace switch)");
        let cache_hit = retry_cache.is_some();
        let new_idx = retry_cache.take().unwrap_or_else(|| crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
            dir: bg_dir.clone(), ext: bg_ext.clone(), threads: 0,
            respect_git_exclude: bg_respect,
        }));
        // A surviving shard may be stale and cannot carry runtime coverage gaps.
        let save_failed = if new_idx.freshness_reason().is_some() {
            true
        } else if cache_hit {
            false
        } else if let Err(e) = crate::definitions::save_definition_index(&new_idx, &bg_idx_base) {
            warn!(error = %e, "Failed to save definition index to disk; keeping in-memory index");
            true
        } else {
            false
        };
        let new_idx = if save_failed || cache_hit {
            new_idx
        } else {
            drop(new_idx);
            crate::index::force_mimalloc_collect();
            crate::definitions::load_definition_index(&bg_dir, &bg_ext, &bg_idx_base)
                .unwrap_or_else(|e| {
                    warn!(error = %e, "Failed to reload def index, rebuilding");
                    crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
                        dir: bg_dir.clone(), ext: bg_ext.clone(), threads: 0,
                        respect_git_exclude: bg_respect,
                    })
                })
        };
        // Acquire the index first so waiting for readers does not block a workspace switch.
        // Hold the workspace guard through publication AND flag release.
        let mut current = bg_def.write().unwrap_or_else(|e| e.into_inner());
        let ws = bg_workspace.read().unwrap_or_else(|e| e.into_inner());
        if bg_ready.load(Ordering::Acquire) {
            // A later switch loaded its cache while this build was running.
            drop(building_guard);
            return;
        }
        if ws.generation == build_generation && code_xray::path_eq(&ws.dir, &bg_dir) {
            crate::definitions::replace_live_definition_index(&mut current, new_idx);
            bg_ready.store(true, Ordering::Release);
            drop(building_guard);
            crate::index::log_memory("reindex: def cross-build complete");
            return;
        }
        warn!(dir = %bg_dir, generation = build_generation,
            "Discarding stale definition index background build; rebuilding current workspace");
        let directory_changed = !code_xray::path_eq(&bg_dir, &ws.dir);
        bg_dir = ws.dir.clone();
        build_generation = ws.generation;
        drop(ws);
        drop(current);
        if directory_changed {
            let extensions: Vec<String> = bg_ext.split(',').map(str::to_string).collect();
            retry_cache = crate::definitions::load_definition_index(&bg_dir, &bg_ext, &bg_idx_base).ok()
                .or_else(|| crate::definitions::find_definition_index_for_dir(&bg_dir, &bg_idx_base, &extensions));
        }
        }
    });
    info!(dir = %dir, "Definition index background build started (no cache)");
    Some("background_build")
}

fn content_publication_changed(current: &ContentIndex, dir: &str, baseline: u64) -> bool {
    code_xray::path_eq(&current.root, dir) && current.publication_generation != baseline
}

fn replace_live_content_index(current: &mut ContentIndex, mut index: ContentIndex) -> ContentIndex {
    index.publication_generation = current.publication_generation.wrapping_add(1);
    std::mem::replace(current, index)
}

fn publish_companion_content_index(
    ctx: &HandlerContext,
    dir: &str,
    generation: u64,
    baseline: u64,
    index: ContentIndex,
) -> bool {
    let mut current = ctx.index.write().unwrap_or_else(|e| e.into_inner());
    let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
    if ws.generation != generation || !code_xray::path_eq(&ws.dir, dir)
        || !code_xray::path_eq(&index.root, dir)
        || content_publication_changed(&current, &index.root, baseline) {
        return false;
    }
    replace_live_content_index(&mut current, index);
    utils::record_content_index_publish(&ctx.index_epoch);
    ctx.content_ready.store(true, Ordering::Release);
    *ctx.content_build_failure.write().unwrap_or_else(|e| e.into_inner()) = None;
    ctx.file_index_dirty.store(true, Ordering::Release);
    true
}

#[cfg(test)]
static CONTENT_CROSS_BUILD_COMPLETED: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::sync::mpsc::Sender<()>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
struct ContentCrossBuildBarrier {
    reached: std::sync::mpsc::Sender<()>,
    resume: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
static CONTENT_CROSS_BUILD_BARRIERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, ContentCrossBuildBarrier>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
static CONTENT_PREPARATION_BARRIERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, ContentCrossBuildBarrier>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
fn cross_load_content_index(ctx: &HandlerContext, dir: &str) -> Option<&'static str> {
    cross_load_content_index_with_options(ctx, dir, 0, None, None)
}

#[cfg(test)]
#[derive(Default)]
struct ContentBuildProbe {
    calls: std::sync::Mutex<Vec<String>>,
    active: std::sync::atomic::AtomicUsize,
    max_active: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
static CONTENT_BUILD_PROBES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Arc<ContentBuildProbe>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
struct ContentBuildInvocation(Option<Arc<ContentBuildProbe>>);

#[cfg(test)]
impl ContentBuildInvocation {
    fn start(ctx: &HandlerContext, dir: &str) -> Self {
        let probe = CONTENT_BUILD_PROBES.lock().unwrap().get(&ctx.index_base).cloned();
        if let Some(probe) = &probe {
            probe.calls.lock().unwrap().push(dir.to_string());
            let active = probe.active.fetch_add(1, Ordering::AcqRel) + 1;
            probe.max_active.fetch_max(active, Ordering::AcqRel);
        }
        Self(probe)
    }
}

#[cfg(test)]
impl Drop for ContentBuildInvocation {
    fn drop(&mut self) {
        if let Some(probe) = &self.0 { probe.active.fetch_sub(1, Ordering::AcqRel); }
    }
}

pub(crate) fn start_content_index_build(
    ctx: &HandlerContext,
    threads: usize,
    terminal: Arc<AtomicBool>,
) {
    crate::index::log_phase("contentBuildQueued", &[("cacheHitContent", "false".into())]);
    cross_load_content_index_with_options(ctx, &ctx.server_dir(), threads, Some(terminal), None);
}

fn current_content_build_failure(ctx: &HandlerContext) -> Option<String> {
    let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
    ctx.content_build_failure.read().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|failure| failure.generation == ws.generation && code_xray::path_eq(&failure.dir, &ws.dir))
        .map(|failure| failure.error.clone())
}

pub struct ContentBuildFailure {
    dir: String,
    generation: u64,
    error: String,
}

fn cached_content_index(ctx: &HandlerContext, dir: &str) -> Option<ContentIndex> {
    load_content_index(dir, &ctx.server_ext, &ctx.index_base).ok().or_else(|| {
        let extensions: Vec<String> = ctx.server_ext.split(',').map(str::to_string).collect();
        find_content_index_for_dir(dir, &ctx.index_base, &extensions).unwrap_or_else(|err| {
            warn!(error = %err, "existing content cache unusable");
            None
        })
    })
}

/// Cross-load content index on workspace switch from `handle_xray_reindex_definitions_inner`.
/// Mirrors `cross_load_definition_index` for symmetry.
/// Tries cache first, then schedules a background build if no cache exists.
/// Returns `Some("loaded_cache")`, `Some("background_build")`, or
/// `Some("build_in_progress")` describing the action taken.
fn cross_load_content_index_with_options(
    ctx: &HandlerContext,
    dir: &str,
    threads: usize,
    terminal: Option<Arc<AtomicBool>>,
    generation: Option<u64>,
) -> Option<&'static str> {
    let expected_generation = generation.unwrap_or_else(|| ctx.workspace.read().unwrap_or_else(|e| e.into_inner()).generation);
    let baseline = ctx.index.read().unwrap_or_else(|e| e.into_inner()).publication_generation;
    let content_loaded = cached_content_index(ctx, dir);

    if let Some(idx) = content_loaded {
        let had_watch = ctx.index.read()
            .map(|i| i.file_tokens_authoritative || i.path_to_id.is_some())
            .unwrap_or(false) || ctx.watch_enabled;
        let idx = if had_watch {
            crate::mcp::watcher::build_watch_index_from(idx)
        } else {
            idx
        };
        if !publish_companion_content_index(ctx, dir, expected_generation, baseline, idx) {
            if let Some(terminal) = terminal { terminal.store(true, Ordering::Release); }
            return Some("superseded");
        }
        if let Some(terminal) = terminal { terminal.store(true, Ordering::Release); }
        info!(dir = %dir, "Content index cross-loaded from cache on workspace switch");
        // Warm `file_tokens` in background so the first user edit avoids the
        // ~2.6 s rebuild under the watcher write lock. Lazy guard remains as
        // safety net. No-op when watch mode was not active.
        if had_watch {
            crate::mcp::watcher::schedule_rebuild_file_tokens(Arc::clone(&ctx.index));
        }
        // Invalidate file-list index
        if let Ok(mut fi) = ctx.file_index.write() { *fi = None; }
        ctx.file_index_dirty.store(true, Ordering::Relaxed);
        return Some("loaded_cache");
    }

    // No cache — start background build
    let current = ctx.index.read().unwrap_or_else(|e| e.into_inner());
    let ws = ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
    if ws.generation != expected_generation || !code_xray::path_eq(&ws.dir, dir)
        || content_publication_changed(&current, &ws.canonical_dir, baseline) {
        if let Some(terminal) = terminal { terminal.store(true, Ordering::Release); }
        return Some("superseded");
    }
    ctx.content_ready.store(false, Ordering::Release);
    *ctx.content_build_failure.write().unwrap_or_else(|e| e.into_inner()) = None;
    if ctx.content_building.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
        info!(dir = %dir, "Content index background build will follow the current workspace");
        return Some("build_in_progress");
    }
    drop(ws);
    drop(current);
    let bg_ctx = ctx.clone();
    let bg_dir = dir.to_string();
    std::thread::spawn(move || {
        let mut owner = ContentBuildOwner { ctx: &bg_ctx, active: true, terminal,
            binding: (bg_dir.clone(), expected_generation) };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_content_build(&mut owner, bg_dir.clone(), expected_generation, threads);
        }));
        if result.is_err() {
            warn!("Content index background build panicked");
        }
        drop(owner);
        #[cfg(test)]
        if let Some(done) = CONTENT_CROSS_BUILD_COMPLETED.lock().unwrap().remove(&bg_dir) {
            let _ = done.send(());
        }
    });
    info!(dir = %dir, "Content index background build started (no cache)");
    Some("background_build")
}

struct ContentBuildOwner<'a> {
    ctx: &'a HandlerContext,
    active: bool,
    terminal: Option<Arc<AtomicBool>>,
    binding: (String, u64),
}

impl ContentBuildOwner<'_> {
    // Caller holds the workspace write guard: releasing cannot steal a successor's gate.
    fn finish(&mut self) {
        self.ctx.content_building.store(false, Ordering::Release);
        self.active = false;
        if let Some(terminal) = &self.terminal { terminal.store(true, Ordering::Release); }
    }
}

impl Drop for ContentBuildOwner<'_> {
    fn drop(&mut self) {
        if self.active {
            let ws = self.ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
            if !self.ctx.content_ready.load(Ordering::Acquire)
                && ws.generation == self.binding.1 && code_xray::path_eq(&ws.dir, &self.binding.0) {
                *self.ctx.content_build_failure.write().unwrap_or_else(|e| e.into_inner()) =
                    Some(ContentBuildFailure { dir: ws.dir.clone(), generation: ws.generation,
                        error: "Content index background build panicked".into() });
            }
            self.finish();
        }
    }
}

fn run_content_build(owner: &mut ContentBuildOwner<'_>, mut dir: String, mut generation: u64, threads: usize) {
    let ctx = owner.ctx;
    loop {
        owner.binding = (dir.clone(), generation);
        let started = Instant::now();
        let baseline = ctx.index.read().unwrap_or_else(|e| e.into_inner()).publication_generation;
        let cached = cached_content_index(ctx, &dir);
        let cache_hit = cached.is_some();
        let result = match cached {
            Some(index) => Ok(index),
            None => {
                #[cfg(test)]
                let _invocation = ContentBuildInvocation::start(ctx, &dir);
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build_content_index(&ContentIndexArgs {
                dir: dir.clone(), ext: ctx.server_ext.clone(),
                max_age_hours: 24, hidden: false, no_ignore: false,
                respect_git_exclude: ctx.respect_git_exclude,
                threads, min_token_len: DEFAULT_MIN_TOKEN_LEN,
                }))).unwrap_or_else(|_| Err(std::io::Error::other("Content index background build panicked").into()))
            }
        };
        let build_elapsed = started.elapsed();
        #[cfg(test)]
        {
            let barrier = CONTENT_CROSS_BUILD_BARRIERS.lock().unwrap().remove(&dir);
            if let Some(barrier) = barrier {
                let _ = barrier.reached.send(());
                let _ = barrier.resume.recv_timeout(std::time::Duration::from_secs(10));
            }
        }
        // LOCK ORDER: index -> workspace. Only snapshot/preflight under these guards.
        let (had_watch, canonical_dir) = {
            let current = ctx.index.read().unwrap_or_else(|e| e.into_inner());
            let ws = ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
            if ctx.content_ready.load(Ordering::Acquire)
                && (code_xray::path_eq(&current.root, &ws.dir) || code_xray::path_eq(&current.root, &ws.canonical_dir)) {
                owner.finish();
                return;
            }
            if ws.generation != generation || !code_xray::path_eq(&ws.dir, &dir) {
                dir = ws.dir.clone();
                generation = ws.generation;
                drop(ws);
                drop(current);
                continue;
            }
            (ctx.watch_enabled || current.file_tokens_authoritative || current.path_to_id.is_some(), ws.canonical_dir.clone())
        };
        let result = result.and_then(|index| {
            if code_xray::path_eq(&index.root, &dir) || code_xray::path_eq(&index.root, &canonical_dir) {
                Ok(index)
            } else {
                Err(std::io::Error::other("Built content index does not match the current workspace").into())
            }
        }).and_then(|mut index| {
            #[cfg(test)]
            {
                let barrier = CONTENT_PREPARATION_BARRIERS.lock().unwrap().remove(&dir);
                if let Some(barrier) = barrier {
                    let _ = barrier.reached.send(());
                    let _ = barrier.resume.recv_timeout(std::time::Duration::from_secs(10));
                }
            }
            let save_started = Instant::now();
            let prepared = if !cache_hit {
                match crate::index::prepare_content_index(&index, &ctx.index_base) {
                    Err(error) => {
                        warn!(%error, "Failed to prepare content index on disk; keeping fresh in-memory index");
                        None
                    }
                    Ok(prepared) if owner.terminal.is_some() => {
                        let root = index.root.clone();
                        drop(index);
                        crate::index::force_mimalloc_collect();
                        index = prepared.reload(&root)
                            .map_err(|error| std::io::Error::other(format!("Failed to reload saved content index: {error}")))?;
                        Some(prepared)
                    }
                    Ok(prepared) => Some(prepared),
                }
            } else { None };
            let save_elapsed = save_started.elapsed();
            if had_watch { index = crate::mcp::watcher::build_watch_index_from(index); }
            index.shrink_maps();
            if code_xray::path_eq(&index.root, &dir) || code_xray::path_eq(&index.root, &canonical_dir) {
                Ok((index, prepared, save_elapsed))
            } else {
                Err(std::io::Error::other("Prepared content index does not match the current workspace").into())
            }
        });
        // LOCK ORDER: index -> workspace. Preparation may have been superseded.
        let mut current = ctx.index.write().unwrap_or_else(|e| e.into_inner());
        let ws = ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
        // A cache publication for the latest binding wins over any outgoing work.
        if ctx.content_ready.load(Ordering::Acquire)
            && (code_xray::path_eq(&current.root, &ws.dir) || code_xray::path_eq(&current.root, &ws.canonical_dir)) {
            owner.finish();
            return;
        }
        if ws.generation != generation || !code_xray::path_eq(&ws.dir, &dir) {
            dir = ws.dir.clone();
            generation = ws.generation;
            drop(ws);
            drop(current);
            continue;
        }
        if content_publication_changed(&current, &ws.canonical_dir, baseline) {
            continue;
        }
        match result {
            Ok((index, prepared, save_elapsed)) => {
                let file_count = index.files.len();
                let token_count = index.index.len();
                if let Some(prepared) = prepared {
                    match prepared.publish() {
                        Err(error) => warn!(%error, "Failed to save content index; keeping fresh in-memory index"),
                        Ok(()) if owner.terminal.is_some() => {
                            let saved = crate::content_index_path_for(&index.root, &index.extensions.join(","), &ctx.index_base);
                            crate::index::cleanup_stale_same_root_indexes(&ctx.index_base, &saved, &index.root, "word-search");
                        }
                        Ok(()) => {}
                    }
                }
                let previous = replace_live_content_index(&mut current, index);
                utils::record_content_index_publish(&ctx.index_epoch);
                *ctx.content_build_failure.write().unwrap_or_else(|e| e.into_inner()) = None;
                ctx.content_ready.store(true, Ordering::Release);
                ctx.file_index_dirty.store(true, Ordering::Release);
                owner.finish();
                drop(ws);
                drop(current);
                drop(previous);
                if had_watch {
                    crate::mcp::watcher::schedule_rebuild_file_tokens(Arc::clone(&ctx.index));
                }
                crate::index::log_phase("contentReady", &[
                    ("cacheHitContent", cache_hit.to_string()),
                    ("contentBuildMs", crate::index::format_duration_ms(build_elapsed)),
                    ("contentSaveMs", crate::index::format_duration_ms(save_elapsed)),
                    ("contentTotalBuildMs", crate::index::format_duration_ms(started.elapsed())),
                    ("contentReadyAtMs", format!("{:.1}", crate::index::debug_elapsed_ms().unwrap_or(0.0))),
                    ("contentFilesRead", file_count.to_string()),
                    ("contentUniqueTokens", token_count.to_string()),
                ]);
                if owner.terminal.is_some() {
                    warm_trigram_index(&ctx.index, &ctx.trigram_build_gate);
                }
                return;
            }
            Err(error) => {
                warn!(%error, "Failed to build current content index");
                *ctx.content_build_failure.write().unwrap_or_else(|e| e.into_inner()) =
                    Some(ContentBuildFailure { dir, generation, error: error.to_string() });
                crate::index::log_phase("contentBuildFailed", &[("error", error.to_string())]);
                owner.finish();
                return;
            }
        }
    }
}


fn complete_workspace_reindex(
    ctx: &HandlerContext,
    dir: &str,
    generation: u64,
    completion_needed: bool,
    content_primary: bool,
    filters_changed: bool,
) -> Option<&'static str> {
    if completion_needed {
        ctx.trigram_build_gate.stop_worker(false);
    }
    let companion_action = if completion_needed {
        if content_primary {
            cross_load_definition_index_at_generation(ctx, dir, generation)
        } else {
            cross_load_content_index_with_options(ctx, dir, 0, None, Some(generation))
        }
    } else {
        None
    };
    if completion_needed {
        if let Ok(mut cache) = ctx.current_branch_cache.write() {
            let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
            if ws.generation != generation || !code_xray::path_eq(&ws.dir, dir) { return Some("superseded"); }
            cache.clear();
        }
        if let Ok(mut files) = ctx.file_index.write() {
            let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
            if ws.generation != generation || !code_xray::path_eq(&ws.dir, dir) { return Some("superseded"); }
            *files = None;
            ctx.file_index_dirty.store(true, Ordering::Release);
        }
        rebuild_git_cache_for_workspace(ctx, dir, generation);
    }
    if ctx.watch_enabled && (completion_needed || filters_changed) {
        restart_watcher_for_workspace_at_generation(ctx, dir, generation);
    }
    companion_action
}

/// Restart file watcher for a new workspace directory.
#[cfg(test)]
fn restart_watcher_for_workspace(ctx: &HandlerContext, dir: &str) {
    let generation = ctx.workspace.read().unwrap_or_else(|e| e.into_inner()).generation;
    restart_watcher_for_workspace_at_generation(ctx, dir, generation);
}

fn restart_watcher_for_workspace_at_generation(ctx: &HandlerContext, dir: &str, generation: u64) {
    // Increment watcher generation — old watcher will detect the mismatch and exit.
    // This supports unlimited sequential workspace switches (generation counter, not boolean).
    // Start new watcher for new directory.
    let watch_dir = std::fs::canonicalize(dir)
        .unwrap_or_else(|_| std::path::PathBuf::from(dir));
    let ext_vec = ctx.index.read().unwrap_or_else(|e| e.into_inner()).extensions.clone();
    let def_ext_vec = ctx.def_index.as_ref()
        .and_then(|idx| idx.read().ok().map(|idx| idx.extensions.clone()))
        .unwrap_or_else(|| ctx.def_extensions.clone());
    let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
    if ws.generation != generation || !code_xray::path_eq(&ws.dir, dir) { return; }
    let new_gen = ctx.watcher_generation.fetch_add(1, Ordering::Release) + 1;
    if let Err(e) = crate::mcp::watcher::start_watcher(
        Arc::clone(&ctx.index),
        ctx.def_index.as_ref().map(Arc::clone),
        watch_dir,
        ext_vec.clone(),
        def_ext_vec.clone(),
        ctx.watch_debounce_ms,
        ctx.index_base.clone(),
        Arc::clone(&ctx.content_build_terminal),
        Arc::clone(&ctx.def_build_terminal),
        Arc::clone(&ctx.file_index_dirty),
        Arc::clone(&ctx.watcher_generation),
        new_gen,
        Arc::clone(&ctx.index_epoch),
        Arc::clone(&ctx.watcher_stats),
        ctx.respect_git_exclude,
        Arc::clone(&ctx.autosave_dirty),
        Arc::clone(&ctx.trigram_build_gate),
        [Arc::clone(&ctx.content_building), Arc::clone(&ctx.def_building)],
    ) {
        warn!(error = %e, "Failed to restart file watcher for new workspace");
    } else {
        info!(dir = %dir, generation = new_gen, "File watcher restarted for new workspace");
    }

    // ── Respawn the periodic-rescan fail-safe for the new workspace ──
    // The previous rescan thread exits on generation change (see
    // `start_periodic_rescan`), so without this call the Phase-3 fail-safe
    // would be permanently disabled after any workspace switch.
    if let Some(interval) = crate::mcp::watcher::periodic_rescan_interval(ctx.periodic_rescan_enabled, ctx.rescan_interval_sec) {
        let watch_dir_rescan = std::fs::canonicalize(dir)
            .unwrap_or_else(|_| std::path::PathBuf::from(dir));
        crate::mcp::watcher::start_periodic_rescan(
            Arc::clone(&ctx.index),
            ctx.def_index.as_ref().map(Arc::clone),
            Arc::clone(&ctx.file_index),
            Arc::clone(&ctx.file_index_dirty),
            watch_dir_rescan,
            ext_vec,
            def_ext_vec,
            interval,
            Arc::clone(&ctx.watcher_generation),
            new_gen,
            Arc::clone(&ctx.index_epoch),
            Arc::clone(&ctx.watcher_stats),
            ctx.respect_git_exclude,
            Arc::clone(&ctx.autosave_dirty),
            Arc::clone(&ctx.trigram_build_gate),
            Arc::clone(&ctx.content_build_terminal),
            Arc::clone(&ctx.def_build_terminal),
            [Arc::clone(&ctx.content_building), Arc::clone(&ctx.def_building)],
        );
    }
}

/// Rebuild git history cache for a new workspace directory (background thread).
fn rebuild_git_cache_for_workspace(ctx: &HandlerContext, dir: &str, expected_generation: u64) {
    let generation = {
        let mut cache = ctx.git_cache.write().unwrap_or_else(|e| e.into_inner());
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        if ws.generation != expected_generation || !code_xray::path_eq(&ws.dir, dir) { return; }
        *cache = None;
        ctx.git_cache_ready.store(false, Ordering::Release);
        ws.generation
    };

    // Start background rebuild
    let bg_git_cache = Arc::clone(&ctx.git_cache);
    let bg_git_ready = Arc::clone(&ctx.git_cache_ready);
    let bg_dir = dir.to_string();
    let bg_idx_base = ctx.index_base.clone();
    let bg_workspace = Arc::clone(&ctx.workspace);
    std::thread::spawn(move || {
        let finish = |cache| {
            publish_workspace_git_cache(
                &bg_git_cache, &bg_git_ready, &bg_workspace, &bg_dir, generation, cache,
            );
        };
        let repo_path = std::path::PathBuf::from(&bg_dir);
        let git_dir = repo_path.join(".git");
        if !git_dir.exists() {
            info!(dir = %bg_dir, "No .git directory in new workspace, skipping git cache");
            finish(None);
            return;
        }
        let branch = match GitHistoryCache::detect_default_branch(&repo_path) {
            Ok(b) => b,
            Err(e) => {
                warn!(error = %e, "Failed to detect default branch for new workspace");
                finish(None);
                return;
            }
        };
        let cache_path = GitHistoryCache::cache_path_for(&bg_dir, &bg_idx_base);
        // Try load from disk first. Accept ONLY if the on-disk cache is
        // still valid for the CURRENT branch HEAD AND the current shallow
        // state. Without this check a cache built before `git fetch
        // --unshallow` (or any new `--depth=N` fetch) would be silently
        // republished on workspace switch — HEAD does not move during
        // unshallow, so the legacy validity check alone cannot see it.
        let cache = if cache_path.exists() {
            let disk_cache = GitHistoryCache::load_from_disk(&cache_path).ok();
            match disk_cache {
                Some(c) => {
                    let current_head = crate::background_command("git")
                        .args(["rev-parse", &branch])
                        .current_dir(&repo_path)
                        .output()
                        .ok()
                        .and_then(|out| {
                            if out.status.success() {
                                Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
                            } else {
                                None
                            }
                        });
                    let current_shallow_fp = crate::git::shallow_fingerprint(&bg_dir);
                    match current_head {
                        Some(head) if c.is_valid_for_with_shallow(
                            &head,
                            current_shallow_fp.as_deref(),
                        ) => {
                            c.backfill_owner_metadata(&cache_path, &repo_path);
                            Some(c)
                        }
                        _ => None,
                    }
                }
                None => None,
            }
        } else {
            None
        };
        let cache = match cache {
            Some(c) => c,
            None => {
                match GitHistoryCache::build(&repo_path, &branch) {
                    Ok(c) => {
                        if let Err(error) = c.save_to_disk(&cache_path, &repo_path) {
                            warn!(%error, "Failed to save Git cache for new workspace");
                        }
                        c
                    }
                    Err(e) => {
                        warn!(error = %e, "Failed to build git cache for new workspace");
                        finish(None);
                        return;
                    }
                }
            }
        };
        info!(dir = %bg_dir, commits = cache.commits.len(), "Git cache rebuilt for new workspace");
        finish(Some(cache));
    });
}

pub(crate) fn publish_workspace_git_cache(
    cache: &RwLock<Option<GitHistoryCache>>,
    ready: &AtomicBool,
    workspace: &RwLock<WorkspaceBinding>,
    dir: &str,
    generation: u64,
    value: Option<GitHistoryCache>,
) {
    let mut cache = cache.write().unwrap_or_else(|e| e.into_inner());
    let ws = workspace.read().unwrap_or_else(|e| e.into_inner());
    if ws.generation == generation && code_xray::path_eq(&ws.dir, dir) {
        *cache = value;
        ready.store(true, Ordering::Release);
    }
}

fn superseded_reindex_response() -> ToolCallResult {
    ToolCallResult::error(utils::json_to_string(&json!({
        "error": "WORKSPACE_SUPERSEDED",
        "message": "Workspace changed while reindexing; the outgoing result was not published.",
        "hint": "Retry reindexing the current workspace if it still needs indexing.",
    })))
}

#[cfg(test)]
static PRIMARY_REINDEX_BARRIERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, ContentCrossBuildBarrier>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

#[cfg(test)]
fn pause_primary_reindex(dir: &str) {
    let barrier = PRIMARY_REINDEX_BARRIERS.lock().unwrap().remove(dir);
    if let Some(barrier) = barrier {
        let _ = barrier.reached.send(());
        let _ = barrier.resume.recv_timeout(std::time::Duration::from_secs(10));
    }
}

fn handle_xray_reindex_inner(ctx: &HandlerContext, args: &Value) -> ToolCallResult {
    let current_dir = ctx.server_dir();
    let dir = args.get("dir").and_then(|v| v.as_str())
        .map(|d| {
            std::fs::canonicalize(d)
                .map(|p| clean_path(&p.to_string_lossy()))
                .unwrap_or_else(|_| d.to_string())
        })
        .unwrap_or_else(|| current_dir.clone());
    // 2026-04-25 list-params migration: `ext` is array<string>. Bridge into a
    // comma-joined String for downstream `build_or_load_content_index`.
    let ext = match utils::read_string_array(args, "ext") {
        Ok(v) if v.is_empty() => ctx.server_ext.clone(),
        Ok(v) => v.join(","),
        Err(e) => return ToolCallResult::error(e),
    };

    // Determine if workspace is changing
    let previous_dir = current_dir.clone();
    let workspace_changed = !code_xray::path_eq(&dir, &previous_dir);

    // Check if workspace switch is allowed (only blocked in PinnedCli mode)
    if workspace_changed {
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        if ws.mode == WorkspaceBindingMode::PinnedCli {
            return ToolCallResult::error(format!(
                "Server is pinned to --dir {} and cannot switch workspaces. \
                 To rebuild this pinned workspace, omit the `dir` argument; \
                 to index a different workspace, start another server instance or use CLI.",
                previous_dir
            ));
        }
    }

    // Save old state for rollback on error
    let (old_mode, old_status, old_generation) = {
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        (ws.mode, ws.status, ws.generation)
    };
    let completion_needed = workspace_changed || old_status == WorkspaceStatus::Reindexing;

    // Claim this binding only if no roots response has superseded the snapshot.
    let expected_generation = {
        let mut ws = ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
        if ws.generation != old_generation || !code_xray::path_eq(&ws.dir, &previous_dir) {
            return superseded_reindex_response();
        }
        if workspace_changed {
            ws.set_dir(dir.clone());
            ws.mode = WorkspaceBindingMode::ManualOverride;
            ws.generation += 1;
            ws.status = WorkspaceStatus::Reindexing;
            info!(dir = %dir, previous = %previous_dir, generation = ws.generation, "Workspace switched via xray_reindex");
        }
        ws.generation
    };

    // Panic-rollback safety: covers the window from here through the
    // `ws.status = Resolved` commit point below. Pairs with the dispatcher
    // panic guard in `mcp::server::dispatch_request_with_panic_guard`.
    let mut switch_panic_guard = WorkspaceSwitchPanicGuard::new(
        ctx,
        previous_dir.clone(),
        old_mode,
        old_status,
        old_generation,
        workspace_changed,
    );
    switch_panic_guard.expected = (dir.clone(), expected_generation);
    #[cfg(test)]
    pause_primary_reindex(&dir);

    info!(dir = %dir, ext = %ext, "Rebuilding content index");
    let start = Instant::now();

    // Phase 1: Build or load content index.
    //
    // Force rebuild when the user reindexed the *current* workspace - that is
    // the operator's escape hatch for stale freshness signals. Workspace
    // switches keep the cache fast path because they are a binding action,
    // not a freshness action; an explicit `useCache: true` argument lets a
    // caller opt back into the cache for the current workspace if they care
    // about cold-rebuild latency more than freshness.
    let user_wants_cache = args.get("useCache").and_then(|v| v.as_bool()).unwrap_or(false);
    let force_rebuild = !workspace_changed && !user_wants_cache;
    let baseline = match ctx.index.read() {
        Ok(index) => index.publication_generation,
        Err(error) => {
            switch_panic_guard.rollback();
            return ToolCallResult::error(format!("Failed to read content index: {error}"));
        }
    };
    let (new_index, index_action, prepared) = match build_or_load_content_index(
        &dir, &ext, &ctx.index_base, ctx.respect_git_exclude, force_rebuild,
    ) {
        Ok(result) => result,
        Err(e) => {
            switch_panic_guard.rollback();
            let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
            if ws.generation != old_generation || !code_xray::path_eq(&ws.dir, &previous_dir) {
                return superseded_reindex_response();
            }
            return ToolCallResult::error(e);
        }
    };

    let file_count = new_index.files.len();
    let token_count = new_index.index.len();

    // Rebuild mutation lookups if watcher is active.
    // Without this, watcher becomes no-op after reindex (path_to_id = None).
    let (had_watch, content_extensions_changed) = ctx.index.read()
        .map(|idx| (idx.file_tokens_authoritative, idx.extensions != new_index.extensions))
        .unwrap_or((false, false));
    let new_index = if had_watch {
        crate::mcp::watcher::build_watch_index_from(new_index)
    } else {
        new_index
    };

    // Update in-memory cache
    match ctx.index.write() {
        Ok(mut idx) => {
            let mut ws = ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
            if ws.generation != expected_generation || !code_xray::path_eq(&ws.dir, &dir) {
                switch_panic_guard.dismiss();
                return superseded_reindex_response();
            }
            if content_publication_changed(&idx, &new_index.root, baseline) {
                switch_panic_guard.dismiss();
                return ToolCallResult::error("Content index changed during rebuild; retry xray_reindex.".to_string());
            }
            if let Some(prepared) = prepared
                && let Err(error) = prepared.publish()
            {
                warn!(%error, "Failed to save reindexed content to disk; keeping in-memory index");
            }
            replace_live_content_index(&mut idx, new_index);
            if ctx.watch_enabled && (completion_needed || content_extensions_changed) {
                ctx.watcher_generation.fetch_add(1, Ordering::AcqRel);
            }
            if completion_needed && ctx.def_index.is_some() {
                ctx.def_ready.store(false, Ordering::Release);
            }
            ws.status = WorkspaceStatus::Resolved;
            ctx.content_ready.store(true, Ordering::Release);
            *ctx.content_build_failure.write().unwrap_or_else(|e| e.into_inner()) = None;
            ctx.index_epoch.fetch_add(1, Ordering::AcqRel);
            switch_panic_guard.dismiss();
        }
        Err(e) => {
            // Rollback workspace state to avoid getting stuck in Reindexing
            switch_panic_guard.rollback();
            return ToolCallResult::error(format!("Failed to update in-memory index: {}", e));
        }
    }

    // Warm `file_tokens` in background so the first user edit avoids the
    // ~2.6 s rebuild under the watcher write lock. Lazy guard remains as
    // safety net. No-op when watch mode was not active.
    if had_watch {
        crate::mcp::watcher::schedule_rebuild_file_tokens(Arc::clone(&ctx.index));
    }

    // Force mimalloc to return freed pages (old index) to OS
    crate::index::force_mimalloc_collect();
    crate::index::log_memory("reindex: after replace+mi_collect (content)");

    // Phase 2: Cross-load definition index on workspace switch
    let def_index_action = complete_workspace_reindex(
        ctx, &dir, expected_generation, completion_needed, true, content_extensions_changed,
    );

    let elapsed = start.elapsed();

    let mut output = json!({
        "status": "ok",
        "files": file_count,
        "uniqueTokens": token_count,
        "rebuildTimeMs": elapsed.as_secs_f64() * 1000.0,
        "indexAction": index_action,
        "rebuiltFromDisk": index_action == "rebuilt",
        "forceRebuild": force_rebuild,
    });
    if workspace_changed {
        output["workspaceChanged"] = json!(true);
        output["previousServerDir"] = json!(previous_dir);
    }
    if let Some(action) = def_index_action {
        output["defIndexAction"] = json!(action);
    }
    output["serverDir"] = json!(dir);

    // Invalidate file-list index so xray_fast rebuilds it on next call
    if let Ok(mut fi) = ctx.file_index.write() {
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        if ws.generation == expected_generation && code_xray::path_eq(&ws.dir, &dir) {
            *fi = None;
            ctx.file_index_dirty.store(true, Ordering::Relaxed);
        }
    }

    ToolCallResult::success(utils::json_to_string(&output))
}

fn handle_xray_reindex_definitions(ctx: &HandlerContext, args: &Value) -> ToolCallResult {
    // Concurrent build protection (same pattern as handle_xray_reindex).
    if ctx.def_building.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return ToolCallResult::error(ALREADY_BUILDING_MSG.to_string());
    }

    // RAII reset — see handle_xray_reindex for rationale (panic-safety under
    // the dispatcher panic guard).
    let _guard = BuildingFlagGuard::new(&ctx.def_building);
    handle_xray_reindex_definitions_inner(ctx, args)
}

fn handle_xray_reindex_definitions_inner(ctx: &HandlerContext, args: &Value) -> ToolCallResult {
    let def_index_arc = match &ctx.def_index {
        Some(di) => Arc::clone(di),
        None => return ToolCallResult::error(
            "Definition index not available. Start server with --definitions flag.".to_string()
        ),
    };

    let current_dir = ctx.server_dir();
    let dir = args.get("dir").and_then(|v| v.as_str())
        .map(|d| {
            std::fs::canonicalize(d)
                .map(|p| clean_path(&p.to_string_lossy()))
                .unwrap_or_else(|_| d.to_string())
        })
        .unwrap_or_else(|| current_dir.clone());
    let extensions = match utils::read_string_array(args, "ext") {
        Ok(v) if v.is_empty() => effective_definition_build_extensions(ctx),
        Ok(v) => v,
        Err(e) => return ToolCallResult::error(e),
    };
    // Validate the selected defaults too, before any workspace or index mutation.
    // Keep empty CSV segments: the builder discards them and can wipe a live graph.
    let extensions: Vec<String> = extensions.iter()
        .flat_map(|entry| entry.split(','))
        .map(|entry| entry.trim().to_lowercase())
        .collect();
    if extensions.iter().any(|entry| entry.is_empty()) {
        return ToolCallResult::error(
            "'ext' must not contain empty comma-separated extension segments.".to_string(),
        );
    }
    let supported = crate::definitions::definition_extensions();
    if !extensions.iter().any(|entry| supported.contains(&entry.as_str())) {
        return ToolCallResult::error(format!(
            "'ext' must include at least one compiled bulk-definition parser extension: {}. \
             XML is supported on demand, not by bulk definition reindexing.",
            supported.join(", "),
        ));
    }
    // One normalized configuration for build, save (index.extensions), and reload.
    let ext = extensions.join(",");

    // Determine if workspace is changing
    let previous_dir = current_dir.clone();
    let workspace_changed = !code_xray::path_eq(&dir, &previous_dir);

    // Check if workspace switch is allowed (only blocked in PinnedCli mode)
    if workspace_changed {
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        if ws.mode == WorkspaceBindingMode::PinnedCli {
            return ToolCallResult::error(format!(
                "Server is pinned to --dir {} and cannot switch workspaces. \
                 To rebuild this pinned workspace, omit the `dir` argument; \
                 to index a different workspace, start another server instance or use CLI.",
                previous_dir
            ));
        }
    }

    // Save old state for rollback on error
    let (old_mode, old_status, old_generation) = {
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        (ws.mode, ws.status, ws.generation)
    };
    let completion_needed = workspace_changed || old_status == WorkspaceStatus::Reindexing;

    let expected_generation = {
        let mut ws = ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
        if ws.generation != old_generation || !code_xray::path_eq(&ws.dir, &previous_dir) {
            return superseded_reindex_response();
        }
        if workspace_changed {
            ws.set_dir(dir.clone());
            ws.mode = WorkspaceBindingMode::ManualOverride;
            ws.generation += 1;
            ws.status = WorkspaceStatus::Reindexing;
            info!(dir = %dir, previous = %previous_dir, generation = ws.generation, "Workspace switched via xray_reindex_definitions");
        }
        ws.generation
    };

    // Panic-rollback safety: see `handle_xray_reindex_inner` for rationale.
    let mut switch_panic_guard = WorkspaceSwitchPanicGuard::new(
        ctx,
        previous_dir.clone(),
        old_mode,
        old_status,
        old_generation,
        workspace_changed,
    );
    switch_panic_guard.expected = (dir.clone(), expected_generation);
    // A rebuild prepared off-lock must not replace newer same-root work.
    let rebuild_baseline = if workspace_changed {
        None
    } else {
        match def_index_arc.read() {
            Ok(index) => Some((index.definition_generation, index.freshness.outstanding())),
            Err(error) => return ToolCallResult::error(format!("Failed to read definition index: {error}")),
        }
    };
    #[cfg(test)]
    pause_primary_reindex(&dir);

    info!(dir = %dir, ext = %ext, "Rebuilding definition index");
    let start = Instant::now();

    let new_index = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
        dir: dir.to_string(),
        ext: ext.clone(),
        threads: 0,
        respect_git_exclude: ctx.respect_git_exclude,
    });

    // Save to disk for workspace switches:
    // if save fails the surviving on-disk shard may be stale (rename is
    // not-atomic against a pre-existing target on some filesystems). On failure
    // we MUST keep the freshly-built `new_index` in memory and skip the
    // drop+reload step — otherwise the handler would silently re-publish stale
    // definitions while reporting fresh counts to the caller.
    let save_failed = if rebuild_baseline.is_some() || new_index.freshness_reason().is_some() {
        // Same-root builds must first win the publish fence. A partial build also
        // needs to stay in memory because runtime coverage gaps aren't serialized.
        true
    } else if let Err(e) = crate::definitions::save_definition_index(&new_index, &ctx.index_base) {
        warn!(error = %e, "Failed to save definition index to disk; keeping in-memory index");
        true
    } else {
        false
    };

    let file_count = new_index.files.len();
    let def_count = new_index.definitions.len();
    let call_site_count: usize = new_index.method_calls.values().map(|v| v.len()).sum();
    let code_stats_count = new_index.code_stats.len();

    // Compute index size without allocating (uses bincode::serialized_size)
    let size_mb = bincode::serialized_size(&new_index)
        .map(|size| size as f64 / 1_048_576.0)
        .unwrap_or(0.0);

    // Drop build result and reload from disk for compact memory layout
    // (same pattern as serve.rs startup — eliminates allocator fragmentation).
    // SKIPPED on save failure: see save-failure rationale above.
    let new_index = if save_failed {
        new_index
    } else {
        drop(new_index);
        crate::index::force_mimalloc_collect();
        crate::index::log_memory("reindex: after drop+mi_collect (def)");
        match crate::definitions::load_definition_index(&dir, &ext, &ctx.index_base) {
            Ok(idx) => idx,
            Err(e) => {
                warn!(error = %e, "Failed to reload def index from disk after reindex, rebuilding");
                crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
                    dir: dir.to_string(), ext: ext.clone(), threads: 0,
                    respect_git_exclude: ctx.respect_git_exclude,
                })
            }
        }
    };
    let definition_extensions_changed = def_index_arc.read()
        .map(|idx| idx.extensions != new_index.extensions).unwrap_or(false);
    // Update in-memory cache
    match def_index_arc.write() {
        Ok(mut idx) => {
            let mut ws = ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
            if ws.generation != expected_generation || !code_xray::path_eq(&ws.dir, &dir) {
                switch_panic_guard.dismiss();
                return superseded_reindex_response();
            }
            if let Some((generation, _)) = &rebuild_baseline
                && idx.definition_generation != *generation
            {
                switch_panic_guard.dismiss();
                return ToolCallResult::error("Definition index changed during rebuild; retry xray_reindex_definitions.".to_string());
            }
            if let Some((_, tickets)) = &rebuild_baseline {
                let walk_gaps = new_index.freshness.walk_gaps();
                let unresolved_templates: std::collections::HashSet<_> = new_index.template_owners.iter()
                    .filter(|(key, owners)| !new_index.input_fingerprints.contains_key(*key)
                        || owners.iter().any(|owner| matches!(
                            new_index.angular_components.get(owner),
                            Some(crate::definitions::AngularComponentRecord {
                                template: crate::definitions::AngularTemplateSource::UnavailableExternal { .. },
                                ..
                            })
                        )))
                    .map(|(key, _)| code_xray::path_identity_key(std::path::Path::new(key)))
                    .collect();
                let mut new_index = new_index;
                let unresolved = tickets.keys().filter(|path| {
                    walk_gaps.contains(path) || unresolved_templates.contains(*path)
                }).cloned().collect();
                for (path, input) in &idx.pending_definition_inputs {
                    if walk_gaps.contains(path) || unresolved_templates.contains(path) {
                        new_index.pending_definition_inputs.entry(path.clone()).or_insert(*input);
                    }
                }
                crate::definitions::replace_live_definition_index(&mut idx, new_index);
                idx.freshness.acknowledge(tickets, &unresolved);
            } else {
                crate::definitions::replace_live_definition_index(&mut idx, new_index);
            }
            if ctx.watch_enabled && (completion_needed || definition_extensions_changed) {
                ctx.watcher_generation.fetch_add(1, Ordering::AcqRel);
            }
            if completion_needed { ctx.content_ready.store(false, Ordering::Release); }
            ws.status = WorkspaceStatus::Resolved;
            ctx.def_ready.store(true, Ordering::Release);
            ctx.index_epoch.fetch_add(1, Ordering::AcqRel);
            switch_panic_guard.dismiss();
        }
        Err(e) => {
            // Rollback workspace state to avoid getting stuck in Reindexing
            switch_panic_guard.rollback();
            return ToolCallResult::error(format!("Failed to update in-memory definition index: {}", e));
        }
    }

    if rebuild_baseline.is_some()
        && let Ok(index) = def_index_arc.read()
        && code_xray::path_eq(&index.root, &dir)
        && index.freshness_reason().is_none()
        && let Err(error) = crate::definitions::save_definition_index(&index, &ctx.index_base)
    {
        warn!(%error, "Failed to save published definition index to disk");
    }

    // Force mimalloc to return freed pages (old index) to OS
    crate::index::force_mimalloc_collect();
    crate::index::log_memory("reindex: after replace+mi_collect (def)");

    // ─── Cross-load content index on workspace switch ───
    let content_index_action = complete_workspace_reindex(
        ctx, &dir, expected_generation, completion_needed, false, definition_extensions_changed,
    );

    let elapsed = start.elapsed();

    let mut output = json!({
        "status": "ok",
        "files": file_count,
        "definitions": def_count,
        "callSites": call_site_count,
        "codeStatsEntries": code_stats_count,
        "sizeMb": (size_mb * 10.0).round() / 10.0,
        "rebuildTimeMs": elapsed.as_secs_f64() * 1000.0,
    });
    if workspace_changed {
        output["workspaceChanged"] = json!(true);
        output["previousServerDir"] = json!(previous_dir);
    }
    if let Some(action) = content_index_action {
        output["contentIndexAction"] = json!(action);
    }
    output["serverDir"] = json!(dir);

    ToolCallResult::success(utils::json_to_string(&output))
}

// ─── Tests ──────────────────────────────────────────────────────────
// Tests remain in the original handlers_tests.rs file to avoid
// duplicating ~3000 lines. They use `use super::*` to access
// all re-exported symbols.

#[cfg(test)]
mod handlers_test_utils;

#[cfg(test)]
#[path = "handlers_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "handlers_tests_grep.rs"]
mod tests_grep;

#[cfg(test)]
#[path = "relevance_eval_tests.rs"]
mod relevance_eval_tests;

#[cfg(test)]
#[path = "handlers_tests_line_regex.rs"]
mod tests_line_regex;

#[cfg(test)]
#[path = "handlers_tests_fast.rs"]
mod tests_fast;


#[cfg(test)]
#[path = "handlers_tests_git.rs"]
mod tests_git;

#[cfg(test)]
#[path = "handlers_tests_misc.rs"]
mod tests_misc;

#[cfg(test)]
#[cfg(feature = "lang-csharp")]
#[path = "handlers_tests_csharp.rs"]
mod tests_csharp;

#[cfg(test)]
#[cfg(feature = "lang-csharp")]
#[path = "handlers_tests_csharp_callers.rs"]
mod tests_csharp_callers;

#[cfg(test)]
#[cfg(all(feature = "lang-csharp", feature = "lang-typescript"))]
#[path = "handlers_tests_typescript.rs"]
mod tests_typescript;

#[cfg(test)]
#[cfg(feature = "lang-rust")]
#[path = "handlers_tests_rust.rs"]
mod tests_rust;

#[cfg(test)]
#[path = "handlers_tests_workspace.rs"]
mod tests_workspace;