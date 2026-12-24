//! MCP tool handler for `xray_edit` — reliable file editing with two modes:
//! - Mode A (operations): line-range splice, applied bottom-up to avoid offset cascade
//! - Mode B (edits): text find-replace, literal or regex, with insert after/before support

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use regex::Regex;
use serde_json::{json, Value};

use crate::mcp::protocol::ToolCallResult;
use super::utils::json_to_string;
use super::HandlerContext;

/// Edit mode: either line-range operations (Mode A) or text-match edits (Mode B).
/// Using an enum makes invalid states (both None or both Some) unrepresentable at the type level.
enum EditMode<'a> {
    /// Mode A: line-range splice operations, applied bottom-up.
    Operations(&'a [Value]),
    /// Mode B: text find-replace or insert after/before, applied sequentially.
    Edits(&'a [Value]),
}


#[derive(Clone, Copy)]
struct EditRequestOptions {
    is_regex: bool,
    dry_run: bool,
    expected_line_count: Option<usize>,
    allow_break_hard_links: bool,
    allow_git_internals: bool,
    /// `None` = caller omitted `lineEnding`.
    line_ending: Option<LineEndingRequest>,
}

/// Caller-requested line-ending policy for the written file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LineEndingRequest {
    /// Keep the existing format. Rejected when the file does not exist yet.
    Preserve,
    /// Keep the existing format; for a new file follow the Git working-tree policy.
    Auto,
    Lf,
    Crlf,
}

impl LineEndingRequest {
    fn parse(value: &str) -> Result<Self, String> {
        match value.to_ascii_lowercase().as_str() {
            "preserve" => Ok(Self::Preserve),
            "auto" => Ok(Self::Auto),
            "lf" => Ok(Self::Lf),
            "crlf" => Ok(Self::Crlf),
            _ => Err(format!(
                "Parameter 'lineEnding' must be one of \"preserve\", \"auto\", \"lf\", \"crlf\"; got \"{}\".",
                value
            )),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Preserve => "preserve",
            Self::Auto => "auto",
            Self::Lf => "lf",
            Self::Crlf => "crlf",
        }
    }
}

/// Maximum number of files for multi-file edit (protection against abuse).
const MAX_MULTI_FILE_PATHS: usize = 20;

/// Maximum file size (in bytes) for nearest-match hint computation.
/// Files larger than this skip the hint to avoid performance impact.
const NEAREST_MATCH_MAX_FILE_SIZE: usize = 512_000; // 500 KB

/// Minimum similarity ratio (0.0–1.0) for a nearest match to be reported.
/// Below this threshold the hint is suppressed as unhelpful.
const NEAREST_MATCH_MIN_SIMILARITY: f64 = 0.4;

/// Maximum length of search/match text shown in hint messages.
const NEAREST_MATCH_MAX_DISPLAY_LEN: usize = 150;

/// Maximum number of lines (max of original/modified) at which the unified
/// diff is fully rendered. Beyond this, the diff body is replaced with a
/// short marker; line counts (`lines_added`, `lines_removed`, `new_line_count`)
/// in the response remain authoritative. Bounds the line-Myers DP that runs
/// on every successful edit. See bug #3 in
/// docs/bug-reports/bug-report_xray-unbounded-work-hot-paths_2026-05-03.md.
const UNIFIED_DIFF_MAX_LINES: usize = 2_000;

/// Hard byte cap on the rendered unified diff string. Caps both response
/// payload size and the time spent serializing the diff into JSON. Triggers
/// AFTER `UNIFIED_DIFF_MAX_LINES` is checked, so files within the line cap
/// but with extremely wide lines (one-line minified bundles, etc.) still get
/// a bounded response.
const UNIFIED_DIFF_MAX_BYTES: usize = 256 * 1024; // 256 KB

const UNIFIED_DIFF_MAX_RENDERED_LINES: usize = 200;

const UNIFIED_DIFF_MAX_RENDERED_HUNKS: usize = 16;
const UNIFIED_DIFF_FOOTER_RESERVE_BYTES: usize = 1_024;
const UNIFIED_DIFF_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(100);

const UNIFIED_DIFF_MISSING_NEWLINE_HINT: &str = "\n\\ No newline at end of file\n";


/// Cheap byte-bag prefilter ratio for `find_nearest_match`, expressed in
/// percent and tied to `NEAREST_MATCH_MIN_SIMILARITY` (40 %).
///
/// A window is dropped without running the expensive Myers diff when its
/// byte-bag intersection with `search_text` is strictly below
///
/// ```text
/// (RATIO * (search_text.chars().count() + window.chars().count())) / 200
/// ```
///
/// This is a provable upper bound on `similar::TextDiff::from_chars(...).ratio()`,
/// which is `2 * char_matches / (search.chars().count() + window.chars().count())`.
/// Soundness:
///
/// 1. `from_chars` measures char-level LCS, not byte-level.
/// 2. Each char in the LCS is encoded by its UTF-8 bytes in BOTH strings
///    (1 to 4 bytes per char), so `byte_intersection >= byte_LCS >= char_LCS`.
/// 3. Therefore dropping when `byte_intersection < (RATIO * (a_chars + b_chars)) / 200`
///    implies `char_LCS / ((a_chars + b_chars) / 2) < RATIO/100`, i.e. ratio
///    < `NEAREST_MATCH_MIN_SIMILARITY`.
///
/// History: an earlier draft used `search_text.len() * RATIO / 100`, which
/// was unsafe for short windows fully contained in a long search (caught in
/// review finding #2). The interim per-pair fix used **byte** lengths, which
/// was still unsafe whenever search or window contained non-ASCII chars
/// because byte length over-counts vs. char count (caught in re-review,
/// same bug report). The current formula uses char counts everywhere and
/// has a regression test for both classes of mistake.
const NEAREST_MATCH_PREFILTER_RATIO: usize = 40;

/// Hard budget on cumulative Myers DP cells across one `find_nearest_match`
/// scan. Sized so even a pathological input (multi-thousand-line file plus
/// a multi-KB stale `search`) cannot stall the single-threaded MCP stdio
/// loop for more than a fraction of a second on the slowest measured
/// profile (Windows debug-allocator at ~25M cells/s).
///
/// The cap is on COMPUTED CELLS, not wall-clock — keeps tests deterministic.
/// When exhausted, the scan breaks early and returns whatever `best` was
/// already found (or `None` if nothing crossed the similarity floor).
///
/// History: 2026-05-02 the unbounded scan stalled the server for ~5 minutes
/// on a 137 KB CHANGELOG.md edit with a 14-line stale `search` block; see
/// docs/bug-reports/bug-report_xray-unbounded-work-hot-paths_2026-05-03.md.
const NEAREST_MATCH_WORK_BUDGET: usize = 10_000_000;

/// Minimum similarity ratio for emitting a byte-level diff hint alongside the
/// `Nearest match` line. Was 0.99, but multi-line whitespace / blank-line drift
/// drops similarity to ~0.85–0.95 — right when the byte hint is most needed
/// (after Step 2/3 silent retries were removed).
const NEAREST_MATCH_BYTE_DIFF_THRESHOLD: f32 = 0.80;

/// Minimum `replace`-text length for [`swap_or_already_applied_hint`] to fire.
/// Below this, the substring is too short to be a meaningful swap signal and
/// would trivially match in any non-trivial file (e.g. `"x"`, `"//"`, `";"`)
/// drowning out the legitimate "Text not found" diagnostic.
const MIN_REPLACE_LEN_FOR_SWAP_HINT: usize = 8;

/// Handle `xray_edit` tool call.
pub(crate) fn handle_xray_edit(ctx: &HandlerContext, args: &Value) -> ToolCallResult {
    // ── Reject unknown top-level parameters ──
    // Without this guard, common mis-spellings (`files`, `batch`, `targets`)
    // are silently dropped and the caller is left wondering why their batch
    // was treated as a single-file edit. Surface the typo with a concrete hint
    // pointing at `path` (single file) or `paths` (batch — same edits to all).
    if let Some(obj) = args.as_object()
        && let Some(unknown_msg) = check_unknown_top_level_params(obj)
    {
        return ToolCallResult::error(unknown_msg);
    }

    // ── Reject wrong-type values for canonical top-level params ──
    // Caller passing the right key with the wrong JSON type (e.g. `path: 123`,
    // `regex: "true"`) would otherwise silently fall through to None / default
    // and surface a misleading downstream error. Run AFTER the unknown-key
    // check so a typo'd key gets the alias hint, not a generic type error.
    if let Some(obj) = args.as_object()
        && let Some(type_msg) = check_top_level_param_types(obj)
    {
        return ToolCallResult::error(type_msg);
    }



    // ── Parse path/paths ──
    let single_path = args.get("path").and_then(|v| v.as_str());
    let multi_paths = args.get("paths").and_then(|v| v.as_array());

    // Validate: path XOR paths
    match (single_path, multi_paths) {
        (Some(_), Some(_)) => {
            return ToolCallResult::error(
                "Specify 'path' (single file) or 'paths' (multiple files), not both.".to_string(),
            );
        }
        (None, None) => {
            return ToolCallResult::error(
                missing_path_error_message(args),
            );
        }
        _ => {}
    }

    // ── Parse common arguments ──
    let operations = args.get("operations").and_then(|v| v.as_array());
    let edits = args.get("edits").and_then(|v| v.as_array());
    let is_regex = args.get("regex").and_then(|v| v.as_bool()).unwrap_or(false);
    let dry_run = args.get("dryRun").and_then(|v| v.as_bool()).unwrap_or(false);
    let expected_line_count = args.get("expectedLineCount").and_then(|v| v.as_u64()).map(|v| v as usize);
    let expected_hash = match args.get("expectedHash").and_then(Value::as_str) {
        Some(value) => match normalize_source_hash(value) {
            Ok(hash) => Some(hash),
            Err(error) => return ToolCallResult::error(error),
        },
        None => None,
    };
    if expected_hash.is_some() && multi_paths.is_some() {
        return ToolCallResult::error(
            "Parameter 'expectedHash' is only supported with 'path'; multi-file edits use automatic per-file source checks."
                .to_string(),
        );
    }
    let allow_break_hard_links = args.get("allowBreakHardLinks")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let allow_git_internals = args.get("allowGitInternals")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let line_ending = match args.get("lineEnding").and_then(Value::as_str) {
        Some(value) => match LineEndingRequest::parse(value) {
            Ok(parsed) => Some(parsed),
            Err(error) => return ToolCallResult::error(error),
        },
        None => None,
    };

    // ── Validate mode and construct EditMode ──
    let mode = match (operations, edits) {
        (None, None) => {
            return ToolCallResult::error(
                "Specify 'operations' (line-range) or 'edits' (text-match), not neither.".to_string(),
            );
        }
        (Some(_), Some(_)) => {
            return ToolCallResult::error(
                "Specify 'operations' or 'edits', not both.".to_string(),
            );
        }
        (Some(ops), None) => EditMode::Operations(ops),
        (None, Some(eds)) => EditMode::Edits(eds),
    };

    let options = EditRequestOptions {
        is_regex,
        dry_run,
        expected_line_count,
        allow_break_hard_links,
        allow_git_internals,
        line_ending,
    };

    // ── Dispatch single vs multi-file ──
    if let Some(paths_array) = multi_paths {
        handle_multi_file_edit(
            ctx,
            paths_array,
            &mode,
            options,
        )
    } else {
        let path_str = single_path.unwrap(); // validated above
        handle_single_file_edit(
            ctx,
            path_str,
            &mode,
            options,
            expected_hash.as_deref(),
        )
    }
}

/// Set of all top-level parameters accepted by `xray_edit`. Used by
/// `check_unknown_top_level_params` to flag typos / made-up wrappers
/// (`files`, `batch`, `targets`, …) that would otherwise be silently dropped.
const KNOWN_EDIT_PARAMS: &[&str] = &[
    "path",
    "paths",
    "operations",
    "edits",
    "regex",
    "dryRun",
    "expectedLineCount",
    "allowBreakHardLinks",
    "allowGitInternals",
    "expectedHash",
    "lineEnding",
];

/// Per-edit fields accepted inside `edits[]` / `operations[]` (used both for
/// the "did you mean" hint when `path` is missing and for unknown-field
/// rejection inside `parse_text_edits`).
const KNOWN_EDIT_OBJECT_FIELDS: &[&str] = &[
    "search",
    "replace",
    "occurrence",
    "insertAfter",
    "insertBefore",
    "content",
    "startLine",
    "endLine",
    "expectedContext",
    "expectedMatchCount",
    "skipIfNotFound",
];

/// Common alias names callers reach for inside `edits[]` items (carried over
/// from Anthropic's text-editor tool, the VS Code `replace_string_in_file`
/// tool, sed-style "find/with", or just intuitive naming). Each entry maps
/// `(alias, canonical)`. Phase 1 (2026-04-27) flipped the contract: aliases
/// are now silently rewritten to canonical names by
/// [`normalize_edit_field_aliases`] before validation, eliminating the
/// round-trip cost of cross-tool muscle-memory misfires. A conflict
/// (BOTH alias AND canonical present in the same edit object) is still
/// rejected so user data is never silently dropped.
const EDIT_FIELD_SYNONYMS: &[(&str, &str)] = &[
    // search
    ("oldText", "search"),
    ("old_str", "search"),
    ("oldString", "search"),
    ("old", "search"),
    ("find", "search"),
    ("pattern", "search"),
    ("searchText", "search"),
    ("from", "search"),
    // replace
    ("newText", "replace"),
    ("new_str", "replace"),
    ("newString", "replace"),
    ("new", "replace"),
    ("with", "replace"),
    ("replaceWith", "replace"),
    ("replaceText", "replace"),
    ("to", "replace"),
    ("replacement", "replace"),
    // insertAfter / insertBefore
    ("after", "insertAfter"),
    ("insert_after", "insertAfter"),
    ("before", "insertBefore"),
    ("insert_before", "insertBefore"),
    // content
    ("text", "content"),
    ("value", "content"),
    ("body", "content"),
    // misc
    ("expected_context", "expectedContext"),
    ("context", "expectedContext"),
    ("expected_match_count", "expectedMatchCount"),
    ("skip_if_not_found", "skipIfNotFound"),
    ("optional", "skipIfNotFound"),
    ("nth", "occurrence"),
    ("index", "occurrence"),
];

/// Inline form-menu used in `edits[]` item error messages. Kept short — the
/// caller already has the JSON they sent in their context, so the goal is to
/// remind them which canonical fields exist, not to teach the full schema.
const EDIT_FORM_MENU: &str = "Each edit item must use ONE of three forms: \
    (a) {\"search\": \"old\", \"replace\": \"new\"} — text replacement; \
    (b) {\"insertAfter\": \"anchor\", \"content\": \"...\"} — insert after anchor; \
    (c) {\"insertBefore\": \"anchor\", \"content\": \"...\"} — insert before anchor. \
    Optional fields: occurrence, expectedContext, expectedMatchCount, skipIfNotFound. \
    For Mode A (line-range) use the top-level 'operations' parameter instead.";

/// Canonical examples block, prefixed for inline appending into error messages.
/// Defined in `tips.rs` as the single source of truth so error hints emitted by
/// `xray_edit` and the per-tool `xray_help tool="xray_edit"` payload cannot drift apart.
use crate::tips::{CANONICAL_MODE_A_EXAMPLE, CANONICAL_MODE_B_EXAMPLE};

/// Common invented top-level wrappers callers reach for from other code-mod
/// tool families (Anthropic text-editor `files`/`changes`, sed-style `patches`,
/// diff-tools `hunks`/`diff`, generic `batch`/`targets`). Listed here so the
/// rejection hint can call them out by name and steer the caller to `path` /
/// `paths` instead of producing a generic "unknown parameter" message.
const INVENTED_TOP_LEVEL_WRAPPERS: &[&str] =
    &["files", "batch", "targets", "changes", "hunks", "patches", "diff"];

/// Append both canonical examples to an error message. Single source of truth
/// — `tips::tool_help("xray_edit")` consumes the same constants so the help
/// payload and the error hints cannot drift apart.
fn canonical_examples_block() -> String {
    format!(
        " Canonical examples — Mode A (line-range): {} | Mode B (text-match): {}",
        CANONICAL_MODE_A_EXAMPLE, CANONICAL_MODE_B_EXAMPLE
    )
}

/// Look up a synonym in `EDIT_FIELD_SYNONYMS`. Case-sensitive on purpose —
/// callers consistently use a single casing per attempt and we want to tell
/// them the exact canonical name.
fn lookup_edit_field_synonym(key: &str) -> Option<&'static str> {
    EDIT_FIELD_SYNONYMS
        .iter()
        .find(|(alias, _)| *alias == key)
        .map(|(_, canonical)| *canonical)
}

/// Silently rewrite alias keys (e.g. `oldText`, `find`, `with`) to their
/// canonical names (`search`, `replace`, …) before validation. This turns
/// the most common cross-tool muscle-memory misfires into successful edits
/// instead of one-round-trip rejections, while a conflict (BOTH alias AND
/// canonical present in the same edit object) is still surfaced as an error
/// so the caller does not silently lose one of the two values.
fn normalize_edit_field_aliases(
    obj: &mut serde_json::Map<String, Value>,
    edit_index: usize,
) -> Result<(), String> {
    // Collect alias keys first to avoid mutating the map while iterating.
    let aliases: Vec<(String, &'static str)> = obj
        .keys()
        .filter_map(|k| lookup_edit_field_synonym(k.as_str()).map(|c| (k.clone(), c)))
        .collect();
    for (alias, canonical) in aliases {
        if obj.contains_key(canonical) {
            return Err(format!(
                "edits[{}]: both alias '{}' and canonical '{}' are present. \
                 Use only '{}'.",
                edit_index, alias, canonical, canonical
            ));
        }
        if let Some(value) = obj.remove(&alias) {
            obj.insert(canonical.to_string(), value);
        }
    }
    Ok(())
}


/// Validate the keys of a single `edits[]` item. Returns `Some(error)` when
/// any unknown / aliased / mis-typed field is present, `None` when every key
/// is recognised. This runs BEFORE per-mode validation so that the caller
/// gets a synonym/typo hint instead of the misleading "missing 'search'"
/// message that the search/replace fall-through used to produce.
///
/// Mode-A line-range fields (`startLine`/`endLine`) are not valid here
/// (`edits[]` is Mode B only), so they are reported with a hint to switch to
/// the `operations` parameter.
fn check_unknown_edit_object_fields(
    obj: &serde_json::Map<String, Value>,
    i: usize,
) -> Option<String> {
    // Fields that ARE valid inside an `edits[]` item (Mode B). Excludes the
    // Mode-A-only line-range fields.
    const VALID_EDITS_ITEM_FIELDS: &[&str] = &[
        "search",
        "replace",
        "occurrence",
        "insertAfter",
        "insertBefore",
        "content",
        "expectedContext",
        "expectedMatchCount",
        "skipIfNotFound",
    ];

    for key in obj.keys() {
        if VALID_EDITS_ITEM_FIELDS.contains(&key.as_str()) {
            continue;
        }
        // Note: alias keys (oldText/find/with/pattern/…) are silently rewritten
        // to canonical names by `normalize_edit_field_aliases` BEFORE this
        // function runs, so we only see them here if normalization was bypassed
        // (which currently never happens). The alias → hint branch was removed
        // as dead code in Phase 1 (2026-04-27).
        // Mode-A line-range fields used inside edits[] — wrong nesting level.
        if key == "startLine" || key == "endLine" {
            return Some(format!(
                "edits[{i}]: '{key}' is a Mode A (line-range) field and is not valid \
                 inside 'edits[]' (Mode B is text-match only). For line-range edits, \
                 use the top-level 'operations' parameter: \
                 {{\"path\": \"...\", \"operations\": [{{\"startLine\": 5, \"endLine\": 5, \"content\": \"...\"}}]}}.",
                i = i, key = key
            ));
        }
        // Generic typo → did_you_mean against the canonical field set.
        let suggestion = did_you_mean(key, VALID_EDITS_ITEM_FIELDS);
        let mut msg = format!("edits[{}]: unknown field '{}'.", i, key);
        if let Some(s) = suggestion {
            msg.push_str(&format!(" Did you mean '{}'?", s));
        }
        msg.push(' ');
        msg.push_str(EDIT_FORM_MENU);
        return Some(msg);
    }
    None
}

/// Build the error message for an `edits[]` item that contains no canonical
/// field at all (after `check_unknown_edit_object_fields` has cleared all
/// keys — i.e. the item is empty `{}` or contains only meta-fields like
/// `occurrence`/`expectedContext`/`skipIfNotFound`).
fn missing_edit_form_error_message(edit: &Value, i: usize) -> String {
    let keys: Vec<String> = edit
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    let got = if keys.is_empty() {
        "{} (empty object)".to_string()
    } else {
        format!("keys [{}]", keys.join(", "))
    };
    format!(
        "edits[{i}]: edit item is missing a primary action field (search/insertAfter/insertBefore). \
         Got {got}. {menu}",
        i = i, got = got, menu = EDIT_FORM_MENU
    )
}

/// Detect unknown top-level parameters and return an actionable error message,
/// or `None` if every key is recognised. Suggests the most-likely correct key
/// via `did_you_mean`, with a special case for the common `files: [...]`
/// wrapper invented by callers expecting per-file operations.
///
/// Every rejection path appends `canonical_examples_block()` so the very first
/// failed attempt teaches the schema (Mode A + Mode B) without forcing a
/// follow-up `xray_help` round-trip.
fn check_unknown_top_level_params(obj: &serde_json::Map<String, Value>) -> Option<String> {
    for key in obj.keys() {
        if KNOWN_EDIT_PARAMS.contains(&key.as_str()) {
            continue;
        }
        // Special case: `files` is the most common invented wrapper. Callers
        // expecting per-file `operations` (different ops per file) reach for
        // this shape because their mental model differs from `paths` (which
        // applies the SAME operations to every file). Surface the mismatch
        // explicitly so the caller does not waste turns probing variants.
        if key == "files" {
            let mut msg = String::from(
                "Unknown parameter 'files'. xray_edit does NOT take a per-file batch wrapper. \
                 Use 'paths' (array of file paths — the SAME 'edits'/'operations' are applied to ALL files) \
                 or call xray_edit once per file. Example batch: \
                 { \"paths\": [\"a.ts\", \"b.ts\"], \"edits\": [{\"search\": \"foo\", \"replace\": \"bar\"}] }.",
            );
            msg.push_str(&canonical_examples_block());
            return Some(msg);
        }
        // Other invented wrappers from sibling tool families. Same pattern:
        // call them out by name, steer to path/paths.
        if INVENTED_TOP_LEVEL_WRAPPERS.contains(&key.as_str()) {
            let mut msg = format!(
                "Unknown parameter '{}'. xray_edit does NOT use this wrapper — \
                 it is invented by other code-mod tool families. \
                 Use 'path' (single file) or 'paths' (array, same edits applied to all). \
                 Allowed top-level parameters: {}.",
                key,
                KNOWN_EDIT_PARAMS.join(", ")
            );
            msg.push_str(&canonical_examples_block());
            return Some(msg);
        }
        let suggestion = did_you_mean(key, KNOWN_EDIT_PARAMS);
        let mut msg = format!("Unknown parameter '{}'.", key);
        if let Some(s) = suggestion {
            msg.push_str(&format!(" Did you mean '{}'?", s));
        }
        msg.push_str(&format!(
            " Allowed top-level parameters: {}.",
            KNOWN_EDIT_PARAMS.join(", ")
        ));
        msg.push_str(&canonical_examples_block());
        return Some(msg);
    }
    None
}

/// Validate the JSON type of every recognised top-level parameter. Without
/// this gate, callers passing the right key with the wrong type — e.g.
/// `path: 123`, `regex: "true"`, `paths: "a.ts"`, `expectedLineCount: "10"` —
/// silently fall into `.and_then(|v| v.as_str())` / `.as_bool()` / `.as_u64()`
/// branches that drop to None or default-false and produce misleading
/// downstream errors ("missing path", "regex disabled", count mismatch).
fn check_top_level_param_types(obj: &serde_json::Map<String, Value>) -> Option<String> {
    fn err(key: &str, expected: &str, actual: &Value) -> String {
        format!(
            "Parameter '{}' must be {}, got {}.",
            key,
            expected,
            json_type_name(actual)
        )
    }

    if let Some(v) = obj.get("path")
        && !v.is_string()
    {
        return Some(err("path", "a string", v));
    }
    if let Some(v) = obj.get("paths") {
        match v {
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    if !item.is_string() {
                        return Some(format!(
                            "Parameter 'paths[{}]' must be a string, got {}.",
                            i,
                            json_type_name(item)
                        ));
                    }
                }
            }
            other => return Some(err("paths", "an array of strings", other)),
        }
    }
    if let Some(v) = obj.get("operations")
        && !v.is_array()
    {
        return Some(err("operations", "an array", v));
    }
    if let Some(v) = obj.get("edits")
        && !v.is_array()
    {
        return Some(err("edits", "an array", v));
    }
    if let Some(v) = obj.get("regex")
        && !v.is_boolean()
    {
        return Some(err("regex", "a boolean (true/false)", v));
    }
    if let Some(v) = obj.get("dryRun")
        && !v.is_boolean()
    {
        return Some(err("dryRun", "a boolean (true/false)", v));
    }
    if let Some(v) = obj.get("allowBreakHardLinks")
        && !v.is_boolean()
    {
        return Some(err("allowBreakHardLinks", "a boolean (true/false)", v));
    }
    if let Some(v) = obj.get("allowGitInternals")
        && !v.is_boolean()
    {
        return Some(err("allowGitInternals", "a boolean (true/false)", v));
    }
    if let Some(v) = obj.get("expectedHash")
        && !v.is_string()
    {
        return Some(err("expectedHash", "a string", v));
    }
    if let Some(v) = obj.get("expectedLineCount")
        && v.as_u64().is_none()
    {
        return Some(err("expectedLineCount", "a non-negative integer", v));
    }
    if let Some(v) = obj.get("lineEnding")
        && !v.is_string()
    {
        return Some(err("lineEnding", "a string", v));
    }
    None
}

/// Construct the "missing required parameter" error for the no-`path`/no-`paths` case,
/// with a concrete example for both single-file and batch forms. If a `path`
/// field appears inside an `edits[]` / `operations[]` object, surface that as
/// a structural hint (caller put `path` at the wrong nesting level).
fn missing_path_error_message(args: &Value) -> String {

    // Detect path-nested-inside-edit-object as a structural hint.
    let nested_hint = args.get("edits")
        .or_else(|| args.get("operations"))
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().find(|item| {
            item.as_object().is_some_and(|o| o.contains_key("path"))
                && item.as_object().is_some_and(|o| {
                    o.keys().any(|k| KNOWN_EDIT_OBJECT_FIELDS.contains(&k.as_str()))
                })
        }))
        .map(|_| {
            " Note: 'path' must be a top-level parameter, not nested inside an 'edits' or 'operations' item."
        })
        .unwrap_or("");

    format!(
        "Missing required parameter: 'path' (single file) or 'paths' (array of files).{} \
         Single: {{ \"path\": \"a.ts\", \"edits\": [...] }}. \
         Batch (same edits to all files): {{ \"paths\": [\"a.ts\", \"b.ts\"], \"edits\": [...] }}.",
        nested_hint
    )
}

/// Levenshtein-style "did you mean" — returns the closest candidate within
/// edit distance 2, or None if no candidate is close enough.
fn did_you_mean<'a>(input: &str, candidates: &'a [&'a str]) -> Option<&'a str> {
    let input_lower = input.to_ascii_lowercase();
    let mut best: Option<(&str, usize)> = None;
    for cand in candidates {
        let dist = levenshtein(&input_lower, &cand.to_ascii_lowercase());
        if dist <= 2 && best.is_none_or(|(_, d)| dist < d) {
            best = Some((cand, dist));
        }
    }
    best.map(|(c, _)| c)
}

/// Standard iterative Levenshtein distance. Small inputs (parameter names),
/// so the O(n*m) table is negligible.
fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let (m, n) = (a_chars.len(), b_chars.len());
    if m == 0 { return n; }
    if n == 0 { return m; }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr: Vec<usize> = vec![0; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = if a_chars[i - 1] == b_chars[j - 1] { 0 } else { 1 };
            curr[j] = (curr[j - 1] + 1)
                .min(prev[j] + 1)
                .min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

/// Detail about a single skipped edit (when `skipIfNotFound=true`).
struct SkippedEditDetail {
    /// 0-based index of the edit in the edits array.
    edit_index: usize,
    /// The search/anchor text that was not found (truncated for display).
    search_text: String,
    /// Human-readable reason why the edit was skipped.
    reason: String,
}

/// Result of editing a single file's content (in-memory, before writing).
struct EditResult {
    modified_content: String,
    applied: usize,
    total_replacements: usize,
    /// Per-edit replacement counts in input order. For Mode A line ops each
    /// successful op contributes 1; for Mode B literal/regex/insert each
    /// successful edit contributes its replacement count (0 for skipped).
    /// AC-5 (2026-04-27): always populated so callers can detect single-edit
    /// over-matches inside a multi-edit batch without re-running.
    per_edit_match_counts: Vec<usize>,
    skipped_details: Vec<SkippedEditDetail>,
    warnings: Vec<String>,
    diff: String,
    lines_added: i64,
    lines_removed: i64,
    new_line_count: usize,
    /// Post-write structural sanity warnings about asymmetric brace deltas.
    /// One entry per disagreeing pair class (`{}`, `()`, `[]`). Empty in the
    /// common case. See `brace_balance_warnings` for the heuristic.
    brace_balance_warnings: Vec<String>,
}

fn hash_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn normalize_source_hash(value: &str) -> Result<String, String> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err("Parameter 'expectedHash' must use the format 'sha256:<64 hex chars>'.".to_string());
    };
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Parameter 'expectedHash' must use the format 'sha256:<64 hex chars>'.".to_string());
    }
    Ok(format!("sha256:{}", hex.to_ascii_lowercase()))
}

fn content_bytes(content: &str, line_ending: &str, utf8_bom: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    if utf8_bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    if line_ending == "\r\n" {
        bytes.extend_from_slice(content.replace('\n', "\r\n").as_bytes());
    } else {
        bytes.extend_from_slice(content.as_bytes());
    }
    bytes
}

/// Public name of an on-disk line ending.
fn eol_name(line_ending: &str) -> &'static str {
    if line_ending == "\r\n" { "CRLF" } else { "LF" }
}

/// Reject a NUL byte in text the request asks to write. xray_edit refuses to
/// READ a binary file, so it must not introduce one; a NUL would also flip
/// Git's `text=auto` detection to binary and invalidate the format `auto`
/// resolved. Only request-supplied text is checked — bytes already present in
/// the file are left alone, so no previously-accepted edit starts failing.
fn reject_nul_in_written_text(value: &str, label: &str) -> Result<(), String> {
    match value.find('\0') {
        Some(offset) => Err(format!(
            "{} contains a NUL byte at offset {}; xray_edit writes text files only.",
            label, offset
        )),
        None => Ok(()),
    }
}

/// Emit the line-ending decision. `lineEnding` stays as an alias of
/// `resultLineEnding` for clients that already read it. `bytes_changed` keeps
/// the report byte-truthful: a file with no line terminators is byte-identical
/// under either format, so nothing is ever converted.
fn apply_line_ending_fields(
    response: &mut Value,
    target: &PreparedEditTarget,
    requested: Option<LineEndingRequest>,
    bytes_changed: bool,
) {
    let result = eol_name(target.line_ending);
    let original = target.original_line_ending.map(eol_name);
    let requested_name = match requested {
        Some(value) => value.as_str(),
        None if target.file_existed => "preserve",
        None => "auto",
    };
    response["lineEnding"] = json!(result);
    response["requestedLineEnding"] = json!(requested_name);
    response["originalLineEnding"] = json!(original);
    response["resultLineEnding"] = json!(result);
    response["lineEndingDecisionSource"] = json!(target.line_ending_source);
    response["lineEndingChanged"] =
        json!(bytes_changed && original.is_some_and(|o| o != result));
}

/// Diff placeholder when the only byte-level change is the line ending —
/// a unified diff over LF-normalized text would render as empty.
fn line_ending_only_diff(target: &PreparedEditTarget, bytes_changed: bool) -> Option<String> {
    let original = target.original_line_ending?;
    if !bytes_changed || original == target.line_ending {
        return None;
    }
    Some(format!(
        "(line endings: {} -> {})",
        eol_name(original),
        eol_name(target.line_ending)
    ))
}

/// Apply the caller's `lineEnding` request and record how it was decided.
/// Runs after mixed-EOL rejection and after `normalized_content` was derived
/// from the format actually on disk, so normalization cannot be corrupted.
fn resolve_line_ending_request(
    target: &mut PreparedEditTarget,
    requested: Option<LineEndingRequest>,
    path_str: &str,
) -> Result<(), String> {
    match requested {
        Some(LineEndingRequest::Lf) => {
            target.line_ending = "\n";
            target.line_ending_source = "explicit";
        }
        Some(LineEndingRequest::Crlf) => {
            target.line_ending = "\r\n";
            target.line_ending_source = "explicit";
        }
        Some(LineEndingRequest::Preserve) => {
            if !target.file_existed {
                return Err(format!(
                    "Parameter 'lineEnding' is \"preserve\", but '{}' does not exist yet — there is no format to preserve. Use \"auto\", \"lf\" or \"crlf\".",
                    path_str
                ));
            }
            target.line_ending_source = "preserve";
        }
        // An existing file already carries the format to keep, so `auto` only
        // has work to do when the file is being created.
        Some(LineEndingRequest::Auto) if target.file_existed => {
            target.line_ending_source = "preserve";
        }
        None if target.file_existed => {
            target.line_ending_source = "default-preserve";
        }
        Some(LineEndingRequest::Auto) | None => apply_worktree_line_ending(target),
    }
    Ok(())
}

/// New file with no explicit format: follow the line ending Git would put in
/// the working tree, so the result survives `git add` under `core.safecrlf`.
/// Falls back to LF whenever Git has no opinion — which is also the behavior
/// outside a worktree and on machines without Git.
fn apply_worktree_line_ending(target: &mut PreparedEditTarget) {
    match crate::git::worktree_line_ending(&target.write_path) {
        Some((eol, source)) => {
            target.line_ending = match eol {
                crate::git::WorktreeEol::Crlf => "\r\n",
                crate::git::WorktreeEol::Lf => "\n",
            };
            target.line_ending_source = match source {
                crate::git::EolSource::GitattributesEol => "gitattributes-eol",
                crate::git::EolSource::WorktreePolicy => "git-worktree-policy",
            };
        }
        None => {
            target.line_ending = "\n";
            target.line_ending_source = "fallback-lf";
        }
    }
}

// Test-only injection point for simulating a filesystem mutation between the initial
// snapshot and write validation. The hook is thread-local, one-shot, and guard-cleaned.
#[cfg(test)]
std::thread_local! {
    static BEFORE_WRITE_VALIDATION_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}

#[cfg(test)]
struct BeforeWriteValidationHookGuard;

#[cfg(test)]
impl Drop for BeforeWriteValidationHookGuard {
    fn drop(&mut self) {
        BEFORE_WRITE_VALIDATION_HOOK.with(|slot| {
            slot.borrow_mut().take();
        });
    }
}

#[cfg(test)]
fn set_before_write_validation_hook(
    hook: impl FnOnce() + 'static,
) -> BeforeWriteValidationHookGuard {
    BEFORE_WRITE_VALIDATION_HOOK.with(|slot| {
        assert!(slot.replace(Some(Box::new(hook))).is_none());
    });
    BeforeWriteValidationHookGuard
}

#[cfg(test)]
fn run_before_write_validation_hook() {
    let hook = BEFORE_WRITE_VALIDATION_HOOK.with(|slot| slot.borrow_mut().take());
    if let Some(hook) = hook {
        hook();
    }
}

#[derive(Debug)]
struct FileMetadataSnapshot {
    #[cfg(unix)]
    permissions: std::fs::Permissions,
    #[cfg(windows)]
    file_attributes: u32,
    #[cfg(not(any(unix, windows)))]
    unsupported: (),
}

#[cfg(windows)]
const WINDOWS_PRESERVED_ATTRIBUTES: u32 =
    windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_READONLY
        | windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN
        | windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_SYSTEM
        | windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ARCHIVE
        | windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;

#[cfg(windows)]
fn windows_path(path: &Path) -> Result<Vec<u16>, String> {
    use std::os::windows::ffi::OsStrExt;

    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::path::absolute(path).map_err(|error| {
            format!(
                "cannot make Windows path absolute for '{}': {}",
                path.display(),
                error
            )
        })?
    };
    let normalized = lexical_normalize(&absolute);
    let mut wide: Vec<u16> = normalized
        .as_os_str()
        .encode_wide()
        .map(|unit| if unit == b'/' as u16 { b'\\' as u16 } else { unit })
        .collect();
    if wide.contains(&0) {
        return Err("Windows path contains an interior NUL character".to_string());
    }

    let backslash = b'\\' as u16;
    let question = b'?' as u16;
    let dot = b'.' as u16;
    let has_verbatim_or_device_prefix = wide.len() >= 4
        && wide[0] == backslash
        && wide[1] == backslash
        && matches!(wide[2], unit if unit == question || unit == dot)
        && wide[3] == backslash;

    if !has_verbatim_or_device_prefix {
        if wide.len() >= 2 && wide[0] == backslash && wide[1] == backslash {
            let mut verbatim_unc: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
            verbatim_unc.extend_from_slice(&wide[2..]);
            wide = verbatim_unc;
        } else {
            let mut verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
            verbatim.extend(wide);
            wide = verbatim;
        }
    }

    wide.push(0);
    Ok(wide)
}


#[cfg(windows)]
fn get_windows_file_attributes(path: &Path) -> Result<u32, String> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW,
        INVALID_FILE_ATTRIBUTES,
    };
    let path_wide = windows_path(path)?;
    // SAFETY: `path_wide` is a NUL-terminated UTF-16 buffer valid for the call.
    let attributes = unsafe { GetFileAttributesW(path_wide.as_ptr()) };
    if attributes == INVALID_FILE_ATTRIBUTES {
        return Err(format!(
            "cannot read Windows file attributes for '{}': {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(attributes)
}

#[cfg(windows)]
fn set_windows_file_attributes(path: &Path, attributes: u32) -> Result<(), String> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_NORMAL,
        SetFileAttributesW,
    };
    let path_wide = windows_path(path)?;
    let attributes = if attributes == 0 { FILE_ATTRIBUTE_NORMAL } else { attributes };
    // SAFETY: `path_wide` is a NUL-terminated UTF-16 buffer valid for the call.
    if unsafe { SetFileAttributesW(path_wide.as_ptr(), attributes) } == 0 {
        return Err(format!(
            "cannot set Windows file attributes for '{}': {}",
            path.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

impl FileMetadataSnapshot {
    fn capture(path: &Path, metadata: &std::fs::Metadata) -> Result<Self, String> {
        #[cfg(unix)]
        {
            let _ = path;
            Ok(Self { permissions: metadata.permissions() })
        }
        #[cfg(windows)]
        {
            let _ = metadata;
            Ok(Self {
                file_attributes: get_windows_file_attributes(path)?
                    & WINDOWS_PRESERVED_ATTRIBUTES,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (path, metadata);
            Ok(Self { unsupported: () })
        }
    }

    fn apply_to_staged_file(&self, path: &Path) -> Result<(), String> {
        #[cfg(unix)]
        {
            std::fs::set_permissions(path, self.permissions.clone()).map_err(|error| {
                format!("cannot preserve permissions for '{}': {}", path.display(), error)
            })
        }
        #[cfg(windows)]
        {
            #[cfg(test)]
            tests::check_edit_fault(path, tests::EditFault::Metadata)?;
            set_windows_file_attributes(path, self.file_attributes)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (self.unsupported, path);
            Ok(())
        }
    }

    fn matches_current(
        &self,
        path: &Path,
        metadata: &std::fs::Metadata,
    ) -> Result<bool, String> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = path;
            Ok(self.permissions.mode() == metadata.permissions().mode())
        }
        #[cfg(windows)]
        {
            let _ = metadata;
            Ok(
                self.file_attributes
                    == get_windows_file_attributes(path)? & WINDOWS_PRESERVED_ATTRIBUTES,
            )
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (self.unsupported, path, metadata);
            Ok(true)
        }
    }


    fn prepare_destination_for_replace(&self, path: &Path) -> Result<bool, String> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_READONLY;
            if self.file_attributes & FILE_ATTRIBUTE_READONLY == 0 {
                return Ok(false);
            }
            let attributes = get_windows_file_attributes(path)?;
            set_windows_file_attributes(path, attributes & !FILE_ATTRIBUTE_READONLY)?;
            Ok(true)
        }
        #[cfg(not(windows))]
        {
            let _ = (self, path);
            Ok(false)
        }
    }
}


#[derive(Debug)]
struct PreparedEditTarget {
    logical_path: PathBuf,
    write_path: PathBuf,
    normalized_content: String,
    source_bytes: Vec<u8>,
    utf8_bom: bool,
    line_ending: &'static str,
    /// Format detected on disk before any caller override. `None` for a new file
    /// and for an existing file with no line terminators.
    original_line_ending: Option<&'static str>,
    /// How `line_ending` was decided; echoed as `lineEndingDecisionSource`.
    line_ending_source: &'static str,
    file_existed: bool,
    symlink_followed: bool,
    hard_link_count: u64,
    physical_key: String,
    metadata: Option<FileMetadataSnapshot>,
    source_hash: Option<String>,
}

impl PreparedEditTarget {
    fn hard_link_broken(&self) -> bool {
        self.file_existed && self.hard_link_count > 1
    }
}

#[cfg(unix)]
fn target_identity(
    path: &Path,
    metadata: &std::fs::Metadata,
) -> Result<(u64, String), String> {
    use std::os::unix::fs::MetadataExt;
    let _ = path;
    Ok((metadata.nlink(), format!("unix:{}:{}", metadata.dev(), metadata.ino())))
}

#[cfg(windows)]
fn windows_file_identity(file: &std::fs::File) -> Result<(u64, String), String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION,
        GetFileInformationByHandle,
    };

    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
    // SAFETY: `file` owns a valid handle and `info` is writable for the call.
    let succeeded = unsafe {
        GetFileInformationByHandle(file.as_raw_handle() as _, info.as_mut_ptr())
    };
    if succeeded == 0 {
        return Err(format!(
            "cannot read target identity: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: Win32 initialized `info` because the call succeeded.
    let info = unsafe { info.assume_init() };
    let file_index = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
    Ok((
        info.nNumberOfLinks as u64,
        format!("windows:{}:{}", info.dwVolumeSerialNumber, file_index),
    ))
}


#[cfg(windows)]
fn target_identity(
    path: &Path,
    _metadata: &std::fs::Metadata,
) -> Result<(u64, String), String> {
    let file = std::fs::File::open(path)
        .map_err(|error| format!("cannot open target for identity check: {}", error))?;
    windows_file_identity(&file)
}

#[cfg(not(any(unix, windows)))]
fn target_identity(
    path: &Path,
    _metadata: &std::fs::Metadata,
) -> Result<(u64, String), String> {
    // Unsupported targets cannot detect hard-link identity.
    Ok((1, format!("path:{}", crate::clean_path(&path.to_string_lossy()))))
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if matches!(normalized.components().next_back(), Some(std::path::Component::Normal(_))) {
                    normalized.pop();
                } else if !path.is_absolute() {
                    normalized.push(component.as_os_str());
                }
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    normalized
}


#[cfg(unix)]
fn directory_identity(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|metadata| {
        format!("unix:{}:{}", metadata.dev(), metadata.ino())
    })
}

#[cfg(windows)]
fn directory_identity(path: &Path) -> Option<String> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS,
        FILE_SHARE_DELETE,
        FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    file_handle_identity(&file)
}

#[cfg(not(any(unix, windows)))]
fn directory_identity(_path: &Path) -> Option<String> {
    None
}


fn missing_file_key(path: &Path) -> String {
    let normalized = lexical_normalize(path);
    let mut existing_ancestor = normalized.clone();
    let mut missing_suffix = Vec::new();
    while !existing_ancestor.exists() {
        if let Some(name) = existing_ancestor.file_name() {
            missing_suffix.push(name.to_os_string());
        }
        if !existing_ancestor.pop() {
            break;
        }
    }
    let physical_ancestor = std::fs::canonicalize(&existing_ancestor)
        .unwrap_or(existing_ancestor);
    let ancestor_key = directory_identity(&physical_ancestor).unwrap_or_else(|| {
        format!("path:{}", crate::clean_path(&physical_ancestor.to_string_lossy()))
    });
    let mut suffix = PathBuf::new();
    for component in missing_suffix.iter().rev() {
        suffix.push(component);
    }
    let suffix = crate::clean_path(&suffix.to_string_lossy());
    #[cfg(windows)]
    return format!("missing:{}:{}", ancestor_key.to_lowercase(), suffix.to_lowercase());
    #[cfg(not(windows))]
    format!("missing:{}:{}", ancestor_key, suffix)
}

/// Read a logical edit path while preserving the physical object that receives the write.
fn path_targets_git_internals(path: &Path) -> bool {
    if crate::mcp::watcher::is_inside_git_dir(path) {
        return true;
    }
    let mut existing_ancestor = path.to_path_buf();
    let physical_path = loop {
        match std::fs::canonicalize(&existing_ancestor) {
            Ok(path) => break Some(path),
            Err(_) if existing_ancestor.pop() => {}
            Err(_) => break None,
        }
    };
    physical_path
        .as_deref()
        .is_some_and(crate::mcp::watcher::is_inside_git_dir)
}

fn ensure_git_internal_edit_allowed(
    logical_path: &Path,
    path_str: &str,
    allow_git_internals: bool,
) -> Result<(), String> {
    if !allow_git_internals && path_targets_git_internals(logical_path) {
        return Err(format!(
            "Refusing to edit Git internal path '{}'. Pass allowGitInternals=true to proceed explicitly.",
            path_str
        ));
    }
    Ok(())
}


#[cfg(windows)]
fn reject_ntfs_alternate_data_stream(path: &Path, path_str: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;

    let has_stream_separator = path.components().any(|component| {
        let std::path::Component::Normal(name) = component else {
            return false;
        };
        name.encode_wide().any(|unit| unit == b':' as u16)
    });
    if has_stream_separator {
        return Err(format!(
            "NTFS alternate data streams are not supported by xray_edit: {}",
            path_str
        ));
    }
    Ok(())
}


fn read_and_validate_requested_file(
    server_dir: &str,
    path_str: &str,
    dry_run: bool,
    allow_break_hard_links: bool,
    allow_git_internals: bool,
    requested_line_ending: Option<LineEndingRequest>,
) -> Result<PreparedEditTarget, String> {
    let logical_path = resolve_path(server_dir, path_str);
    #[cfg(windows)]
    reject_ntfs_alternate_data_stream(&logical_path, path_str)?;
    ensure_git_internal_edit_allowed(&logical_path, path_str, allow_git_internals)?;
    let mut target = read_and_validate_file(server_dir, path_str, dry_run, allow_break_hard_links)?;
    ensure_git_internal_edit_allowed(&target.write_path, path_str, allow_git_internals)?;
    resolve_line_ending_request(&mut target, requested_line_ending, path_str)?;
    Ok(target)
}


fn read_and_validate_file(
    server_dir: &str,
    path_str: &str,
    _dry_run: bool,
    allow_break_hard_links: bool,
) -> Result<PreparedEditTarget, String> {
    let logical_path = resolve_path(server_dir, path_str);
    let logical_metadata = match std::fs::symlink_metadata(&logical_path) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("Failed to inspect file '{}': {}", path_str, error)),
    };

    let Some(logical_metadata) = logical_metadata else {
        return Ok(PreparedEditTarget {
            physical_key: missing_file_key(&logical_path),
            write_path: logical_path.clone(),
            logical_path,
            normalized_content: String::new(),
            source_bytes: Vec::new(),
            utf8_bom: false,
            line_ending: "\n",
            original_line_ending: None,
            line_ending_source: "fallback-lf",
            file_existed: false,
            symlink_followed: false,
            hard_link_count: 0,
            metadata: None,
            source_hash: None,
        });
    };

    let symlink_followed = logical_metadata.file_type().is_symlink();
    let write_path = if symlink_followed {
        std::fs::canonicalize(&logical_path).map_err(|error| {
            format!(
                "Path is a dangling symbolic link or its target cannot be resolved: {} ({})",
                path_str, error
            )
        })?
    } else {
        logical_path.clone()
    };
    let metadata = std::fs::metadata(&write_path)
        .map_err(|error| format!("Failed to inspect file '{}': {}", path_str, error))?;
    if metadata.is_dir() {
        return Err(format!("Path is a directory, not a file: {}", path_str));
    }

    let metadata_snapshot = FileMetadataSnapshot::capture(&write_path, &metadata)
        .map_err(|error| format!("Failed to preserve metadata for '{}': {}", path_str, error))?;
    let (hard_link_count, physical_key) = target_identity(&write_path, &metadata)
        .map_err(|error| format!("Failed to inspect file '{}': {}", path_str, error))?;
    if hard_link_count > 1 && !allow_break_hard_links {
        return Err(format!(
            "File '{}' has {} hard links; atomic replacement would break link identity. Pass allowBreakHardLinks=true to proceed explicitly.",
            path_str, hard_link_count
        ));
    }

    let raw_bytes = std::fs::read(&write_path)
        .map_err(|error| format!("Failed to read file '{}': {}", path_str, error))?;
    let check_len = raw_bytes.len().min(8192);
    if raw_bytes[..check_len].contains(&0) {
        return Err(format!("Binary file detected, not editable: {}", path_str));
    }
    let utf8_bom = raw_bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
    let bom_len = usize::from(utf8_bom) * 3;
    let text_bytes = if utf8_bom { &raw_bytes[3..] } else { &raw_bytes };
    let content = std::str::from_utf8(text_bytes)
        .map_err(|error| format!(
            "File '{}' is not valid UTF-8 (invalid byte at offset {}): refuse to edit to avoid silent corruption.",
            path_str, error.valid_up_to() + bom_len
        ))?
        .to_string();
    if has_mixed_line_endings(&content) {
        return Err(format!(
            "File '{}' uses mixed LF and CRLF line endings; xray_edit refuses to normalize unchanged lines. Normalize the file to one line-ending style before editing.",
            path_str
        ));
    }
    let line_ending = detect_line_ending(&content);
    // No line terminators = no format to preserve or convert: the bytes are
    // identical under LF and CRLF. Mirrors the "NONE" xray_info reports.
    let original_line_ending = content.contains('\n').then_some(line_ending);
    let normalized_content = if line_ending == "\r\n" {
        content.replace("\r\n", "\n")
    } else {
        content
    };

    Ok(PreparedEditTarget {
        physical_key,
        logical_path,
        write_path,
        normalized_content,
        utf8_bom,
        line_ending,
        original_line_ending,
        line_ending_source: "default-preserve",
        file_existed: true,
        symlink_followed,
        hard_link_count,
        metadata: Some(metadata_snapshot),
        source_hash: Some(hash_bytes(&raw_bytes)),
        source_bytes: raw_bytes,
    })
}

/// Sync-reindex eligibility check used after a successful edit/write.
///
/// Returns `Some("<reason>")` if the file should NOT be sync-reindexed, with a
/// human-readable reason that becomes `skippedReason` in the response. Returns
/// `None` if the file is eligible for sync reindex.
///
/// Decision logic (mirrors what the FS watcher does):
///   1. Outside server `--dir` → skip (not in our index scope).
///   2. Inside any `.git/` directory → skip (matches watcher filter).
///   3. Extension not in server `--ext` → skip (matches watcher filter).
///   4. Excluded from every active index by standard ignore rules → skip.
///   5. Hidden paths remain eligible for the definition index only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncReindexScope {
    Both,
    ContentOnly,
    DefinitionsOnly,
    Skip(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefinitionPathEligibility {
    Eligible,
    Ineligible,
    IndexUnavailable,
}

fn reindex_paths_contain(paths: &[PathBuf], path: &Path) -> bool {
    let key = crate::path_identity_key(path);
    paths
        .iter()
        .any(|candidate| crate::path_identity_key(candidate) == key)
}


fn definition_path_eligibility(
    ctx: &HandlerContext,
    path: &Path,
) -> DefinitionPathEligibility {
    let Some(def_index) = &ctx.def_index else {
        return DefinitionPathEligibility::Ineligible;
    };
    if crate::definitions::is_definition_source(path, &ctx.def_extensions) {
        return DefinitionPathEligibility::Eligible;
    }
    let host_markup = path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| {
        extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm")
    });
    if !host_markup {
        return DefinitionPathEligibility::Ineligible;
    }
    match def_index.read() {
        Ok(index) if crate::definitions::is_definition_source(path, &index.extensions)
            || (crate::mcp::watcher::is_angular_template_path(path)
                && index
                    .template_owners
                    .contains_key(&crate::definitions::definition_input_key(path))) =>
        {
            DefinitionPathEligibility::Eligible
        }
        Ok(_) => DefinitionPathEligibility::Ineligible,
        Err(_) => DefinitionPathEligibility::IndexUnavailable,
    }
}


fn constrain_definition_scope(
    scope: SyncReindexScope,
    eligibility: DefinitionPathEligibility,
    path: &Path,
    server_extensions: &[String],
) -> SyncReindexScope {
    match (scope, eligibility) {
        (
            SyncReindexScope::Skip("ignoredByIndexRules"),
            DefinitionPathEligibility::Eligible | DefinitionPathEligibility::IndexUnavailable,
        ) if crate::mcp::watcher::is_angular_template_path(path)
            && !crate::mcp::watcher::matches_extensions(path, server_extensions) =>
        {
            SyncReindexScope::DefinitionsOnly
        }
        (_, DefinitionPathEligibility::Eligible | DefinitionPathEligibility::IndexUnavailable) => {
            scope
        }
        (SyncReindexScope::Both, DefinitionPathEligibility::Ineligible) => {
            SyncReindexScope::ContentOnly
        }
        (SyncReindexScope::DefinitionsOnly, DefinitionPathEligibility::Ineligible)
            if crate::mcp::watcher::is_angular_template_path(path)
                && !crate::mcp::watcher::matches_extensions(path, server_extensions) =>
        {
            SyncReindexScope::Skip("extensionNotIndexed")
        }
        (SyncReindexScope::DefinitionsOnly, DefinitionPathEligibility::Ineligible) => {
            SyncReindexScope::Skip("ignoredByIndexRules")
        }
        (
            SyncReindexScope::Skip("ignoredByIndexRules"),
            DefinitionPathEligibility::Ineligible,
        ) if crate::mcp::watcher::is_angular_template_path(path)
            && !crate::mcp::watcher::matches_extensions(path, server_extensions) =>
        {
            SyncReindexScope::Skip("extensionNotIndexed")
        }
        (SyncReindexScope::ContentOnly | SyncReindexScope::Skip(_), _) => scope,
    }
}


fn classify_for_sync_reindex(
    canonical_server_dir: &str,
    server_extensions: &[String],
    resolved: &Path,
    respect_git_exclude: bool,
) -> SyncReindexScope {
    let resolved_str = resolved.to_string_lossy();
    if !crate::is_path_within(&resolved_str, canonical_server_dir) {
        return SyncReindexScope::Skip("outsideServerDir");
    }
    if path_targets_git_internals(resolved) {
        return SyncReindexScope::Skip("insideGitDir");
    }
    let content_extension_matches =
        crate::mcp::watcher::matches_extensions(resolved, server_extensions);
    if !content_extension_matches
        && !crate::mcp::watcher::is_angular_template_path(resolved)
        && !crate::definitions::typescript_modules::is_typescript_config(resolved)
    {
        return SyncReindexScope::Skip("extensionNotIndexed");
    }
    if content_extension_matches
        && crate::mcp::watcher::is_included_by_index_rules(
            canonical_server_dir,
            resolved,
            respect_git_exclude,
            false,
        )
    {
        return SyncReindexScope::Both;
    }
    if crate::mcp::watcher::is_included_by_index_rules(
        canonical_server_dir,
        resolved,
        respect_git_exclude,
        true,
    ) {
        return SyncReindexScope::DefinitionsOnly;
    }
    SyncReindexScope::Skip("ignoredByIndexRules")
}

/// Count contentful lines in `s` using the same convention editors and
/// `xray_definitions`/`xray_grep` use for 1-based line numbers:
///   - empty file → 0
///   - trailing `\n` is a line terminator, not an extra empty line
///
/// Examples: `""` → 0, `"a"` → 1, `"a\n"` → 1, `"a\nb"` → 2, `"a\nb\n"` → 2.
///
/// This matches the maximum line number an LLM can ever observe via xray
/// read tools, so values it passes back as `expectedLineCount` line up.
fn count_lines(s: &str) -> usize {
    if s.is_empty() {
        0
    } else {
        s.split('\n').count() - usize::from(s.ends_with('\n'))
    }
}

/// Apply edits/operations to file content and return results.
///
/// `file_existed` distinguishes "this is a freshly-created file" from
/// "this is an edit on an existing (possibly empty) file". The flag is
/// only consumed by the brace-balance sanity check, which must fire on
/// existing-but-empty files (an unbalanced INSERT into a 0-byte file is
/// just as broken as into a non-empty one) but stay silent on auto-create
/// (the whole content is "new", delta has no meaning there).
fn apply_edits_to_content(
    path_str: &str,
    normalized: &str,
    mode: &EditMode<'_>,
    is_regex: bool,
    expected_line_count: Option<usize>,
    file_existed: bool,
    utf8_bom: bool,
) -> Result<EditResult, String> {
    // expectedLineCount safety check — applies to BOTH modes.
    // Previously this lived inside the Mode A (Operations) arm only, so
    // for Mode B (text-match edits) the parameter was silently ignored.
    if let Some(expected) = expected_line_count {
        let actual = count_lines(normalized);
        if actual != expected {
            return Err(format!(
                "Expected {} lines, file has {}. File may have changed.",
                expected, actual
            ));
        }
    }

    let (modified_content, applied, total_replacements, per_edit_match_counts, skipped_details, warnings) = match mode {
        EditMode::Operations(ops_array) => {
            // Mode A: Line-range operations
            let mut ops = parse_line_operations(ops_array)?;
            if utf8_bom && !normalized.starts_with('\u{feff}') {
                for op in &mut ops {
                    if op.start_line == 1
                        && let Some(content) = op.content.strip_prefix('\u{feff}')
                    {
                        op.content = content.to_string();
                        op.content_is_empty_line = op.content.is_empty();
                    }
                }
            }

            let lines: Vec<&str> = normalized.split('\n').collect();
            let op_count = ops.len();

            let (new_lines, applied_count) = apply_line_operations(&lines, ops)?;
            // Mode A: each op contributes 1 to applied_count when successful;
            // we don't have per-op success/skip granularity today, so synthesize
            // 1-per-op for the first `applied_count` and 0-per-op for the rest.
            let mut counts = vec![1usize; applied_count];
            counts.resize(op_count, 0);
            (new_lines.join("\n"), applied_count, 0, counts, Vec::new(), Vec::new())
        }
        EditMode::Edits(edits_array) => {
            // Mode B: Text-match edits
            let text_edits = parse_text_edits(edits_array)?;

            let (new_content, replacements, per_edit_counts, skipped, edit_warnings) = apply_text_edits(
                normalized,
                &text_edits,
                is_regex,
                utf8_bom && !normalized.starts_with('\u{feff}'),
            )?;
            // `applied` must exclude edits that were skipped via `skipIfNotFound`
            // or deduplicated via idempotency check. Previously this counted every
            // entry in the edits array, which made the response claim success for
            // edits that never touched the file.
            let applied_count = text_edits.len().saturating_sub(skipped.len());
            (new_content, applied_count, replacements, per_edit_counts, skipped, edit_warnings)
        }
    };

    // Generate unified diff
    let diff = generate_unified_diff(path_str, normalized, &modified_content);

    // Count changes — use the same human-line semantics as xray read tools so
    // `new_line_count` in the response can be reused as `expectedLineCount`
    // for the next edit without an off-by-one.
    let original_line_count = count_lines(normalized);
    let new_line_count = count_lines(&modified_content);
    let lines_delta = new_line_count as i64 - original_line_count as i64;
    let lines_removed = if lines_delta < 0 { -lines_delta } else { 0 };
    let lines_added = if lines_delta > 0 { lines_delta } else { 0 };

    // Post-write structural sanity: asymmetric brace deltas surface the
    // "search included a closer that replace omitted" failure class
    // (commit a823c57 had exactly this bug — caught only by `cargo build`
    // 30s after the write). Skip ONLY on auto-create: a freshly-minted
    // file has no "original" to delta against. Existing-but-empty files
    // still get the check — an unbalanced INSERT into a 0-byte file is
    // just as broken as one into a non-empty file.
    let brace_balance_warnings = if file_existed && !is_prose_extension(path_str) {
        brace_balance_warnings(normalized, &modified_content)
    } else {
        Vec::new()
    };

    Ok(EditResult {
        modified_content,
        applied,
        total_replacements,
        per_edit_match_counts,
        skipped_details,
        warnings,
        diff,
        lines_added,
        lines_removed,
        new_line_count,
        brace_balance_warnings,
    })
}

fn remove_file_best_effort(path: &Path) {
    #[cfg(windows)]
    if let Ok(attributes) = get_windows_file_attributes(path) {
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_READONLY;
        if attributes & FILE_ATTRIBUTE_READONLY != 0 {
            let _ = set_windows_file_attributes(path, attributes & !FILE_ATTRIBUTE_READONLY);
        }
    }
    let _ = std::fs::remove_file(path);
}


fn stage_file_with_endings(
    path: &Path,
    content: &str,
    line_ending: &str,
    utf8_bom: bool,
    metadata: Option<&FileMetadataSnapshot>,
) -> Result<(), String> {
    use std::io::Write;

    let output = content_bytes(content, line_ending, utf8_bom);
    let staged = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(path)?;
        file.write_all(&output)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = staged {
        remove_file_best_effort(path);
        return Err(format!("Failed to write file: {}", error));
    }
    if let Some(metadata) = metadata
        && let Err(error) = metadata.apply_to_staged_file(path)
    {
        remove_file_best_effort(path);
        return Err(error);
    }
    Ok(())
}


fn create_missing_target_parent(target: &PreparedEditTarget) -> Result<(), String> {
    if target.file_existed {
        return Ok(());
    }
    if let Some(parent) = target.write_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            format!(
                "Failed to create directories for '{}': {}",
                target.logical_path.display(), error
            )
        })?;
    }
    Ok(())
}

fn refresh_missing_target_key(target: &mut PreparedEditTarget) {
    if !target.file_existed {
        target.physical_key = missing_file_key(&target.logical_path);
    }
}


fn concurrent_modification(path: &Path, detail: &str) -> String {
    format!(
        "Concurrent modification detected for '{}': {}. No overwrite was performed.",
        path.display(), detail
    )
}

fn validate_source_unchanged(target: &PreparedEditTarget) -> Result<(), String> {
    if !target.file_existed {
        match std::fs::symlink_metadata(&target.logical_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => {
                return Err(concurrent_modification(
                    &target.logical_path,
                    "the destination appeared after it was read",
                ));
            }
        }
        if missing_file_key(&target.logical_path) != target.physical_key {
            return Err(concurrent_modification(
                &target.logical_path,
                "the destination parent identity changed after it was read",
            ));
        }
        return Ok(());
    }

    let logical_metadata = std::fs::symlink_metadata(&target.logical_path).map_err(|error| {
        concurrent_modification(
            &target.logical_path,
            &format!("the source can no longer be inspected ({})", error),
        )
    })?;
    let current_is_symlink = logical_metadata.file_type().is_symlink();
    if current_is_symlink != target.symlink_followed {
        return Err(concurrent_modification(
            &target.logical_path,
            "the source path kind changed after it was read",
        ));
    }
    let current_write_path = if current_is_symlink {
        std::fs::canonicalize(&target.logical_path).map_err(|error| {
            concurrent_modification(
                &target.logical_path,
                &format!("the symbolic-link target changed or disappeared ({})", error),
            )
        })?
    } else {
        target.logical_path.clone()
    };
    let metadata = std::fs::metadata(&current_write_path).map_err(|error| {
        concurrent_modification(
            &target.logical_path,
            &format!("the source metadata changed or disappeared ({})", error),
        )
    })?;
    let (hard_link_count, physical_key) = target_identity(&current_write_path, &metadata).map_err(|error| {
        concurrent_modification(
            &target.logical_path,
            &format!("the source identity cannot be verified ({})", error),
        )
    })?;
    if physical_key != target.physical_key {
        return Err(concurrent_modification(
            &target.logical_path,
            "the source identity changed after it was read",
        ));
    }
    if hard_link_count != target.hard_link_count {
        return Err(concurrent_modification(
            &target.logical_path,
            "the source hard-link identity changed after it was read",
        ));
    }
    if let Some(snapshot) = &target.metadata
        && !snapshot.matches_current(&current_write_path, &metadata).map_err(|error| {
            concurrent_modification(
                &target.logical_path,
                &format!("the source metadata cannot be verified ({})", error),
            )
        })?
    {
        return Err(concurrent_modification(
            &target.logical_path,
            "the supported source metadata changed after it was read",
        ));
    }

    let current_bytes = std::fs::read(&current_write_path).map_err(|error| {
        concurrent_modification(
            &target.logical_path,
            &format!("the source can no longer be read ({})", error),
        )
    })?;
    let current_hash = hash_bytes(&current_bytes);
    let source_hash = target.source_hash.as_deref().unwrap_or("missing");
    if current_hash != source_hash {
        return Err(concurrent_modification(
            &target.logical_path,
            &format!(
                "the source content changed after it was read (expected {}, actual {})",
                source_hash, current_hash
            ),
        ));
    }
    Ok(())
}

fn validate_targets_unchanged<'a, I>(targets: I) -> Result<(), String>
where
    I: IntoIterator<Item = (&'a str, &'a PreparedEditTarget)>,
{
    for (path, target) in targets {
        validate_source_unchanged(target).map_err(|error| format!("File '{}': {}", path, error))?;
    }
    Ok(())
}


#[cfg(unix)]
fn file_handle_identity(file: &std::fs::File) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    file.metadata().ok().map(|metadata| {
        format!("unix:{}:{}", metadata.dev(), metadata.ino())
    })
}

#[cfg(windows)]
fn file_handle_identity(file: &std::fs::File) -> Option<String> {
    windows_file_identity(file).ok().map(|(_, identity)| identity)
}

#[cfg(not(any(unix, windows)))]
fn file_handle_identity(_file: &std::fs::File) -> Option<String> {
    None
}

fn remove_reserved_file_if_unchanged(path: &Path, reserved_identity: Option<&str>) {
    let current_identity = std::fs::File::open(path)
        .ok()
        .and_then(|file| file_handle_identity(&file));
    if current_identity.as_deref() == reserved_identity {
        remove_file_best_effort(path);
    }
}


fn copy_staged_file_no_clobber(
    target: &PreparedEditTarget,
    staged: &Path,
    hard_link_error: &std::io::Error,
) -> Result<(), String> {
    let mut source = std::fs::File::open(staged).map_err(|error| {
        format!(
            "Cannot open staged content for new file '{}': {} (hard-link publish failed: {})",
            target.logical_path.display(), error, hard_link_error
        )
    })?;
    let mut destination = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target.write_path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(concurrent_modification(
                &target.logical_path,
                "the destination appeared after it was read",
            ));
        }
        Err(error) => {
            return Err(format!(
                "Cannot reserve new file '{}': {} (hard-link publish failed: {})",
                target.logical_path.display(), error, hard_link_error
            ));
        }
    };

    let reserved_identity = file_handle_identity(&destination);
    let copied = std::io::copy(&mut source, &mut destination)
        .and_then(|_| destination.sync_all());
    if let Err(error) = copied {
        drop(destination);
        remove_reserved_file_if_unchanged(
            &target.write_path,
            reserved_identity.as_deref(),
        );
        return Err(format!(
            "Cannot copy staged content into new file '{}': {} (hard-link publish failed: {})",
            target.logical_path.display(), error, hard_link_error
        ));
    }
    drop(destination);
    remove_file_best_effort(staged);
    Ok(())
}


fn commit_new_file_no_clobber(target: &PreparedEditTarget, staged: &Path) -> Result<(), String> {
    match std::fs::hard_link(staged, &target.write_path) {
        Ok(()) => {
            remove_file_best_effort(staged);
            Ok(())
        }
        Err(error) => {
            if std::fs::symlink_metadata(&target.logical_path).is_ok() {
                Err(concurrent_modification(
                    &target.logical_path,
                    "the destination appeared after it was read",
                ))
            } else {
                copy_staged_file_no_clobber(target, staged, &error)
            }
        }
    }
}

#[derive(Debug)]
struct CommitFailure {
    message: String,
    committed: bool,
}

impl std::fmt::Display for CommitFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::ops::Deref for CommitFailure {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.message
    }
}

impl CommitFailure {
    fn before_commit(message: String) -> Self {
        Self { message, committed: false }
    }

    #[cfg(windows)]
    fn after_commit(message: String) -> Self {
        Self { message, committed: true }
    }
}

fn commit_staged_file(
    target: &PreparedEditTarget,
    staged: &Path,
) -> Result<(), CommitFailure> {
    validate_source_unchanged(target).map_err(CommitFailure::before_commit)?;
    #[cfg(test)]
    tests::check_edit_fault(&target.write_path, tests::EditFault::BeforeReplace)
        .map_err(CommitFailure::before_commit)?;
    if target.file_existed {
        #[cfg(windows)]
        return rename_replace(staged, &target.write_path, target.metadata.as_ref());
        #[cfg(not(windows))]
        return rename_replace(staged, &target.write_path, target.metadata.as_ref())
            .map_err(CommitFailure::before_commit);
    }
    commit_new_file_no_clobber(target, staged).map_err(CommitFailure::before_commit)
}


fn begin_definition_edit(
    ctx: &HandlerContext,
    path: &Path,
) -> Option<(Arc<crate::definitions::DefinitionFreshness>, crate::definitions::DefinitionScan)> {
    if !matches!(definition_path_eligibility(ctx, path), DefinitionPathEligibility::Eligible) {
        return None;
    }
    let index = ctx.def_index.as_ref()?.read().ok()?;
    if !crate::is_path_within(&path.to_string_lossy(), &index.root)
        || path_targets_git_internals(path)
        || !crate::mcp::watcher::is_included_by_index_rules(&index.root, path, ctx.respect_git_exclude, true)
    {
        return None;
    }
    let tracker = Arc::clone(&index.freshness);
    let reservation = tracker.start_scan();
    Some((tracker, reservation))
}

fn record_definition_edit(
    ctx: &HandlerContext,
    path: &Path,
    tracker: &Arc<crate::definitions::DefinitionFreshness>,
) {
    if let Some(index) = ctx.def_index.as_ref().and_then(|index| index.read().ok())
        && Arc::ptr_eq(&index.freshness, tracker)
    {
        tracker.observe([path], true);
    }
}

/// Write modified content back to file, restoring original line endings.
fn write_file_with_endings(
    ctx: &HandlerContext,
    target: &PreparedEditTarget,
    content: &str,
) -> Result<(), String> {
    // Atomic write: stage into a sibling temp file, fsync, then rename over the target.
    // Plain `std::fs::write` does open(O_TRUNC) + write_all, leaving the file empty/partial
    // if the process is killed between those two steps. The rename below is atomic on POSIX
    // and uses ReplaceFileW for existing files on Windows.
    let tmp = temp_path_for(&target.write_path);
    stage_file_with_endings(
        &tmp,
        content,
        target.line_ending,
        target.utf8_bom,
        target.metadata.as_ref(),
    )?;

    let pending = begin_definition_edit(ctx, &target.logical_path);
    let commit = commit_staged_file(target, &tmp);
    if let Some((tracker, _reservation)) = pending
        && commit.as_ref().err().is_none_or(|error| error.committed)
    {
        record_definition_edit(ctx, &target.logical_path, &tracker);
    }
    if let Err(error) = commit {
        remove_file_best_effort(&tmp);
        if error.committed {
            let committed_file = serde_json::to_string(&target.write_path)
                .unwrap_or_else(|_| "null".to_string());
            return Err(format!("{}. committedFile: {}", error.message, committed_file));
        }
        return Err(error.message);
    }

    // Crash-durability: fsync the parent directory so the rename itself is
    // persisted before we report success. Without this, a power loss between
    // the rename and the next implicit metadata flush can leave the directory
    // entry pointing at the old inode (or no entry at all on a fresh create).
    // POSIX-only — Windows has no equivalent operation, and `std::fs::File`
    // refuses to open directories there. Best-effort: a failed parent fsync
    // does not invalidate the write itself, so we swallow the error.
    #[cfg(unix)]
    {
        if let Some(parent) = target.write_path.parent()
            && let Ok(dir) = std::fs::File::open(parent)
        {
            let _ = dir.sync_all();
        }
    }

    Ok(())
}

/// Re-read the file after a write and verify its bytes match what `write_file_with_endings`
/// would have produced from (`expected_lf_content`, `line_ending`). Returns Ok on match,
/// Err with a diagnostic on mismatch. This guards the tool's core contract: the `diff`
/// returned in the response must correspond to bytes actually on disk. Any divergence
/// (rare: concurrent writer, antivirus truncation, filesystem quirk) is surfaced rather
/// than silently hidden under a misleading "applied: N" response.
fn verify_written_file(
    resolved: &Path,
    expected_lf_content: &str,
    line_ending: &str,
    utf8_bom: bool,
) -> Result<(), String> {
    let expected_bytes = content_bytes(expected_lf_content, line_ending, utf8_bom);
    let actual = std::fs::read(resolved)
        .map_err(|e| format!("Post-write verification: cannot re-read file: {}", e))?;
    if actual == expected_bytes {
        return Ok(());
    }
    // Find first differing byte for a useful diagnostic.
    let mismatch_at = actual.iter()
        .zip(expected_bytes.iter())
        .position(|(a, b)| a != b)
        .unwrap_or_else(|| actual.len().min(expected_bytes.len()));
    Err(format!(
        "Post-write verification failed: on-disk bytes do not match the computed diff. \
         File length expected {} bytes, got {} bytes; first difference at byte offset {}.",
        expected_bytes.len(), actual.len(), mismatch_at
    ))
}

fn truncate_to_component_limits(
    value: &str,
    max_utf16_units: usize,
    max_utf8_bytes: usize,
) -> &str {
    let mut utf16_units = 0;
    for (index, character) in value.char_indices() {
        let next_utf16_units = utf16_units + character.len_utf16();
        let next_utf8_bytes = index + character.len_utf8();
        if next_utf16_units > max_utf16_units || next_utf8_bytes > max_utf8_bytes {
            return &value[..index];
        }
        utf16_units = next_utf16_units;
    }
    value
}

/// Build a sibling staging path whose component fits Windows UTF-16 and
/// portable UTF-8 byte limits without splitting a Unicode scalar value.
fn staging_path_for(target: &Path, marker: &str, counter: u64) -> PathBuf {
    const MAX_COMPONENT_UTF16_UNITS: usize = 255;

    let file_name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let suffix = format!(".{marker}.{pid}.{nanos}.{counter}");
    let file_name_utf16_budget = MAX_COMPONENT_UTF16_UNITS
        .saturating_sub(1)
        .saturating_sub(suffix.encode_utf16().count());
    let file_name_utf8_budget = MAX_COMPONENT_UTF16_UNITS
        .saturating_sub(1)
        .saturating_sub(suffix.len());
    let bounded_file_name = truncate_to_component_limits(
        &file_name,
        file_name_utf16_budget,
        file_name_utf8_budget,
    );
    target.with_file_name(format!(".{bounded_file_name}{suffix}"))
}

/// Generate a per-call unique temp file path in the same directory as `target`.
///
/// EDIT-005: PID + nanosecond timestamp + atomic counter prevent concurrent
/// edits of the same target from sharing a staging file.
fn temp_path_for(target: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    staging_path_for(target, "xray_tmp", COUNTER.fetch_add(1, Ordering::Relaxed))
}

fn backup_path_for(target: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    staging_path_for(
        target,
        "xray_backup",
        COUNTER.fetch_add(1, Ordering::Relaxed),
    )
}

/// Replace `dst` with the staged file while preserving platform metadata.
/// Windows uses `ReplaceFileW` to retain named streams.
#[cfg(windows)]
fn rename_replace(
    src: &Path,
    dst: &Path,
    metadata: Option<&FileMetadataSnapshot>,
) -> Result<(), CommitFailure> {
    if !dst.exists() {
        return std::fs::rename(src, dst).map_err(|error| {
            CommitFailure::before_commit(format!(
                "Cannot rename temp to '{}': {}",
                dst.display(), error
            ))
        });
    }

    if let Some(metadata) = metadata {
        metadata
            .prepare_destination_for_replace(dst)
            .map_err(CommitFailure::before_commit)?;
        if let Err(error) = metadata.prepare_destination_for_replace(src) {
            return match metadata.apply_to_staged_file(dst) {
                Ok(()) => Err(CommitFailure::before_commit(error)),
                Err(restore_error) => Err(CommitFailure::before_commit(format!(
                    "{}; also failed to restore destination metadata: {}",
                    error, restore_error
                ))),
            };
        }
    }

    let backup = match rename_replace_windows(src, dst) {
        Ok(backup) => backup,
        Err(error) => {
            if dst.exists()
                && let Some(metadata) = metadata
                && let Err(restore_error) = metadata.apply_to_staged_file(dst)
            {
                return Err(CommitFailure::before_commit(format!(
                    "{}; also failed to restore metadata: {}",
                    error, restore_error
                )));
            }
            return Err(CommitFailure::before_commit(error));
        }
    };

    if let Some(metadata) = metadata
        && let Err(error) = metadata.apply_to_staged_file(dst)
    {
        return match restore_windows_backup(&backup, dst, src) {
            Ok(()) => Err(CommitFailure::before_commit(format!(
                "Replacement of '{}' was rolled back because metadata restoration failed: {}",
                dst.display(), error
            ))),
            Err(rollback_error) => Err(CommitFailure::after_commit(format!(
                "Replacement of '{}' committed but metadata restoration and rollback failed: {}; {}; recovery backup retained at '{}'",
                dst.display(),
                error,
                rollback_error,
                backup.display()
            ))),
        };
    }
    remove_file_best_effort(&backup);
    Ok(())
}

#[cfg(not(windows))]
fn rename_replace(
    src: &Path,
    dst: &Path,
    metadata: Option<&FileMetadataSnapshot>,
) -> Result<(), String> {
    let mut rename_error = match std::fs::rename(src, dst) {
        Ok(()) => return Ok(()),
        Err(error) => error,
    };
    if !dst.exists() {
        return Err(format!("Cannot rename temp to '{}': {}", dst.display(), rename_error));
    }

    let destination_prepared = match metadata {
        Some(metadata) => metadata.prepare_destination_for_replace(dst)?,
        None => false,
    };
    if destination_prepared {
        match std::fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(error) => rename_error = error,
        }
    }

    let result = rename_replace_fallback(src, dst, &rename_error);
    if result.is_err()
        && dst.exists()
        && let Some(metadata) = metadata
        && let Err(restore_error) = metadata.apply_to_staged_file(dst)
    {
        return Err(format!(
            "{}; also failed to restore metadata: {}",
            result.unwrap_err(), restore_error
        ));
    }
    result
}

#[cfg(windows)]
fn rename_replace_windows(src: &Path, dst: &Path) -> Result<PathBuf, String> {
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

    let src_wide = windows_path(src)?;
    let dst_wide = windows_path(dst)?;
    let backup = backup_path_for(dst);
    let backup_wide = windows_path(&backup)?;

    // SAFETY: all paths are NUL-terminated and remain valid for the call.
    let replaced = unsafe {
        ReplaceFileW(
            dst_wide.as_ptr(),
            src_wide.as_ptr(),
            backup_wide.as_ptr(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if replaced != 0 {
        return Ok(backup);
    }

    let replace_error = std::io::Error::last_os_error();
    if backup.exists() && !dst.exists() {
        return match std::fs::rename(&backup, dst) {
            Ok(()) => Err(format!(
                "Cannot replace '{}': {}; original file restored from backup",
                dst.display(), replace_error
            )),
            Err(restore_error) => Err(format!(
                "Cannot replace '{}': {}; also failed to restore backup '{}': {}",
                dst.display(),
                replace_error,
                backup.display(),
                restore_error
            )),
        };
    }
    if backup.exists() {
        return Err(format!(
            "Cannot replace '{}': {}; recovery backup retained at '{}'",
            dst.display(),
            replace_error,
            backup.display()
        ));
    }
    Err(format!("Cannot replace '{}': {}", dst.display(), replace_error))
}

#[cfg(windows)]
fn restore_windows_backup(backup: &Path, dst: &Path, staged: &Path) -> Result<(), String> {
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

    #[cfg(test)]
    tests::check_edit_fault(dst, tests::EditFault::Rollback)?;
    let backup_wide = windows_path(backup)?;
    let dst_wide = windows_path(dst)?;
    let staged_wide = windows_path(staged)?;
    // SAFETY: all paths are NUL-terminated and remain valid for the call.
    let restored = unsafe {
        ReplaceFileW(
            dst_wide.as_ptr(),
            backup_wide.as_ptr(),
            staged_wide.as_ptr(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if restored != 0 {
        return Ok(());
    }
    Err(format!(
        "cannot restore original from ADS-aware backup: {}",
        std::io::Error::last_os_error()
    ))
}

#[cfg(not(windows))]
fn rename_replace_fallback(
    src: &Path,
    dst: &Path,
    original_error: &std::io::Error,
) -> Result<(), String> {
    let backup = backup_path_for(dst);
    if let Err(error) = std::fs::copy(dst, &backup) {
        return Err(format!(
            "Cannot stage backup for '{}': {} (original error: {})",
            dst.display(), error, original_error
        ));
    }
    if let Err(error) = std::fs::remove_file(dst) {
        remove_file_best_effort(&backup);
        return Err(format!("Cannot remove original '{}': {}", dst.display(), error));
    }
    match std::fs::rename(src, dst) {
        Ok(()) => {
            remove_file_best_effort(&backup);
            Ok(())
        }
        Err(rename_error) => {
            if let Err(restore_rename_error) = std::fs::rename(&backup, dst) {
                if let Err(restore_copy_error) = std::fs::copy(&backup, dst) {
                    return Err(format!(
                        "Cannot rename temp to '{}': {} (original error: {}); \
                         also failed to restore backup '{}': rename={}, copy={}",
                        dst.display(),
                        rename_error,
                        original_error,
                        backup.display(),
                        restore_rename_error,
                        restore_copy_error
                    ));
                }
                remove_file_best_effort(&backup);
            }
            Err(format!(
                "Cannot rename temp to '{}': {} (original error: {}); \
                 original file restored from backup.",
                dst.display(), rename_error, original_error
            ))
        }
    }
}

/// Handle single-file edit (original behavior).
fn handle_single_file_edit(
    ctx: &HandlerContext,
    path_str: &str,
    mode: &EditMode<'_>,
    options: EditRequestOptions,
    expected_hash: Option<&str>,
) -> ToolCallResult {
    let EditRequestOptions {
        is_regex,
        dry_run,
        expected_line_count,
        allow_break_hard_links,
        allow_git_internals,
        line_ending: requested_line_ending,
    } = options;
    let edit_start = std::time::Instant::now();
    // Read and validate. `file_existed` is captured BEFORE the write so we can
    // accurately set `fileCreated` and `fileListInvalidated` in the response.
    let mut target = match read_and_validate_requested_file(
        &ctx.server_dir(),
        path_str,
        dry_run,
        allow_break_hard_links,
        allow_git_internals,
        requested_line_ending,
    ) {
        Ok(target) => target,
        Err(error) => return ToolCallResult::error(error),
    };
    let file_created = !target.file_existed;
    if let Some(expected_hash) = expected_hash {
        let actual_hash = target.source_hash.as_deref().unwrap_or("missing");
        if expected_hash != actual_hash {
            return ToolCallResult::error(format!(
                "Parameter 'expectedHash' does not match the current source: expected {}, actual {}.",
                expected_hash, actual_hash
            ));
        }
    }

    // Apply edits
    let edit_result = match apply_edits_to_content(
        path_str,
        &target.normalized_content,
        mode,
        is_regex,
        expected_line_count,
        target.file_existed,
        target.utf8_bom,
    ) {
        Ok(result) => result,
        Err(error) => return ToolCallResult::error(error),
    };
    let output_bytes = content_bytes(&edit_result.modified_content, target.line_ending, target.utf8_bom);
    // Missing files still require creation, even when their final bytes are empty.
    let content_unchanged =
        target.file_existed && output_bytes.as_slice() == target.source_bytes.as_slice();

    // Materialize parent directories only after the edit is valid in memory.
    if !dry_run {
        #[cfg(test)]
        run_before_write_validation_hook();
        if let Err(error) = validate_source_unchanged(&target) {
            return ToolCallResult::error(error);
        }
        if !content_unchanged {
            if let Err(error) = create_missing_target_parent(&target) {
                return ToolCallResult::error(error);
            }
            refresh_missing_target_key(&mut target);
        }
    }

    // Write file (unless dryRun)
    if !dry_run
        && !content_unchanged
        && let Err(error) = write_file_with_endings(
            ctx,
            &target,
            &edit_result.modified_content,
        )
    {
        return ToolCallResult::error(error);
    }

    // Post-write verification: re-read the physical target and confirm its bytes.
    if !dry_run
        && !content_unchanged
        && let Err(error) = verify_written_file(
            &target.write_path,
            &edit_result.modified_content,
            target.line_ending,
            target.utf8_bom,
        )
    {
        return ToolCallResult::error(error);
    }

    let result_hash = hash_bytes(&output_bytes);

    // Build response
    let mut response = json!({
        "path": path_str,
        "applied": edit_result.applied,
        "linesAdded": edit_result.lines_added,
        "linesRemoved": edit_result.lines_removed,
        "newLineCount": edit_result.new_line_count,
        "dryRun": dry_run,
        // INSERT-after-EOF idiom hint: agents can read these values directly
        // from a previous response instead of guessing from stale state.
        "appendRangeHint": {
            "startLine": edit_result.new_line_count + 1,
            "endLine": edit_result.new_line_count,
        },
    });

    // Fix 4: expose line ending so clients can reconcile tool-diff (LF) with
    // on-disk bytes (LF or CRLF). Prevents "diff disagrees with git diff" confusion.
    apply_line_ending_fields(&mut response, &target, requested_line_ending, !content_unchanged);

    response["sourceHash"] = json!(target.source_hash.as_deref());
    response["resultHash"] = json!(result_hash);

    if edit_result.total_replacements > 0 {
        response["totalReplacements"] = json!(edit_result.total_replacements);
    }

    if !edit_result.skipped_details.is_empty() {
        response["skippedEdits"] = json!(edit_result.skipped_details.len());
        response["skippedDetails"] = json!(edit_result.skipped_details.iter().map(|s| {
            json!({
                "editIndex": s.edit_index,
                "search": s.search_text,
                "reason": s.reason,
            })
        }).collect::<Vec<_>>());
    }

    // AC-5 (2026-04-27): per-edit replacement counts, always present (when at
    // least one edit ran) so callers can detect a single edit that hit more
    // sites than intended without re-running the batch.
    if !edit_result.per_edit_match_counts.is_empty() {
        response["editResults"] = json!(
            edit_result.per_edit_match_counts.iter().enumerate()
                .map(|(idx, &count)| json!({ "idx": idx, "matchCount": count }))
                .collect::<Vec<_>>()
        );
    }


    if !edit_result.warnings.is_empty() {
        response["warnings"] = json!(edit_result.warnings);
    }

    if !edit_result.brace_balance_warnings.is_empty() {
        response["braceBalanceWarnings"] = json!(edit_result.brace_balance_warnings);
    }

    if !edit_result.diff.is_empty() {
        response["diff"] = json!(edit_result.diff);
    } else if let Some(note) = line_ending_only_diff(&target, !content_unchanged) {
        response["diff"] = json!(note);
    } else {
        response["diff"] = json!("(no changes)");
    }

    if file_created {
        response["fileCreated"] = json!(true);
    }
    if target.symlink_followed {
        response["symlinkFollowed"] = json!(true);
    }
    if !dry_run && !content_unchanged && target.hard_link_broken() {
        response["hardLinkBroken"] = json!(true);
    }

    // ── Edit timing: capture before reindex ──
    let edit_elapsed_ms = edit_start.elapsed().as_secs_f64() * 1000.0;
    response["summary"] = json!({
        "searchTimeMs": (edit_elapsed_ms * 100.0).round() / 100.0,
    });

    if !dry_run && content_unchanged {
        response["writeStatus"] = json!("unchanged");
        response["contentIndexUpdated"] = json!(false);
        response["defIndexUpdated"] = json!(false);
        response["fileListInvalidated"] = json!(false);
        response["reindexStatus"] = json!("skipped");
        response["reindexSkipReason"] = json!("contentUnchanged");
        response["skippedReason"] = json!("contentUnchanged");
    }

    // ── Synchronous reindex (only on real writes, never on dryRun) ──
    // Eliminates the 500ms FS-watcher debounce window so a follow-up xray_grep
    // or xray_definitions sees the new content immediately.
    if !dry_run && !content_unchanged {
        // ── Disambiguate write vs reindex outcome (2026-05-06) ──
        // Historical response had only `skippedReason` next to `applied`/`diff`,
        // which read as "the EDIT was skipped" — the most common cognitive
        // footgun reported by clients. The write itself always succeeded by
        // the time we reach this branch (earlier code returns errors otherwise);
        // `skippedReason` only ever described the index-update outcome. Two new
        // top-level fields (`writeStatus`, `reindexStatus`) make the distinction
        // explicit at a glance. `skippedReason` is kept as a deprecated alias
        // for backward compat with existing consumers.
        response["writeStatus"] = json!("committed");
        let server_extensions: Vec<String> = ctx.server_ext.split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let mut reindex_scope = classify_for_sync_reindex(
            &ctx.canonical_server_dir(),
            &server_extensions,
            &target.logical_path,
            ctx.respect_git_exclude,
        );
        let definition_eligibility =
            definition_path_eligibility(ctx, &target.logical_path);
        reindex_scope = constrain_definition_scope(
            reindex_scope,
            definition_eligibility,
            &target.logical_path,
            &server_extensions,
        );
        match reindex_scope {
            SyncReindexScope::Skip(reason) => {
                response["contentIndexUpdated"] = json!(false);
                response["defIndexUpdated"] = json!(false);
                response["fileListInvalidated"] = json!(false);
                response["reindexStatus"] = json!("skipped");
                response["reindexSkipReason"] = json!(reason);
                response["skippedReason"] = json!(reason); // deprecated alias of reindexSkipReason
            }
            scope @ (SyncReindexScope::Both
                | SyncReindexScope::ContentOnly
                | SyncReindexScope::DefinitionsOnly) => {
                response["reindexStatus"] = json!("completed");
                let content_dirty = if matches!(
                    scope,
                    SyncReindexScope::Both | SyncReindexScope::ContentOnly
                ) {
                    std::slice::from_ref(&target.logical_path)
                } else {
                    &[]
                };
                let stats = crate::mcp::watcher::reindex_paths_sync_scoped(
                    &ctx.index,
                    &ctx.def_index,
                    content_dirty,
                    if matches!(
                        scope,
                        SyncReindexScope::Both | SyncReindexScope::DefinitionsOnly
                    ) {
                        std::slice::from_ref(&target.logical_path)
                    } else {
                        &[]
                    },
                    &[],
                    &server_extensions,
                );
                if stats.def_update_pending {
                    response["reindexStatus"] = json!("pending");
                }
                response["contentIndexUpdated"] = json!(stats.content_updated > 0);
                response["defIndexUpdated"] = json!(stats.def_updated > 0);
                if let Some(generation) = stats.definition_generation {
                    response["definitionGeneration"] = json!(generation);
                }
                if stats.content_updated > 0 {
                    super::grep::schedule_trigram_rebuild_after_edit(ctx);
                }
                // A committed in-scope write invalidates continuation tokens even when
                // a transient read or poisoned lock prevents this reindex attempt from
                // updating the in-memory index. The watcher can reconcile it later.
                ctx.index_epoch.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                if stats.content_updated > 0 || stats.def_updated > 0 {
                    ctx.autosave_dirty.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                response["reindexElapsedMs"] = json!(format!("{:.2}", stats.elapsed_ms));
                response["reindexDetail"] = json!({
                    "tokenizeMs": format!("{:.2}", stats.tokenize_ms),
                    "contentLockWaitMs": format!("{:.2}", stats.content_lock_wait_ms),
                    "contentUpdateMs": format!("{:.2}", stats.content_update_ms),
                    "defLockWaitMs": format!("{:.2}", stats.def_lock_wait_ms),
                    "defUpdateMs": format!("{:.2}", stats.def_update_ms),
                });
                if stats.content_lock_poisoned || stats.def_lock_poisoned {
                    response["reindexWarning"] = json!(
                        "Index lock was poisoned — sync reindex partially failed; FS watcher will reconcile within 500ms."
                    );
                } else if stats.def_update_pending {
                    response["reindexWarning"] = json!(
                        "Definition inputs changed during both sync attempts; retry the edit or run xray_reindex_definitions."
                    );
                }
                // New file → invalidate file-list cache (xray_fast).
                if file_created
                    && matches!(scope, SyncReindexScope::Both | SyncReindexScope::ContentOnly)
                {
                    ctx.file_index_dirty.store(true, std::sync::atomic::Ordering::Relaxed);
                    response["fileListInvalidated"] = json!(true);
                } else {
                    response["fileListInvalidated"] = json!(false);
                }
            }
        }
    }


    let total_ms = edit_start.elapsed().as_secs_f64() * 1000.0;
    tracing::info!(
        path = %path_str,
        edit_ms = format_args!("{:.1}", edit_elapsed_ms),
        total_ms = format_args!("{:.1}", total_ms),
        reindex_ms = format_args!("{:.1}", total_ms - edit_elapsed_ms),
        dry_run = dry_run,
        "[edit-trace] handle_single_file_edit complete"
    );

    ToolCallResult::success(json_to_string(&response))
}

/// Stage the batch before replacing files individually. A commit failure can leave partial writes.
fn handle_multi_file_edit(
    ctx: &HandlerContext,
    paths_array: &[Value],
    mode: &EditMode<'_>,
    options: EditRequestOptions,
) -> ToolCallResult {
    let EditRequestOptions {
        is_regex,
        dry_run,
        expected_line_count,
        allow_break_hard_links,
        allow_git_internals,
        line_ending: requested_line_ending,
    } = options;
    let edit_start = std::time::Instant::now();
    // Validate paths array
    if paths_array.is_empty() {
        return ToolCallResult::error("'paths' array must not be empty.".to_string());
    }
    if paths_array.len() > MAX_MULTI_FILE_PATHS {
        return ToolCallResult::error(format!(
            "'paths' array has {} entries, maximum is {}.",
            paths_array.len(), MAX_MULTI_FILE_PATHS
        ));
    }

    // Parse path strings
    let path_strings: Vec<&str> = match paths_array.iter()
        .enumerate()
        .map(|(i, v)| v.as_str().ok_or_else(|| format!("paths[{}]: expected string", i)))
        .collect::<Result<Vec<&str>, String>>() {
        Ok(ps) => ps,
        Err(e) => return ToolCallResult::error(e),
    };

    // Preserve the explicit-ADS path error for mixed batches before inspecting base files.
    #[cfg(windows)]
    for path_str in &path_strings {
        let logical_path = resolve_path(&ctx.server_dir(), path_str);
        if let Err(error) = reject_ntfs_alternate_data_stream(&logical_path, path_str) {
            return ToolCallResult::error(format!("File '{}': {}", path_str, error));
        }
    }

    // Phase 1: Read all files and reject aliases of the same physical object.
    let mut file_data: Vec<(&str, PreparedEditTarget)> = Vec::with_capacity(path_strings.len());
    let mut seen_targets: HashMap<String, &str> = HashMap::with_capacity(path_strings.len());
    for path_str in &path_strings {
        let target = match read_and_validate_requested_file(
            &ctx.server_dir(),
            path_str,
            dry_run,
            allow_break_hard_links,
            allow_git_internals,
            requested_line_ending,
        ) {
            Ok(target) => target,
            Err(error) => return ToolCallResult::error(format!("File '{}': {}", path_str, error)),
        };
        if let Some(original) = seen_targets.insert(target.physical_key.clone(), path_str) {
            return ToolCallResult::error(format!(
                "Duplicate path: '{}' and '{}' resolve to the same physical file",
                original, path_str
            ));
        }
        file_data.push((path_str, target));
    }

    // Phase 2: Apply edits to all (in memory)
    let mut edit_results: Vec<(&str, PreparedEditTarget, EditResult, bool)> =
        Vec::with_capacity(file_data.len());
    for (path_str, target) in file_data {
        match apply_edits_to_content(
            path_str,
            &target.normalized_content,
            mode,
            is_regex,
            expected_line_count,
            target.file_existed,
            target.utf8_bom,
        ) {
            Ok(result) => {
                let output_bytes = content_bytes(&result.modified_content, target.line_ending, target.utf8_bom);
                let content_unchanged = target.file_existed
                    && output_bytes.as_slice() == target.source_bytes.as_slice();
                edit_results.push((path_str, target, result, content_unchanged));
            }
            Err(error) => return ToolCallResult::error(format!("File '{}': {}", path_str, error)),
        }
    }

    // Phase 3: Stage all changes, then commit one file at a time.
    if !dry_run {
        #[cfg(test)]
        run_before_write_validation_hook();
        // Validate the whole batch before creating any parent directories.
        if let Err(error) = validate_targets_unchanged(
            edit_results.iter().map(|(path, target, _, _)| (*path, target)),
        ) {
            return ToolCallResult::error(error);
        }
        for (_, target, _, content_unchanged) in &edit_results {
            if *content_unchanged {
                continue;
            }
            if let Err(error) = create_missing_target_parent(target) {
                return ToolCallResult::error(error);
            }
        }
        for (_, target, _, content_unchanged) in &mut edit_results {
            if !*content_unchanged {
                refresh_missing_target_key(target);
            }
        }

        // Phase 3a: Write to temp files (validates I/O before touching originals)
        let mut temp_files: Vec<(usize, &str, PathBuf, PathBuf)> =
            Vec::with_capacity(edit_results.len());
        for (edit_index, (path_str, target, result, content_unchanged)) in
            edit_results.iter().enumerate()
        {
            if *content_unchanged {
                continue;
            }
            let temp = temp_path_for(&target.write_path);
            if let Err(e) = stage_file_with_endings(
                &temp,
                &result.modified_content,
                target.line_ending,
                target.utf8_bom,
                target.metadata.as_ref(),
            ) {
                // Clean up temp files already written
                for (_, _, _, temp_path) in &temp_files {
                    remove_file_best_effort(temp_path);
                }
                return ToolCallResult::error(format!("File '{}': {}", path_str, e));
            }
            temp_files.push((edit_index, path_str, target.write_path.clone(), temp));
        }

        // Detect conflicts across the whole batch before the first commit.
        if let Err(error) = validate_targets_unchanged(
            edit_results.iter().map(|(path, target, _, _)| (*path, target)),
        ) {
            for (_, _, _, temp_path) in &temp_files {
                remove_file_best_effort(temp_path);
            }
            return ToolCallResult::error(error);
        }

        // Phase 3b: Commit staged files; each target is checked again immediately before commit.
        for (renamed, (edit_index, path_str, resolved, temp)) in temp_files.iter().enumerate() {
            let target = &edit_results[*edit_index].1;
            debug_assert_eq!(resolved, &target.write_path);
            let pending = begin_definition_edit(ctx, &target.logical_path);
            let commit = commit_staged_file(target, temp);
            if let Some((tracker, _reservation)) = pending
                && commit.as_ref().err().is_none_or(|error| error.committed)
            {
                record_definition_edit(ctx, &target.logical_path, &tracker);
            }
            if let Err(e) = commit {
                // Best-effort cleanup of remaining temp files
                for (_, _, _, temp_path) in &temp_files[renamed..] {
                    remove_file_best_effort(temp_path);
                }
                // Include the current file when its swap committed but recovery failed.
                // These files cannot be rolled back by this tool; surface them for recovery.
                let committed_count = renamed + usize::from(e.committed);
                let committed_files: Vec<String> = temp_files[..committed_count]
                    .iter()
                    .map(|(_, path, _, _)| (*path).to_string())
                    .collect();
                let committed_json = serde_json::to_string(&committed_files)
                    .unwrap_or_else(|_| "[]".to_string());
                return ToolCallResult::error(format!(
                    "File '{}': commit failed after {} of {} files committed: {}. \
                     Already-committed files cannot be rolled back. committedFiles: {}",
                    path_str, committed_count, temp_files.len(), e.message, committed_json
                ));
            }
        }

        // Phase 3c-pre: Post-write verification across the whole batch.
        // A failure here means an on-disk file diverged from the diff we are about
        // to return — surface it before the response goes out.
        for (path_str, target, result, content_unchanged) in &edit_results {
            if *content_unchanged {
                continue;
            }
            if let Err(e) = verify_written_file(
                &target.write_path,
                &result.modified_content,
                target.line_ending,
                target.utf8_bom,
            ) {
                return ToolCallResult::error(format!("File '{}': {}", path_str, e));
            }
        }
    }

    // ── Edit timing: capture before reindex ──
    let edit_elapsed_ms = edit_start.elapsed().as_secs_f64() * 1000.0;

    // Phase 3c: Sync reindex of all written files (only on real writes).
    // Batched into ONE call so the inverted-index write lock is held for ~1ms
    // for the whole batch, not N times. Outside-server-dir / wrong-ext / .git
    // files are filtered per-file and reported via per-file `skippedReason`.
    let server_extensions: Vec<String> = ctx.server_ext.split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let canonical_root = ctx.canonical_server_dir();
    let mut per_file_scope: Vec<SyncReindexScope> = Vec::with_capacity(edit_results.len());
    let mut content_eligible_paths: Vec<PathBuf> = Vec::new();
    let mut definition_eligible_paths: Vec<PathBuf> = Vec::new();
    let mut any_file_created_content_eligible = false;
    if !dry_run {
        for (_, target, _, content_unchanged) in &edit_results {
            if *content_unchanged {
                per_file_scope.push(SyncReindexScope::Skip("contentUnchanged"));
                continue;
            }
            let mut scope = classify_for_sync_reindex(
                &canonical_root,
                &server_extensions,
                &target.logical_path,
                ctx.respect_git_exclude,
            );
            let definition_eligibility =
                definition_path_eligibility(ctx, &target.logical_path);
            scope = constrain_definition_scope(
                scope,
                definition_eligibility,
                &target.logical_path,
                &server_extensions,
            );
            match scope {
                SyncReindexScope::Both => {
                    content_eligible_paths.push(target.logical_path.clone());
                    definition_eligible_paths.push(target.logical_path.clone());
                    if !target.file_existed {
                        any_file_created_content_eligible = true;
                    }
                }
                SyncReindexScope::ContentOnly => {
                    content_eligible_paths.push(target.logical_path.clone());
                    if !target.file_existed {
                        any_file_created_content_eligible = true;
                    }
                }
                SyncReindexScope::DefinitionsOnly => {
                    definition_eligible_paths.push(target.logical_path.clone());
                }
                SyncReindexScope::Skip(_) => {}
            }
            per_file_scope.push(scope);
        }
    } else {
        for _ in &edit_results { per_file_scope.push(SyncReindexScope::Both); }
    }
    let batch_stats = if !dry_run
        && (!content_eligible_paths.is_empty() || !definition_eligible_paths.is_empty())
    {
        Some(crate::mcp::watcher::reindex_paths_sync_scoped(
            &ctx.index,
            &ctx.def_index,
            &content_eligible_paths,
            &definition_eligible_paths,
            &[],
            &server_extensions,
        ))
    } else {
        None
    };
    if !dry_run && any_file_created_content_eligible {
        ctx.file_index_dirty.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // Every completed in-scope write batch invalidates continuation tokens;
    // autosave is needed only when this reindex attempt changed an index.
    if let Some(ref stats) = batch_stats {
        ctx.index_epoch.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if stats.content_updated > 0 || stats.def_updated > 0 {
            ctx.autosave_dirty.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    if let Some(ref stats) = batch_stats
        && stats.content_updated > 0
    {
        super::grep::schedule_trigram_rebuild_after_edit(ctx);
    }

    // Phase 4: Build response with per-file results
    let mut total_applied: usize = 0;
    let mut results_array = Vec::new();
    for (i, (path_str, target, result, content_unchanged)) in
        edit_results.iter().enumerate()
    {
        total_applied += result.applied;
        let result_hash = hash_bytes(&content_bytes(
            &result.modified_content,
            target.line_ending,
            target.utf8_bom,
        ));
        let mut file_result = json!({
            "path": path_str,
            "applied": result.applied,
            "linesAdded": result.lines_added,
            "linesRemoved": result.lines_removed,
            "newLineCount": result.new_line_count,
            // INSERT-after-EOF idiom hint: agents can read these values directly
            // from a previous response instead of guessing from stale state.
            "appendRangeHint": {
                "startLine": result.new_line_count + 1,
                "endLine": result.new_line_count,
            },
        });
        apply_line_ending_fields(&mut file_result, target, requested_line_ending, !*content_unchanged);
        file_result["sourceHash"] = json!(target.source_hash.as_deref());
        file_result["resultHash"] = json!(result_hash);
        if result.total_replacements > 0 {
            file_result["totalReplacements"] = json!(result.total_replacements);
        }
        if !result.skipped_details.is_empty() {
            file_result["skippedEdits"] = json!(result.skipped_details.len());
            file_result["skippedDetails"] = json!(result.skipped_details.iter().map(|s| {
                json!({
                    "editIndex": s.edit_index,
                    "search": s.search_text,
                    "reason": s.reason,
                })
            }).collect::<Vec<_>>());
        }
        if !result.per_edit_match_counts.is_empty() {
            file_result["editResults"] = json!(
                result.per_edit_match_counts.iter().enumerate()
                    .map(|(idx, &count)| json!({ "idx": idx, "matchCount": count }))
                    .collect::<Vec<_>>()
            );
        }

        if !result.warnings.is_empty() {
            file_result["warnings"] = json!(result.warnings);
        }
        if !result.brace_balance_warnings.is_empty() {
            file_result["braceBalanceWarnings"] = json!(result.brace_balance_warnings);
        }
        if !result.diff.is_empty() {
            file_result["diff"] = json!(result.diff);
        } else if let Some(note) = line_ending_only_diff(target, !*content_unchanged) {
            file_result["diff"] = json!(note);
        } else {
            file_result["diff"] = json!("(no changes)");
        }
        if !target.file_existed {
            file_result["fileCreated"] = json!(true);
        }
        if target.symlink_followed {
            file_result["symlinkFollowed"] = json!(true);
        }
        if !dry_run && !*content_unchanged && target.hard_link_broken() {
            file_result["hardLinkBroken"] = json!(true);
        }
        // Per-file write and sync-reindex outcome.
        if !dry_run && *content_unchanged {
            file_result["writeStatus"] = json!("unchanged");
            file_result["contentIndexUpdated"] = json!(false);
            file_result["defIndexUpdated"] = json!(false);
            file_result["fileListInvalidated"] = json!(false);
            file_result["reindexStatus"] = json!("skipped");
            file_result["reindexSkipReason"] = json!("contentUnchanged");
            file_result["skippedReason"] = json!("contentUnchanged");
        } else if !dry_run {
            file_result["writeStatus"] = json!("committed");
            match per_file_scope[i] {
                SyncReindexScope::Skip(reason) => {
                    file_result["contentIndexUpdated"] = json!(false);
                    file_result["defIndexUpdated"] = json!(false);
                    file_result["fileListInvalidated"] = json!(false);
                    file_result["reindexStatus"] = json!("skipped");
                    file_result["reindexSkipReason"] = json!(reason);
                    file_result["skippedReason"] = json!(reason); // deprecated alias
                }
                scope @ (SyncReindexScope::Both
                | SyncReindexScope::ContentOnly
                | SyncReindexScope::DefinitionsOnly) => {
                    let definition_pending = matches!(
                        scope,
                        SyncReindexScope::Both | SyncReindexScope::DefinitionsOnly
                    ) && batch_stats.as_ref().is_some_and(|stats| {
                        reindex_paths_contain(
                            &stats.def_pending_paths,
                            &target.logical_path,
                        )
                    });
                    file_result["reindexStatus"] = if definition_pending {
                        json!("pending")
                    } else {
                        json!("completed")
                    };
                    // Mirror the single-file path: derive `contentIndexUpdated`
                    // from the actual batch outcome, NOT from "we tried". When
                    // the content-index lock was poisoned, `reindex_paths_sync`
                    // returns `content_updated == 0` and sets
                    // `content_lock_poisoned = true` (surfaced via the
                    // batch-level `summary.reindexWarning`). Reporting `true`
                    // here would tell the caller "your edit landed in the
                    // index" while the warning says the opposite — caller-side
                    // staleness checks (e.g. follow-up `xray_grep` looking for
                    // the new symbol) would then be ignored.
                    file_result["contentIndexUpdated"] = json!(
                        matches!(scope, SyncReindexScope::Both | SyncReindexScope::ContentOnly)
                            && batch_stats.as_ref().is_some_and(|s| s.content_updated > 0)
                    );
                    file_result["defIndexUpdated"] = json!(
                        matches!(scope, SyncReindexScope::Both | SyncReindexScope::DefinitionsOnly)
                            && batch_stats.as_ref().is_some_and(|stats| {
                                reindex_paths_contain(
                                    &stats.def_updated_paths,
                                    &target.logical_path,
                                )
                            })
                    );
                    file_result["fileListInvalidated"] = json!(
                        matches!(scope, SyncReindexScope::Both | SyncReindexScope::ContentOnly)
                            && !target.file_existed
                    );
                }
            }
        }
        results_array.push(file_result);
    }

    let mut summary = json!({
        "filesEdited": edit_results.len(),
        "totalApplied": total_applied,
        "dryRun": dry_run,
        "searchTimeMs": (edit_elapsed_ms * 100.0).round() / 100.0,
    });
    if let Some(stats) = batch_stats {
        summary["reindexElapsedMs"] = json!(format!("{:.2}", stats.elapsed_ms));
        summary["reindexDetail"] = json!({
            "tokenizeMs": format!("{:.2}", stats.tokenize_ms),
            "contentLockWaitMs": format!("{:.2}", stats.content_lock_wait_ms),
            "contentUpdateMs": format!("{:.2}", stats.content_update_ms),
            "defLockWaitMs": format!("{:.2}", stats.def_lock_wait_ms),
            "defUpdateMs": format!("{:.2}", stats.def_update_ms),
        });
        if let Some(generation) = stats.definition_generation {
            summary["definitionGeneration"] = json!(generation);
        }
        if stats.content_lock_poisoned || stats.def_lock_poisoned {
            summary["reindexWarning"] = json!(
                "Index lock was poisoned — sync reindex partially failed; FS watcher will reconcile within 500ms."
            );
        } else if stats.def_update_pending {
            summary["reindexWarning"] = json!(
                "Definition inputs changed during both sync attempts; retry the edit or run xray_reindex_definitions."
            );
        }
    }

    let response = json!({
        "results": results_array,
        "summary": summary,
    });

    ToolCallResult::success(json_to_string(&response))
}

// ─── Path resolution ─────────────────────────────────────────────────

/// Resolve a file path: if absolute, use as-is; if relative, resolve from server_dir.
fn resolve_path(server_dir: &str, path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        Path::new(server_dir).join(p)
    }
}

// ─── Line ending detection ───────────────────────────────────────────

/// Returns true when content contains both CRLF and bare LF endings.
fn has_mixed_line_endings(content: &str) -> bool {
    let crlf_count = content.matches("\r\n").count();
    let bare_lf_count = content.matches('\n').count() - crlf_count;
    crlf_count > 0 && bare_lf_count > 0
}


/// Detect whether the file uses CRLF or LF line endings.
/// Returns "\r\n" for CRLF, "\n" for LF (default).
fn detect_line_ending(content: &str) -> &'static str {
    // Count CRLF vs bare LF
    let crlf_count = content.matches("\r\n").count();
    let lf_count = content.matches('\n').count();
    // bare LF = total LF - CRLF (each \r\n contains one \n)
    let bare_lf_count = lf_count - crlf_count;

    if crlf_count > bare_lf_count {
        "\r\n"
    } else {
        "\n"
    }
}

// ─── Mode A: Line-range operations ───────────────────────────────────

struct LineOperation {
    start_line: usize, // 1-based
    end_line: usize,   // 1-based, inclusive
    content: String,
    content_is_empty_line: bool,
}

fn parse_line_operations(ops_array: &[Value]) -> Result<Vec<LineOperation>, String> {
    let mut ops = Vec::with_capacity(ops_array.len());
    for (i, op) in ops_array.iter().enumerate() {
        let start_line = op.get("startLine")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| format!("operations[{}]: missing or invalid 'startLine'", i))? as usize;
        let end_line = op.get("endLine")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| format!("operations[{}]: missing or invalid 'endLine'", i))? as usize;
        let content = op.get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| format!("operations[{}]: missing or invalid 'content'", i))?
            .to_string();
        let content = normalize_crlf(&content);
        reject_nul_in_written_text(&content, &format!("operations[{}]: 'content'", i))?;

        if start_line == 0 {
            return Err(format!("operations[{}]: startLine must be >= 1", i));
        }

        ops.push(LineOperation {
            start_line,
            end_line,
            content,
            content_is_empty_line: false,
        });
    }
    Ok(ops)
}

/// Apply line-range operations bottom-up. Returns (new_lines, applied_count).
fn apply_line_operations(lines: &[&str], ops: Vec<LineOperation>) -> Result<(Vec<String>, usize), String> {
    // Mode A addressable line count must match `count_lines()` / human-editor
    // semantics so it agrees with `expectedLineCount` and `newLineCount`. The
    // raw `lines.len()` from `split('\n')` over-counts the trailing-newline
    // sentinel: `""` splits to `[""]` (len 1), `"\n"` splits to `["", ""]`
    // (len 2), `"a\n"` splits to `["a", ""]` (len 2). In every case where the
    // last element is empty AND the file is non-empty, that empty element is
    // the sentinel after the final `\n`, not an addressable line.
    //
    // Without this normalization a blank-line-only file (`"\n"`/`"\r\n"`) is
    // reported as `originalLineCount: 1` but `apply_line_operations` would
    // treat it as 2 addressable lines — REPLACE 1..2 / DELETE 2 would silently
    // succeed against a phantom second line. The earlier carve-out for `[""]`
    // closed only the empty-file case; this generalization closes the
    // blank-line-only case (and all higher line counts have always been
    // off-by-one in the same direction).
    //
    // INSERT mode (`startLine: 1, endLine: 0`) remains the canonical form for
    // writing into an empty/auto-created file and is unaffected.
    let line_count = if lines.last() == Some(&"") {
        lines.len().saturating_sub(1)
    } else {
        lines.len()
    };

    // Validate ranges
    for op in &ops {
        // For insert mode (endLine < startLine), startLine can be line_count + 1 (append after last line)
        if op.end_line >= op.start_line {
            // Replace/delete mode
            if line_count == 0 {
                let is_delete = op.content.is_empty() && !op.content_is_empty_line;
                return Err(format!(
                    "Cannot {} lines in empty file (0 lines). \
                     To write content into an empty (or auto-created) file, use INSERT mode: \
                     startLine: 1, endLine: 0, content: '...'",
                    if is_delete { "delete" } else { "replace" }
                ));
            }
            if op.start_line > line_count {
                return Err(format!(
                    "startLine {} out of range (file has {} lines). \
                     To append after the last line, pass startLine: {}, endLine: {} \
                     (INSERT mode at line N+1). \
                     To replace the last line, pass startLine: {}, endLine: {}.",
                    op.start_line,
                    line_count,
                    line_count + 1,
                    line_count,
                    line_count,
                    line_count,
                ));
            }
            if op.end_line > line_count {
                return Err(format!(
                    "endLine {} out of range (file has {} lines). \
                     To append after the last line, pass startLine: {}, endLine: {} \
                     (INSERT mode at line N+1).",
                    op.end_line,
                    line_count,
                    line_count + 1,
                    line_count,
                ));
            }
        } else {
            // Insert mode: startLine can be 1..=line_count+1
            if op.start_line > line_count + 1 {
                return Err(format!(
                    "startLine {} out of range for insert (file has {} lines, max insert position is {}). \
                     To append to end of file, pass startLine: {}, endLine: {} (INSERT mode at line N+1)",
                    op.start_line,
                    line_count,
                    line_count + 1,
                    line_count + 1,
                    line_count
                ));
            }
        }
    }

    // Sort by startLine descending (bottom-up)
    let mut sorted_ops: Vec<&LineOperation> = ops.iter().collect();
    sorted_ops.sort_by_key(|b| std::cmp::Reverse(b.start_line));

    // Check overlaps (after sorting descending)
    // sorted_ops[0] has highest startLine, sorted_ops[last] has lowest
    for i in 0..sorted_ops.len().saturating_sub(1) {
        let higher = sorted_ops[i];   // higher startLine
        let lower = sorted_ops[i + 1]; // lower startLine

        // Skip overlap check for insert operations (endLine < startLine)
        if higher.end_line < higher.start_line || lower.end_line < lower.start_line {
            continue;
        }

        // Check: the lower operation's endLine must be < higher operation's startLine
        if lower.end_line >= higher.start_line {
            return Err(format!(
                "Operations overlap at lines {}-{}",
                lower.start_line, higher.end_line
            ));
        }
    }

    let mut result: Vec<String> = lines.iter().map(|s| s.to_string()).collect();

    for op in &sorted_ops {
        let start = op.start_line - 1; // 0-based

        if op.end_line < op.start_line {
            // INSERT mode: insert content before startLine
            if op.content.is_empty() && !op.content_is_empty_line {
                continue; // empty insert = no-op
            }
            let new_lines: Vec<String> = op.content.split('\n').map(String::from).collect();
            for (i, line) in new_lines.iter().enumerate() {
                result.insert(start + i, line.clone());
            }
        } else if op.content.is_empty() && !op.content_is_empty_line {
            // DELETE mode: remove lines startLine..=endLine
            let end = op.end_line; // exclusive end for drain = endLine (1-based = 0-based + 1)
            result.drain(start..end);
        } else {
            // REPLACE mode: replace lines startLine..=endLine with content
            let end = op.end_line; // exclusive end for splice
            let new_lines: Vec<String> = op.content.split('\n').map(String::from).collect();
            result.splice(start..end, new_lines);
        }
    }

    Ok((result, ops.len()))
}

// ─── Mode B: Text-match edits ────────────────────────────────────────

/// Represents a single text edit operation.
/// Supports two modes:
/// - Search/replace: find `search` text and replace with `replace`
/// - Insert after/before: find anchor text and insert `content` after/before it
struct TextEdit {
    /// Text to search for (literal or regex). Used in search/replace mode.
    search: Option<String>,
    /// Replacement text. Used in search/replace mode.
    replace: Option<String>,
    /// Which occurrence to target. 0 = all occurrences.
    occurrence: usize,
    /// Anchor text to insert AFTER. Mutually exclusive with search/replace.
    insert_after: Option<String>,
    /// Anchor text to insert BEFORE. Mutually exclusive with search/replace.
    insert_before: Option<String>,
    /// Content to insert (used with insert_after/insert_before).
    content: Option<String>,
    /// Expected context near the search/anchor text (±5 lines). Safety check.
    expected_context: Option<String>,
    /// Abort when the actual match count differs.
    expected_match_count: Option<usize>,
    /// If true, skip this edit silently when search/anchor text is not found (instead of returning error).
    /// Useful with multi-file `paths` where not all files contain the target text.
    skip_if_not_found: bool,
}

/// Normalize CRLF line endings to LF in a string.
/// This ensures search text from JSON input matches LF-normalized file content.
fn normalize_crlf(s: &str) -> String {
    if s.contains("\r\n") {
        s.replace("\r\n", "\n")
    } else {
        s.to_string()
    }
}

/// Collapse runs of horizontal whitespace (spaces/tabs) to a single space per line.
/// Used for flexible whitespace comparison in expectedContext checks.
fn collapse_spaces(s: &str) -> String {
    s.lines()
        .map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            parts.join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Convert a literal search string to a flex-space regex pattern.
/// Each whitespace gap between non-whitespace tokens becomes `[ \t]+`,
/// and leading/trailing whitespace per line becomes `[ \t]*`.
/// This allows matching text with different amounts of horizontal whitespace.
///
/// Markdown table separator lines (e.g., `|---|---|`) are detected and handled
/// specially: dash counts become flexible while preserving column structure.
///
/// Example: `"| Issue | Count |"` becomes a pattern matching `"| Issue       | Count     |"`
/// Example: `"|---|---|"` matches `"|---------|-------------|"` (any dash count)
fn search_to_flex_pattern(search: &str) -> Option<String> {
    let lines: Vec<&str> = search.split('\n').collect();
    let mut pattern_parts: Vec<String> = Vec::new();
    let mut has_content = false;

    for line in &lines {
        if is_markdown_table_separator(line) {
            // Markdown table separator: flex dash/colon counts, preserve pipe structure
            has_content = true;
            let sep_pattern = flex_pattern_for_separator(line);
            pattern_parts.push(format!("[ \\t]*{}[ \\t]*", sep_pattern));
        } else {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.is_empty() {
                // Empty line: match zero or more horizontal whitespace
                pattern_parts.push("[ \\t]*".to_string());
            } else {
                has_content = true;
                let escaped_parts: Vec<String> = parts.iter()
                    .map(|p| regex::escape(p))
                    .collect();
                let flexed = escaped_parts.join("[ \\t]+");
                pattern_parts.push(format!("[ \\t]*{}[ \\t]*", flexed));
            }
        }
    }

    if !has_content {
        return None; // All-whitespace search — don't flex-match
    }

    Some(pattern_parts.join("\n"))
}

/// Check if a line is a markdown table separator (e.g., `|---|---|`, `|:---:|---:|`).
/// Returns true if all characters are from `{|, -, –, —, :, space, tab}` and the line
/// contains both at least one `|` and at least one dash-like character.
/// Recognizes en dash (–, U+2013) and em dash (—, U+2014) in addition to
/// hyphen-minus (-) to handle LLM/auto-formatting substitutions.
fn is_markdown_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let has_pipe = trimmed.contains('|');
    let has_dash = trimmed.chars().any(|c| matches!(c, '-' | '\u{2013}' | '\u{2014}'));
    let all_valid = trimmed.chars().all(|c| matches!(c, '|' | '-' | '\u{2013}' | '\u{2014}' | ':' | ' ' | '\t'));
    has_pipe && has_dash && all_valid
}

/// Generate a flex regex pattern for a markdown table separator line.
/// Preserves column count (number of `|` separators) but allows variable
/// dash/colon/space counts between pipes.
/// The character class includes en dash (–) and em dash (—) to handle
/// LLM/auto-formatting substitutions.
///
/// Example: `"|---------|-------------|"` → `"\\|[-–—: \\t]+\\|[-–—: \\t]+\\""`
fn flex_pattern_for_separator(line: &str) -> String {
    // Character class: hyphen-minus, en dash, em dash, colon, space, tab
    const DASH_CLASS: &str = "[-\\u{2013}\\u{2014}: \\t]+";

    let mut result = String::new();
    let mut in_dash_run = false;

    for ch in line.chars() {
        if ch == '|' {
            if in_dash_run {
                result.push_str(DASH_CLASS);
                in_dash_run = false;
            }
            result.push_str("\\|");
        } else if matches!(ch, '-' | '\u{2013}' | '\u{2014}' | ':' | ' ' | '\t') {
            in_dash_run = true;
            // Accumulate — will emit dash class when we hit next pipe or end
        }
    }
    // Handle trailing dash run (for lines like "---|---" without trailing pipe)
    if in_dash_run {
        result.push_str(DASH_CLASS);
    }

    result
}

/// Describe a byte for diagnostic messages (hex + human-readable name).
fn describe_byte(b: u8) -> String {
    match b {
        b' ' => format!("0x{:02X} (space)", b),
        b'\t' => format!("0x{:02X} (tab)", b),
        b'\n' => format!("0x{:02X} (newline)", b),
        b'\r' => format!("0x{:02X} (carriage return)", b),
        0xC2 => format!("0x{:02X} (possible non-breaking space start)", b),
        b if b.is_ascii_graphic() => format!("0x{:02X} ('{}')", b, b as char),
        b => format!("0x{:02X}", b),
    }
}

/// Type name of a JSON value for diagnostic messages — `"number"`, `"string"`,
/// `"boolean"`, `"null"`, `"array"`, `"object"`.
fn json_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Read a string field from an `edits[]` item. Returns `Ok(None)` if absent,
/// `Ok(Some(s))` if present and a string, `Err` if present but a different
/// type. Distinguishing "missing" from "wrong type" prevents the misleading
/// `'replace' provided without 'search'` message when the caller passed e.g.
/// `{"search": 123, "replace": "x"}`.
fn expect_string_field(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    i: usize,
) -> Result<Option<String>, String> {
    match obj.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(other) => Err(format!(
            "edits[{}]: '{}' must be a string, got {}",
            i,
            key,
            json_type_name(other)
        )),
    }
}

/// Same as [`expect_string_field`] for boolean fields (e.g. `skipIfNotFound`).
/// Critical: `.unwrap_or(false)` on a wrong-type bool would silently change
/// edit semantics (caller thinks `skipIfNotFound=true` is honoured, batch
/// fails atomically instead).
fn expect_bool_field(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    i: usize,
) -> Result<Option<bool>, String> {
    match obj.get(key) {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(other) => Err(format!(
            "edits[{}]: '{}' must be a boolean (true/false), got {}",
            i,
            key,
            json_type_name(other)
        )),
    }
}

/// Same as [`expect_string_field`] for `u64` fields (e.g. `occurrence`).
fn expect_u64_field(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    i: usize,
) -> Result<Option<u64>, String> {
    match obj.get(key) {
        None => Ok(None),
        Some(Value::Number(n)) => match n.as_u64() {
            Some(u) => Ok(Some(u)),
            None => Err(format!(
                "edits[{}]: '{}' must be a non-negative integer, got {}",
                i, key, n
            )),
        },
        Some(other) => Err(format!(
            "edits[{}]: '{}' must be a non-negative integer, got {}",
            i,
            key,
            json_type_name(other)
        )),
    }
}

fn parse_text_edits(edits_array: &[Value]) -> Result<Vec<TextEdit>, String> {
    let mut edits = Vec::with_capacity(edits_array.len());
    for (i, edit) in edits_array.iter().enumerate() {
        // Structural shape: each item must be a JSON object. Without this
        // up-front check, `edit.get(...)` returns None for every field on a
        // scalar/null/array payload and the caller falls into the misleading
        // "missing primary action field" branch — far from the real cause.
        let Some(obj) = edit.as_object() else {
            return Err(format!(
                "edits[{}]: each edit item must be a JSON object, got {}. \
                 Example: {{\"search\": \"old\", \"replace\": \"new\"}}",
                i,
                json_type_name(edit)
            ));
        };

        // Phase 1 (2026-04-27): silently rewrite alias keys (oldText/find/with/…)
        // to their canonical names so the caller does not pay a round-trip on
        // cross-tool muscle-memory misfires. Conflict between alias AND
        // canonical is still rejected — we never silently drop user data.
        let mut obj_owned = obj.clone();
        normalize_edit_field_aliases(&mut obj_owned, i)?;
        let obj = &obj_owned;

        // Validate edit-object keys: any unknown field after alias normalization
        // is a real typo / Mode-A leak — surface a targeted hint BEFORE per-mode
        // validation so the caller sees the precise cause instead of the generic
        // "missing or invalid 'search'" downstream message.
        if let Some(msg) = check_unknown_edit_object_fields(obj, i) {
            return Err(msg);
        }

        // Part A: Normalize CRLF in all text fields to match LF-normalized
        // file content. Type-strict accessors distinguish "missing" from
        // "present but wrong type" so the caller sees a targeted message
        // instead of the silent drop / misleading downstream error.
        let search = expect_string_field(obj, "search", i)?.map(|s| normalize_crlf(&s));
        let replace = expect_string_field(obj, "replace", i)?.map(|s| normalize_crlf(&s));
        if let Some(value) = replace.as_deref() {
            reject_nul_in_written_text(value, &format!("edits[{}]: 'replace'", i))?;
        }
        let insert_after = expect_string_field(obj, "insertAfter", i)?.map(|s| normalize_crlf(&s));
        let insert_before = expect_string_field(obj, "insertBefore", i)?.map(|s| normalize_crlf(&s));
        let content = expect_string_field(obj, "content", i)?.map(|s| normalize_crlf(&s));
        if let Some(value) = content.as_deref() {
            reject_nul_in_written_text(value, &format!("edits[{}]: 'content'", i))?;
        }
        let occurrence = expect_u64_field(obj, "occurrence", i)?.unwrap_or(0) as usize;
        let expected_context = expect_string_field(obj, "expectedContext", i)?.map(|s| normalize_crlf(&s));
        let expected_match_count = expect_u64_field(obj, "expectedMatchCount", i)?.map(|value| value as usize);
        let skip_if_not_found = expect_bool_field(obj, "skipIfNotFound", i)?.unwrap_or(false);

        let has_search_replace = search.is_some() || replace.is_some();
        let has_insert = insert_after.is_some() || insert_before.is_some();

        // Validate mutual exclusivity
        if has_search_replace && has_insert {
            return Err(format!(
                "edits[{}]: 'search'/'replace' and 'insertAfter'/'insertBefore' are mutually exclusive",
                i
            ));
        }

        if has_insert {
            // Insert mode validation
            if insert_after.is_some() && insert_before.is_some() {
                return Err(format!(
                    "edits[{}]: 'insertAfter' and 'insertBefore' are mutually exclusive",
                    i
                ));
            }
            if content.is_none() {
                return Err(format!(
                    "edits[{}]: 'content' is required when using 'insertAfter' or 'insertBefore'",
                    i
                ));
            }
            let anchor = insert_after.as_deref().or(insert_before.as_deref()).unwrap();
            if anchor.is_empty() {
                return Err(format!(
                    "edits[{}]: anchor text must not be empty",
                    i
                ));
            }
        } else if has_search_replace {
            // Search/replace mode validation — at least one of search/replace
            // is set, so the caller clearly intended this mode. Validate
            // both halves are present and non-empty.
            let search_str = search.as_deref()
                .ok_or_else(|| format!(
                    "edits[{}]: 'replace' provided without 'search'. Both fields are required for text replacement. \
                     Example: {{\"search\": \"old\", \"replace\": \"new\"}}",
                    i
                ))?;
            if replace.is_none() {
                return Err(format!(
                    "edits[{}]: 'search' provided without 'replace'. Both fields are required for text replacement. \
                     Example: {{\"search\": \"old\", \"replace\": \"new\"}}",
                    i
                ));
            }
            if search_str.is_empty() {
                return Err(format!("edits[{}]: 'search' must not be empty", i));
            }
        } else {
            // Neither mode signalled. After the unknown-field check above, this
            // means the edit-object is empty (or contained only meta-fields like
            // 'occurrence' / 'expectedContext'). Surface the full menu of forms
            // so the caller can pick one without round-tripping to xray_help.
            return Err(missing_edit_form_error_message(edit, i));
        }

        edits.push(TextEdit {
            search,
            replace,
            occurrence,
            insert_after,
            insert_before,
            content,
            expected_context,
            expected_match_count,
            skip_if_not_found,
        });
    }
    Ok(edits)
}


/// Suffix added to occurrence errors when the edit is not the first in the batch.
/// Explains that previous edits may have changed the content, reducing occurrence counts.
const SEQUENTIAL_EDIT_HINT: &str = ". Note: edits are applied sequentially — previous edits in the same request may have modified the content, reducing the occurrence count";

/// Result of the auto-retry anchor/search cascade (exact → strip WS → trim blanks → flex-space).
struct RetrySearchResult {
    /// Start positions of all matches found.
    positions: Vec<usize>,
    /// Match length for non-flex matches (same for all positions).
    match_len: usize,
    /// Per-match lengths when flex-space matching was used (lengths may differ).
    flex_match_lens: Option<Vec<usize>>,
    /// The search text that actually matched (may differ from original after trimming).
    effective_search: String,
    /// Compiled flex regex, if flex-space matching was used.
    flex_re: Option<Regex>,
    /// Warnings generated during the retry cascade.
    warnings: Vec<String>,
}

/// 2-step search cascade: exact match, then optional flex-space regex.
/// Used by both insert-anchor and literal search/replace modes.
///
/// `allow_flex_whitespace`: when `false`, step 2 (regex-based whitespace-collapsing match)
/// is skipped. Flex-space matching can silently match a semantically-different block
/// elsewhere in the file, so it is opt-in: enabled only when the caller supplies an
/// `expectedContext`, which validates ±5 lines around the match and rejects misfires.
///
/// Note: prior versions also retried with trailing-whitespace stripping (Step 2) and
/// blank-line trimming (Step 3). Those were removed in favour of explicit, diagnose-first
/// behaviour — silent retries masked semantic mismatches and led callers to write the
/// wrong bytes. Whitespace and blank-line drift now surfaces as a `Text not found`
/// error with a categorised `Nearest match` hint.
fn find_with_retry(
    content: &str,
    search_text: &str,
    edit_index: usize,
    label: &str,
    allow_flex_whitespace: bool,
) -> RetrySearchResult {
    let mut warnings = Vec::new();

    // Step 1: Exact match
    let mut positions = find_all_occurrences(content, search_text);
    let match_len = search_text.len();
    let effective_search = search_text.to_string();
    let mut flex_match_lens: Option<Vec<usize>> = None;
    let mut flex_re: Option<Regex> = None;

    // Step 2: Flex-space matching (collapse whitespace to regex).
    // Opt-in: only runs when caller passed allow_flex_whitespace=true (i.e. an
    // expectedContext is present to validate the match). Without that guard, the
    // regex can silently match a similar-looking block elsewhere in the file.
    if positions.is_empty()
        && allow_flex_whitespace
        && let Some(pattern) = search_to_flex_pattern(search_text)
            && let Ok(re) = Regex::new(&pattern) {
                let flex_results: Vec<(usize, usize)> = re.find_iter(content)
                    .map(|m| (m.start(), m.end() - m.start()))
                    .collect();
                if !flex_results.is_empty() {
                    warnings.push(format!(
                        "edits[{}]: {} matched with flexible whitespace (spaces collapsed) [fallbackApplied:flexWhitespace]",
                        edit_index, label
                    ));
                    positions = flex_results.iter().map(|&(s, _)| s).collect();
                    flex_match_lens = Some(flex_results.iter().map(|&(_, l)| l).collect());
                    flex_re = Some(re);
                }
            }

    RetrySearchResult {
        positions,
        match_len,
        flex_match_lens,
        effective_search,
        flex_re,
        warnings,
    }
}

/// Apply an insert-after or insert-before edit.
fn apply_insert(
    result: &mut String,
    edit: &TextEdit,
    edit_index: usize,
    strip_duplicate_bom: bool,
) -> Result<(usize, Option<SkippedEditDetail>, Vec<String>), String> {
    let anchor = edit.insert_after.as_deref()
        .or(edit.insert_before.as_deref())
        .unwrap();
    let insert_content = edit.content.as_deref().unwrap(); // validated in parse
    let is_after = edit.insert_after.is_some();

    let allow_flex = edit.expected_context.is_some();
    let search_result = find_with_retry(result, anchor, edit_index, "anchor", allow_flex);
    let warnings = search_result.warnings;

    if search_result.positions.is_empty() {
        if edit.skip_if_not_found {
            return Ok((0, Some(SkippedEditDetail {
                edit_index,
                search_text: truncate_for_display(anchor),
                reason: "anchor text not found".to_string(),
            }), warnings));
        }
        let hint = nearest_match_hint(result, anchor);
        let flex_hint = smart_search_not_found_hint(
            anchor, &hint, edit.expected_context.is_some(),
        );
        return Err(format!("Anchor text not found: \"{}\"{}{}", truncate_for_display(anchor), hint, flex_hint));
    }

    // Determine which occurrence to use
    let target_pos = match edit.occurrence {
        0 => search_result.positions[0],
        n => {
            if n > search_result.positions.len() {
                let hint = if edit_index > 0 { SEQUENTIAL_EDIT_HINT } else { "" };
                return Err(format!(
                    "Occurrence {} requested but anchor \"{}\" found only {} time(s){}",
                    n, search_result.effective_search, search_result.positions.len(), hint
                ));
            }
            search_result.positions[n - 1]
        }
    };

    // Compute actual match length for this occurrence (may differ with flex-space)
    let selected_idx = match edit.occurrence { 0 => 0, n => n - 1 };
    let selected_match_len = if let Some(ref lens) = search_result.flex_match_lens {
        lens[selected_idx]
    } else {
        search_result.match_len
    };

    // Check expectedContext if present
    if let Some(ref ctx_text) = edit.expected_context {
        check_expected_context(result, target_pos, selected_match_len, ctx_text)?;
    }

    let anchor_end = target_pos + selected_match_len;

    // Idempotency check: if the content we are about to insert already exists
    // adjacent to the anchor (same side we would insert on), skip the edit
    // instead of producing a duplicate. Protects against the common case where
    // an agent retries a multi-edit call after a partial success.
    if is_after {
        // Insert after: find end of the line containing the anchor, insert on next line
        let line_end = result[anchor_end..].find('\n')
            .map(|p| anchor_end + p)
            .unwrap_or(result.len());
        // Compare: would-be-inserted text starts with '\n' + insert_content.
        // If `result[line_end..]` already begins with that sequence, it's a duplicate.
        let insert_text = format!("\n{}", insert_content);
        if result[line_end..].starts_with(&insert_text) {
            return Ok((0, Some(SkippedEditDetail {
                edit_index,
                search_text: truncate_for_display(anchor),
                reason: "alreadyApplied: content already present after anchor".to_string(),
            }), warnings));
        }
        result.insert_str(line_end, &insert_text);
    } else {
        // Insert before: find start of the line containing the anchor, insert before it
        let line_start = result[..target_pos].rfind('\n')
            .map(|p| p + 1)
            .unwrap_or(0);
        let insert_text = format!("{}\n", insert_content);
        let already_applied_without_signature = strip_duplicate_bom
            && insert_content.strip_prefix('\u{feff}')
                .is_some_and(|content| result[..line_start] == format!("{content}\n"));
        if result[..line_start].ends_with(&insert_text) || already_applied_without_signature {
            return Ok((0, Some(SkippedEditDetail {
                edit_index,
                search_text: truncate_for_display(anchor),
                reason: "alreadyApplied: content already present before anchor".to_string(),
            }), warnings));
        }
        result.insert_str(line_start, &insert_text);
    }

    Ok((1, None, warnings))
}

/// Apply a regex-based search/replace edit.
fn apply_regex_replace(
    result: &mut String,
    edit: &TextEdit,
    edit_index: usize,
) -> Result<(usize, Option<SkippedEditDetail>, Vec<String>), String> {
    let search = edit.search.as_deref().unwrap();
    let replace = edit.replace.as_deref().unwrap();

    let re = Regex::new(search)
        .map_err(|e| format!("Invalid regex '{}': {}", search, e))?;
    let count = re.find_iter(result.as_str()).count();

    if count == 0 {
        if edit.skip_if_not_found {
            return Ok((0, Some(SkippedEditDetail {
                edit_index,
                search_text: truncate_for_display(search),
                reason: "regex pattern not found".to_string(),
            }), Vec::new()));
        }
        let hint = nearest_match_hint(result, search);
        let swap_hint = swap_or_already_applied_hint(result, replace);
        return Err(format!("Pattern not found: \"{}\"{}{}", truncate_for_display(search), hint, swap_hint));
    }

    if edit.occurrence > count {
        let hint = if edit_index > 0 { SEQUENTIAL_EDIT_HINT } else { "" };
        return Err(format!(
            "Occurrence {} requested but pattern \"{}\" found only {} time(s){}",
            edit.occurrence, search, count, hint
        ));
    }

    // Replace-all keeps the historical first-match context check.
    let context_match = edit.occurrence.saturating_sub(1);
    if let Some(ref ctx_text) = edit.expected_context
        && let Some(m) = re.find_iter(result.as_str()).nth(context_match) {
            check_expected_context(result, m.start(), m.len(), ctx_text)?;
        }

    let replacements = match edit.occurrence {
        0 => {
            let new_content = re.replace_all(result.as_str(), replace).to_string();
            *result = new_content;
            count
        }
        n => {
            let mut current = 0usize;
            let replace_str = replace.to_string();
            let new_content = re.replace_all(result.as_str(), |caps: &regex::Captures| {
                current += 1;
                if current == n {
                    // Use caps.expand() to avoid cascade bug where
                    // $0 expansion containing "$1" gets double-substituted
                    let mut out = String::new();
                    caps.expand(&replace_str, &mut out);
                    out
                } else {
                    caps[0].to_string()
                }
            }).to_string();
            *result = new_content;
            1
        }
    };

    Ok((replacements, None, Vec::new()))
}

/// Apply a literal (non-regex) search/replace edit with auto-retry cascade.
fn apply_literal_replace(
    result: &mut String,
    edit: &TextEdit,
    edit_index: usize,
) -> Result<(usize, Option<SkippedEditDetail>, Vec<String>), String> {
    let search = edit.search.as_deref().unwrap();
    let replace = edit.replace.as_deref().unwrap();

    let allow_flex = edit.expected_context.is_some();
    let search_result = find_with_retry(result, search, edit_index, "text", allow_flex);
    let warnings = search_result.warnings;
    let count = search_result.positions.len();

    if count == 0 {
        if edit.skip_if_not_found {
            return Ok((0, Some(SkippedEditDetail {
                edit_index,
                search_text: truncate_for_display(search),
                reason: "text not found".to_string(),
            }), warnings));
        }
        let hint = nearest_match_hint(result, search);
        let flex_hint = smart_search_not_found_hint(
            search, &hint, edit.expected_context.is_some(),
        );
        let swap_hint = swap_or_already_applied_hint(result, replace);
        return Err(format!("Text not found: \"{}\"{}{}{}", truncate_for_display(search), hint, flex_hint, swap_hint));
    }

    // Validate occurrence range BEFORE evaluating `expectedContext`. The
    // canonical "Occurrence N requested but text … found only M time(s)"
    // diagnostic is the more fundamental error: a caller who asked for
    // `occurrence: 99` against a text that only matches twice has the wrong
    // mental model of the file, and that signal must not be masked by an
    // `expectedContext` mismatch on the (clamped) first match.
    //
    // Earlier this check lived AFTER `check_expected_context`, with
    // `target_idx` clamped to 0 just to avoid an out-of-range panic — but if
    // the first match's surroundings happened to disagree with the supplied
    // context, the user got `Expected context …` instead of the canonical
    // occurrence error. The inline comment in the clamp explicitly promised
    // the canonical error would fire below; that promise is now actually kept.
    if edit.occurrence > count {
        let hint = if edit_index > 0 { SEQUENTIAL_EDIT_HINT } else { "" };
        let effective_search = if search_result.flex_re.is_some() {
            search.to_string()
        } else {
            search_result.effective_search.clone()
        };
        return Err(format!(
            "Occurrence {} requested but text \"{}\" found only {} time(s){}",
            edit.occurrence, effective_search, count, hint
        ));
    }

    // Check expectedContext against the position that will actually be
    // replaced. For `occurrence: 0` (replace-all) we still validate the first
    // match — the contract is "the user-supplied context must surround at
    // least one of the matches we're about to touch", and matching against
    // the first preserves the historical error message. For `occurrence: N`
    // (1-indexed nth-match), validate THAT match: otherwise a caller who
    // explicitly targets the second `Foo` with a context that disambiguates
    // it from the first `Foo` would see the gate fail on the first match's
    // surroundings and never reach their intended replacement.
    if let Some(ref ctx_text) = edit.expected_context {
        // Safe by construction: the `occurrence > count` guard above ensures
        // `target_idx` is in range. `occurrence == 0` (replace-all) maps to
        // the first match.
        let target_idx = if edit.occurrence == 0 { 0 } else { edit.occurrence - 1 };
        let target_len = if let Some(ref lens) = search_result.flex_match_lens {
            lens[target_idx]
        } else {
            search_result.match_len
        };
        check_expected_context(result, search_result.positions[target_idx], target_len, ctx_text)?;
    }

    // Apply replacement
    let replacements = if let Some(ref re) = search_result.flex_re {
        // Flex-space: use regex replacement with NoExpand (literal replacement)
        match edit.occurrence {
            0 => {
                let new_content = re.replace_all(result.as_str(), regex::NoExpand(replace)).to_string();
                *result = new_content;
                count
            }
            n => {
                // Range already validated above; n is in `1..=count` here.
                let mut current = 0usize;
                let replace_owned = replace.to_string();
                let new_content = re.replace_all(result.as_str(), |caps: &regex::Captures| {
                    current += 1;
                    if current == n {
                        replace_owned.clone()
                    } else {
                        caps[0].to_string()
                    }
                }).to_string();
                *result = new_content;
                1
            }
        }
    } else {
        // Literal replacement (steps 1-3)
        let effective_search = &search_result.effective_search;
        match edit.occurrence {
            0 => {
                let new_content = result.replace(effective_search.as_str(), replace);
                *result = new_content;
                count
            }
            n => {
                // Range already validated above; n is in `1..=count` here.
                let mut current = 0usize;
                let mut new_result = String::new();
                let mut remaining = result.as_str();
                while let Some(pos) = remaining.find(effective_search.as_str()) {
                    current += 1;
                    new_result.push_str(&remaining[..pos]);
                    if current == n {
                        new_result.push_str(replace);
                    } else {
                        new_result.push_str(effective_search);
                    }
                    remaining = &remaining[pos + effective_search.len()..];
                }
                new_result.push_str(remaining);
                *result = new_result;
                1
            }
        }
    };

    Ok((replacements, None, warnings))
}

type ApplyTextEditsResult = (String, usize, Vec<usize>, Vec<SkippedEditDetail>, Vec<String>);

/// Apply text edits sequentially. Returns (new_content, total_replacements, per_edit_counts, skipped_details, warnings).
fn apply_text_edits(
    content: &str,
    edits: &[TextEdit],
    is_regex: bool,
    strip_duplicate_bom: bool,
) -> Result<ApplyTextEditsResult, String> {
    let mut result = content.to_string();
    let mut total_replacements = 0;
    let mut per_edit_counts: Vec<usize> = Vec::with_capacity(edits.len());
    let mut skipped_details: Vec<SkippedEditDetail> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for (edit_index, edit) in edits.iter().enumerate() {
        let strip_bom_after_edit = strip_duplicate_bom
            && edit_writes_bom_at_start(&result, edit, edit_index, is_regex);
        let edit_result = if edit.insert_after.is_some() || edit.insert_before.is_some() {
            apply_insert(&mut result, edit, edit_index, strip_duplicate_bom)
        } else if is_regex {
            apply_regex_replace(&mut result, edit, edit_index)
        } else {
            apply_literal_replace(&mut result, edit, edit_index)
        };
        let (reps, skipped, mut edit_warnings) = match edit_result {
            Ok(result) => result,
            Err(error)
                if strip_duplicate_bom
                    && edit_query_starts_with_bom(edit)
                    && is_not_found_error(&error) =>
            {
                return Err(format!(
                    "{error} If the leading U+FEFF is the file BOM, omit it; xray_edit searches BOM-free text."
                ));
            }
            Err(error) => return Err(error),
        };
        if strip_bom_after_edit {
            result = result
                .strip_prefix('\u{feff}')
                .unwrap_or(&result)
                .to_string();
        }

        if let Some(expected) = edit.expected_match_count
            && reps != expected
        {
            return Err(format!(
                "edits[{edit_index}]: expectedMatchCount is {expected}, but edit matched {reps}"
            ));
        }

        total_replacements += reps;
        per_edit_counts.push(reps);
        if let Some(s) = skipped {
            skipped_details.push(s);
        }
        warnings.append(&mut edit_warnings);
    }

    Ok((result, total_replacements, per_edit_counts, skipped_details, warnings))
}

fn edit_writes_bom_at_start(
    result: &str,
    edit: &TextEdit,
    edit_index: usize,
    is_regex: bool,
) -> bool {
    if result.starts_with('\u{feff}') {
        return false;
    }

    let writes_bom = if edit.insert_before.is_some() {
        edit.content.as_deref().is_some_and(|content| content.starts_with('\u{feff}'))
    } else if edit.insert_after.is_some() {
        false
    } else {
        edit.replace.as_deref().is_some_and(|replace| replace.starts_with('\u{feff}'))
    };
    if !writes_bom {
        return false;
    }

    let occurrence_index = edit.occurrence.saturating_sub(1);
    if let Some(anchor) = edit.insert_before.as_deref() {
        let search_result = find_with_retry(
            result,
            anchor,
            edit_index,
            "anchor",
            edit.expected_context.is_some(),
        );
        return search_result
            .positions
            .get(occurrence_index)
            .is_some_and(|&target_pos| !result[..target_pos].contains('\n'));
    }

    if edit.insert_after.is_some() {
        return false;
    }

    let Some(search) = edit.search.as_deref() else {
        return false;
    };
    let target_pos = if is_regex {
        Regex::new(search)
            .ok()
            .and_then(|re| re.find_iter(result).nth(occurrence_index).map(|m| m.start()))
    } else {
        find_with_retry(
            result,
            search,
            edit_index,
            "text",
            edit.expected_context.is_some(),
        )
        .positions
        .get(occurrence_index)
        .copied()
    };
    target_pos == Some(0)
}

fn edit_query_starts_with_bom(edit: &TextEdit) -> bool {
    edit.search.as_deref().is_some_and(|search| search.starts_with('\u{feff}'))
        || edit.insert_after.as_deref().is_some_and(|anchor| anchor.starts_with('\u{feff}'))
        || edit.insert_before.as_deref().is_some_and(|anchor| anchor.starts_with('\u{feff}'))
}

fn is_not_found_error(error: &str) -> bool {
    error.starts_with("Text not found:")
        || error.starts_with("Pattern not found:")
        || error.starts_with("Anchor text not found:")
}

/// Find all occurrences of a literal string, returning their start positions.
fn find_all_occurrences(haystack: &str, needle: &str) -> Vec<usize> {
    let mut positions = Vec::new();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        positions.push(start + pos);
        start += pos + needle.len();
    }
    positions
}

/// Check that expectedContext text exists within ±5 lines of the match position.
fn check_expected_context(content: &str, match_pos: usize, _match_len: usize, expected: &str) -> Result<(), String> {
    // Find line number of the match
    let match_line = content[..match_pos].matches('\n').count();

    // Collect all lines
    let lines: Vec<&str> = content.split('\n').collect();

    // Define context window: ±5 lines around the match
    let start_line = match_line.saturating_sub(5);
    let end_line = (match_line + 5).min(lines.len().saturating_sub(1));

    // Build context string from the window
    let context_window: String = lines[start_line..=end_line].join("\n");

    if !context_window.contains(expected) {
        // Flex-space fallback: collapse whitespace in both and retry
        let collapsed_window = collapse_spaces(&context_window);
        let collapsed_expected = collapse_spaces(expected);
        if !collapsed_window.contains(&collapsed_expected) {
            return Err(format!(
                "Expected context \"{}\" not found near match at line {} (checked lines {}-{})",
                expected, match_line + 1, start_line + 1, end_line + 1
            ));
        }
    }

    Ok(())
}

// ─── Nearest match hint ──────────────────────────────────────────────

/// Truncate a string for display in error messages.
fn truncate_for_display(s: &str) -> String {
    if s.len() <= NEAREST_MATCH_MAX_DISPLAY_LEN {
        s.to_string()
    } else {
        format!("{}…", &s[..s.floor_char_boundary(NEAREST_MATCH_MAX_DISPLAY_LEN)])
    }
}

/// 256-bin byte histogram of `s`. Used by [`histogram_intersection`] for the
/// cheap O(N) prefilter that gates the expensive Myers diff in
/// [`find_nearest_match`].
fn byte_histogram(s: &str) -> [u32; 256] {
    let mut h = [0u32; 256];
    for &b in s.as_bytes() {
        h[b as usize] = h[b as usize].saturating_add(1);
    }
    h
}

/// Multiset intersection size of `profile` and the byte-bag of `window`.
/// This is a mathematical upper bound on the LCS length used by Myers char
/// similarity when window and search are of comparable size — see
/// `NEAREST_MATCH_PREFILTER_RATIO`.
fn histogram_intersection(profile: &[u32; 256], window: &str) -> u32 {
    let mut win = [0u32; 256];
    for &b in window.as_bytes() {
        win[b as usize] = win[b as usize].saturating_add(1);
    }
    (0..256)
        .map(|i| profile[i].min(win[i]))
        .sum()
}

/// A single nearest-match candidate located inside a file. Carried
/// out of `find_nearest_match` so multiple downstream hint builders
/// (`nearest_match_hint`, swap-detection) can re-use one similarity scan.
struct NearestMatch {
    /// 1-based line number where the candidate starts.
    line: usize,
    /// Char-level similarity in `0.0..=1.0` (output of `similar::TextDiff`).
    similarity: f32,
    /// The actual on-disk text of the candidate (single line or sliding window).
    text: String,
}

/// Locate the nearest matching line / multi-line window in `content` for
/// `search_text`. Pure scan — returns the raw candidate without formatting,
/// so callers can emit error hints, run swap detection, or both off one pass.
///
/// Algorithm:
/// - Single-line search: compare against each line with char-level similarity.
/// - Multi-line search: sliding window of N lines, joined and compared.
/// - Skips files > `NEAREST_MATCH_MAX_FILE_SIZE` (500 KB) for performance.
///
/// Per-window guards (added 2026-05-03 after the 5-min CHANGELOG.md hang;
/// see docs/bug-reports/bug-report_xray-unbounded-work-hot-paths_2026-05-03.md):
/// 1. Cheap O(window) byte-bag prefilter — drops windows that cannot reach the
///    minimum similarity floor before the expensive Myers diff runs.
/// 2. Hard work-cell budget (`NEAREST_MATCH_WORK_BUDGET`) on cumulative Myers
///    DP cells — bounds wall-clock independent of input shape. When the
///    budget is exhausted the scan breaks early; whatever `best` was already
///    found is still returned (subject to the existing similarity floor).
fn find_nearest_match(content: &str, search_text: &str) -> Option<NearestMatch> {
    if content.len() > NEAREST_MATCH_MAX_FILE_SIZE {
        return None;
    }

    let search_lines: Vec<&str> = search_text.split('\n').collect();
    let search_line_count = search_lines.len();
    let content_lines: Vec<&str> = content.split('\n').collect();

    if content_lines.is_empty() || search_text.is_empty() {
        return None;
    }

    // Pre-compute the byte-bag profile and the search-side char count
    // (constants for this call). The per-window threshold depends on window
    // CHAR length and is computed inside the loop — see
    // `NEAREST_MATCH_PREFILTER_RATIO` doc comment for the formula and review
    // finding #2 (and its re-review) for why byte length is unsafe with
    // non-ASCII input.
    let search_profile = byte_histogram(search_text);
    let search_chars_count = search_text.chars().count();

    let mut best = NearestMatch { line: 0, similarity: 0.0, text: String::new() };
    let mut work_used: usize = 0;

    if search_line_count <= 1 {
        for (i, line) in content_lines.iter().enumerate() {
            // (1) Cheap prefilter: byte-bag intersection upper-bounds char-LCS,
            //     which upper-bounds ratio. Threshold uses CHAR counts — see
            //     NEAREST_MATCH_PREFILTER_RATIO docs for the soundness proof.
            let line_chars = line.chars().count();
            let prefilter_min = ((search_chars_count + line_chars)
                .saturating_mul(NEAREST_MATCH_PREFILTER_RATIO)
                / 200) as u32;
            if histogram_intersection(&search_profile, line) < prefilter_min {
                continue;
            }
            // (2) Hard work-cell budget across the whole scan.
            let cells = search_text.len().saturating_mul(line.len());
            if work_used.saturating_add(cells) > NEAREST_MATCH_WORK_BUDGET {
                break;
            }
            work_used = work_used.saturating_add(cells);
            let ratio = similar::TextDiff::from_chars(search_text, line).ratio();
            if ratio > best.similarity {
                best = NearestMatch { line: i + 1, similarity: ratio, text: (*line).to_string() };
            }
        }
    } else if content_lines.len() >= search_line_count {
        // Reuse a single window buffer across iterations to avoid ~N⋅L bytes
        // of allocator churn (which is the dominant cost on Windows debug
        // builds under parallel test load — ~5× slowdown observed).
        let mut window = String::with_capacity(search_text.len() + search_line_count);
        for i in 0..=(content_lines.len() - search_line_count) {
            window.clear();
            for (offset, line) in content_lines[i..i + search_line_count].iter().enumerate() {
                if offset > 0 {
                    window.push('\n');
                }
                window.push_str(line);
            }
            // (1) Cheap prefilter (char-length aware — see
            //     NEAREST_MATCH_PREFILTER_RATIO docs for soundness on
            //     non-ASCII input, regression caught in re-review).
            let window_chars = window.chars().count();
            let prefilter_min = ((search_chars_count + window_chars)
                .saturating_mul(NEAREST_MATCH_PREFILTER_RATIO)
                / 200) as u32;
            if histogram_intersection(&search_profile, &window) < prefilter_min {
                continue;
            }
            // (2) Hard work-cell budget.
            let cells = search_text.len().saturating_mul(window.len());
            if work_used.saturating_add(cells) > NEAREST_MATCH_WORK_BUDGET {
                break;
            }
            work_used = work_used.saturating_add(cells);
            let ratio = similar::TextDiff::from_chars(search_text, window.as_str()).ratio();
            if ratio > best.similarity {
                best = NearestMatch { line: i + 1, similarity: ratio, text: window.clone() };
            }
        }
    }

    if best.similarity < NEAREST_MATCH_MIN_SIMILARITY as f32 {
        return None;
    }
    Some(best)
}

/// Find the nearest matching line/window in `content` for the given `search_text`.
/// Returns a hint string to append to the error message, or empty string if no good match.
fn nearest_match_hint(content: &str, search_text: &str) -> String {
    let Some(best) = find_nearest_match(content, search_text) else {
        return String::new();
    };
    format_nearest_match_hint(&best, search_text)
}

/// Format an already-located `NearestMatch` into the human-readable hint
/// suffix appended to `Text/Anchor/Pattern not found` errors. Pure formatter
/// so the same scan result feeds both the standard hint and swap detection.
fn format_nearest_match_hint(best: &NearestMatch, search_text: &str) -> String {
    let pct = (best.similarity * 100.0).round() as u32;
    let display_text = truncate_for_display(&best.text);

    // Phase 1 / AC-2 (2026-04-27): for multi-line, lengthy, structurally-close
    // mismatches, a unified diff is far more actionable than the single-byte
    // "First difference at byte N" hint — the byte hint pinpoints ONE delta
    // even when six lines differ. Gates on (search.lines() >= 3 AND
    // len > 80 AND 0.80 <= sim < 1.0) so single-line / tiny / exact-match
    // cases keep the existing terser format.
    let use_unified_diff = best.text.lines().count() >= 3
        && search_text.len() > 80
        && best.similarity >= NEAREST_MATCH_BYTE_DIFF_THRESHOLD
        && best.similarity < 1.0;

    if use_unified_diff {
        let diff = similar::TextDiff::from_lines(best.text.as_str(), search_text)
            .unified_diff()
            .context_radius(1)
            .header("file content", "your search")
            .to_string();
        let lines: Vec<&str> = diff.lines().collect();
        // Cap at 20 lines for readability inside MCP error messages — beyond
        // that the diff stops being a hint and starts being noise. The
        // truncation footer ("… (N more lines)") signals the cut so the
        // caller knows to inspect the file directly.
        let truncated = if lines.len() > 20 {
            format!("{}\n\u{2026} ({} more lines)", lines[..20].join("\n"), lines.len() - 20)
        } else {
            lines.join("\n")
        };
        return format!(
            ". Nearest match at line {} (similarity {}%). Unified diff (file \u{2192} search):\n{}",
            best.line, pct, truncated
        );
    }

    // Part C: When similarity is high enough (≥ NEAREST_MATCH_BYTE_DIFF_THRESHOLD),
    // add byte-level diff diagnostic plus a category tag for common drift classes.
    let byte_diff_hint = if best.similarity >= NEAREST_MATCH_BYTE_DIFF_THRESHOLD {
        let byte_hint = byte_level_diff_hint(search_text, &best.text);
        let category = detect_diff_category(search_text, &best.text);
        if !category.is_empty() && !byte_hint.is_empty() {
            format!("{} (category: {})", byte_hint, category)
        } else if !category.is_empty() {
            format!(". Diff category: {}", category)
        } else {
            byte_hint
        }
    } else {
        String::new()
    };

    // Part D: When similarity is very high (≥ 90%), append the FULL actual
    // text from the file (up to 800 bytes). This lets the LLM copy-paste
    // the exact content into its corrected `search` without having to
    // re-read the file or guess at whitespace/punctuation differences.
    // Gate on raw float (not rounded pct) to avoid the 89.5%→90% rounding band.
    let actual_content_hint = if best.similarity >= 0.90 {
        let cap = 800;
        if best.text.len() <= cap {
            format!(" Actual content (copy-pastable): `{}`", best.text)
        } else {
            format!(
                " Actual content (truncated to {} bytes): `{}`",
                cap,
                &best.text[..best.text.floor_char_boundary(cap)]
            )
        }
    } else {
        String::new()
    };

    format!(
        ". Nearest match at line {} (similarity {}%): \"{}\"{}{}",
        best.line, pct, display_text, byte_diff_hint, actual_content_hint
    )
}

/// Detect the classic search↔replace swap (and the closely-related
/// "already-applied" idempotent retry). Triggered when the text the caller
/// supplied as `replace` already appears verbatim in the file — strong
/// evidence that either (a) the two fields are inverted, or (b) the edit
/// was already applied in a previous batch.
///
/// Phase 1 follow-up (2026-04-27): switched from O(N·L) fuzzy similarity
/// (`find_nearest_match` + `≥0.97` threshold) to O(N+L) exact substring
/// (`str::contains`). The fuzzy variant added ~7s per failed edit on
/// 100KB+ files (each call ran the full diff scan, on top of the pre-existing
/// `nearest_match_hint` scan that runs on the same path). Exact substring
/// covers the realistic swap and idempotent-retry shapes; near-miss cases
/// (1–2 char drift in `replace_text`) no longer trigger the targeted swap
/// phrasing — a narrow, intentional regression vs the fuzzy variant. The
/// common case where `search_text` (not `replace_text`) has 1–2-char drift
/// is still surfaced via `nearest_match_hint`, which runs on the same path
/// at the broader 0.80 similarity threshold. Locked in by
/// `test_swap_hint_silent_for_near_miss_replace_text`.
///
/// Returns an empty string if `replace_text` is shorter than
/// [`MIN_REPLACE_LEN_FOR_SWAP_HINT`] (avoiding noise on trivial substrings
/// like `"x"` or `"//"`) or no exact match exists.
fn swap_or_already_applied_hint(content: &str, replace_text: &str) -> &'static str {
    if replace_text.len() < MIN_REPLACE_LEN_FOR_SWAP_HINT {
        return "";
    }
    if !content.contains(replace_text) {
        return "";
    }
    ". Hint: the text you put in `replace` already appears in the file. \
     Most likely either (a) you swapped `search` and `replace` \
     (the `search` field must contain text CURRENTLY in the file = OLD; \
     `replace` is what to write = NEW), or (b) this edit was already applied \
     in a previous batch — set `skipIfNotFound: true` to make it idempotent."
}



/// Pick the most useful hint to append to a `Text not found` /
/// `Anchor text not found` error, given the user's `search`, the formatted
/// `nearest_match_hint`, and whether `expectedContext` was supplied.
///
/// Priority order (highest-confidence first):
/// 1. `search` contains a Rust/JSON-style escape literal (`\u{...}` or
///    `\xNN`). The contract is that `search` bytes are taken verbatim, so
///    these escapes never get interpreted. The legacy `expectedContext`
///    hint is unrelated and misleads callers into pasting the same broken
///    escape with one extra parameter.
/// 2. `near_hint` shows `First difference at byte 0:` AND `search` starts
///    with leading whitespace (space or tab). This catches the
///    "copied an indented block one column off" failure where the user's
///    boundary line has whitespace the file at that offset does not.
///    `expectedContext` cannot fix this either — it's a ±5-line safety
///    check, not a fuzzy matcher.
/// 3. Fallback: the existing `expectedContext` hint, only if the caller
///    didn't already pass one.
///
/// Returns an empty string when no hint should be appended.
fn smart_search_not_found_hint(
    search: &str,
    near_hint: &str,
    has_expected_context: bool,
) -> &'static str {
    // (1) Literal escape sequences. Cheap textual check — no parsing.
    // `\u{` is unambiguous: it is the only escape form that can encode
    // non-ASCII characters in Rust source, so its appearance in a
    // verbatim `search` string is almost certainly a misuse. We do NOT
    // detect `\xNN` here — Rust's `\xNN` only encodes ASCII bytes
    // (0x00..0x7F), so it is never the right tool for the typographic
    // (em-dash etc.) case the hint targets, and detecting it produced
    // false positives on legitimate path-like input (`C:\x86\toolchain`).
    if search.contains("\\u{") {
        return ". Tip: 'search' is taken verbatim — \\u{...} is NOT \
                interpreted. Pass actual UTF-8 characters instead \
                (e.g., the literal '—' for U+2014).";
    }
    // (2) Boundary-whitespace mismatch at byte 0. The nearest_match_hint
    // already computed the byte-diff position; we re-use its formatted
    // marker text so we don't need to refactor the return type. This is a
    // narrow heuristic — it only fires when there's a high-similarity
    // nearest match AND the user's search starts with whitespace AND the
    // diff is at the very first byte.
    if near_hint.contains("First difference at byte 0:")
        && (search.starts_with(' ') || search.starts_with('\t'))
    {
        return ". Tip: leading whitespace in 'search' doesn't match the file at \
                byte 0 — trim the first line of your `search`, or use \
                insertAfter/insertBefore with a unique anchor.";
    }
    // (3) Legacy fallback.
    if !has_expected_context {
        return ". Hint: pass `expectedContext` to enable flexible-whitespace fallback matching";
    }
    ""
}

/// Generate a byte-level diff hint showing the first difference between two strings.
/// Used when similarity is ≥99% to help identify invisible whitespace differences.
fn byte_level_diff_hint(search: &str, found: &str) -> String {
    let search_bytes = search.as_bytes();
    let found_bytes = found.as_bytes();

    // Find first different byte
    for (i, (s, f)) in search_bytes.iter().zip(found_bytes.iter()).enumerate() {
        if s != f {
            return format!(
                ". First difference at byte {}: search has {}, file has {}",
                i, describe_byte(*s), describe_byte(*f)
            );
        }
    }

    // If one is a prefix of the other
    if search_bytes.len() != found_bytes.len() {
        let shorter = search_bytes.len().min(found_bytes.len());
        if search_bytes.len() > found_bytes.len() {
            let extra_byte = search_bytes[shorter];
            return format!(
                ". Search text is {} byte(s) longer than file text. Extra content starts with {}",
                search_bytes.len() - found_bytes.len(), describe_byte(extra_byte)
            );
        } else {
            let extra_byte = found_bytes[shorter];
            return format!(
                ". File text is {} byte(s) longer than search text. Extra content starts with {}",
                found_bytes.len() - search_bytes.len(), describe_byte(extra_byte)
            );
        }
    }

    // Identical bytes — shouldn't happen if we got here, but be safe
    String::new()
}

/// Categorise the difference between `search` (what the caller passed) and `found`
/// (the nearest match in the file). Returns one of:
///   - `"crlfVsLf"`               — line-ending normalisation would make them equal
///   - `"leadingOrTrailingBlankLines"` — surrounding `\n` padding differs
///   - `"trailingWhitespace"`       — only trailing spaces/tabs per line differ
///   - `"unicodeConfusable"`        — only NBSP, en/em-dash, or smart quotes differ
///   - `""`                        — no recognised category (or strings identical)
///
/// The first matching category wins. The detector is conservative: any byte
/// difference outside the relevant equivalence class disqualifies the category.
fn detect_diff_category(search: &str, found: &str) -> &'static str {
    if search == found {
        return "";
    }

    // 1. CRLF vs LF: stripping all '\r' from both makes them equal,
    //    and at least one side actually has a '\r'.
    let s_no_cr: String = search.chars().filter(|&c| c != '\r').collect();
    let f_no_cr: String = found.chars().filter(|&c| c != '\r').collect();
    if s_no_cr == f_no_cr && (search.contains('\r') || found.contains('\r')) {
        return "crlfVsLf";
    }

    // 2. Leading/trailing blank lines: trimming '\n' and '\r' on both ends
    //    makes them equal. Stripping both characters keeps this branch line-
    //    ending agnostic so CRLF drift like "\r\nfoo\r\n" vs "foo\r\n" is
    //    classified correctly. Pure LF↔CRLF mismatch is already handled by the
    //    crlfVsLf branch above and therefore never reaches this point.
    if search.trim_matches(|c: char| c == '\n' || c == '\r')
        == found.trim_matches(|c: char| c == '\n' || c == '\r')
    {
        return "leadingOrTrailingBlankLines";
    }

    // 3. Trailing whitespace per line: rstrip [ \t] from each line on both sides
    //    makes them equal.
    let rstrip_per_line = |s: &str| -> String {
        s.split('\n')
            .map(|line| line.trim_end_matches([' ', '\t']))
            .collect::<Vec<_>>()
            .join("\n")
    };
    if rstrip_per_line(search) == rstrip_per_line(found) {
        return "trailingWhitespace";
    }

    // 4. Unicode confusables: NBSP, en/em-dash, smart quotes.
    //    If folding all confusables to their ASCII counterparts on BOTH sides
    //    makes the strings equal, classify accordingly.
    let fold_confusables = |s: &str| -> String {
        s.chars()
            .map(|c| match c {
                '\u{00A0}' => ' ',     // NBSP
                '\u{2013}' | '\u{2014}' => '-', // en-dash, em-dash
                '\u{2018}' | '\u{2019}' => '\'', // single smart quotes
                '\u{201C}' | '\u{201D}' => '"', // double smart quotes
                other => other,
            })
            .collect()
    };
    if fold_confusables(search) == fold_confusables(found) {
        return "unicodeConfusable";
    }

    ""
}

// ─── Diff generation ─────────────────────────────────────────────────

/// Compute brace-balance delta warnings between original and modified
/// content. Returns one warning per disagreeing pair class (`{}`, `()`,
/// `[]`). Empty Vec when all three pairs are balanced (the common case).
///
/// The check is intentionally crude: it counts raw bytes, ignoring
/// strings, comments, and char literals. That makes it correct for
/// **delta** comparison (a brace that exists identically in both
/// pre- and post-edit cancels out) and dirt-cheap to compute.
///
/// Caveat: an edit that adds AND removes the same number of
/// counter-balanced braces (e.g. moves a block to a different scope)
/// has delta = 0 and won't fire. That is the deliberate trade-off —
/// false positives on Python/Markdown/SQL would be unacceptable.
fn brace_balance_warnings(original: &str, modified: &str) -> Vec<String> {
    let pairs: [(u8, u8, &str); 3] = [
        (b'{', b'}', "curly"),
        (b'(', b')', "round"),
        (b'[', b']', "square"),
    ];
    let mut out = Vec::new();
    for &(open, close, name) in &pairs {
        let count_b = |s: &str, b: u8| s.as_bytes().iter().filter(|&&c| c == b).count() as isize;
        let d_open = count_b(modified, open) - count_b(original, open);
        let d_close = count_b(modified, close) - count_b(original, close);
        if d_open != d_close {
            out.push(format!(
                "{} brace count drifted asymmetrically: \
                 '{}' delta = {:+}, '{}' delta = {:+}. \
                 If this was unintended (most common cause: search \
                 included a closer that replace omitted), the file may \
                 no longer compile — verify with cargo build / linter.",
                name,
                open as char, d_open,
                close as char, d_close,
            ));
        }
    }
    out
}

/// Prose / markup file extensions where round/square/curly braces in the
/// content are NOT structural — parens in English text ("(see X)", "e.g. ..."),
/// markdown emphasis, etc. — and `brace_balance_warnings` would only generate
/// false positives. Keep `.html`/`.xml` OUT of this list: they routinely host
/// inline JS/templates where braces ARE structural.
fn is_prose_extension(path_str: &str) -> bool {
    const PROSE_EXTS: &[&str] = &["md", "markdown", "txt", "rst", "adoc", "asciidoc"];
    std::path::Path::new(path_str)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let lower = e.to_ascii_lowercase();
            PROSE_EXTS.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

/// Generate a unified diff between original and modified content.
///
/// Bounded for both wall-clock and response size:
/// - Files where `max(orig_lines, modified_lines) > UNIFIED_DIFF_MAX_LINES`
///   skip the line-Myers DP entirely and return a short marker. Authoritative
///   counts (`lines_added`, `lines_removed`, `new_line_count`) live on the
///   response object — the inline diff is a convenience, not a contract.
/// - Files within the line cap but whose rendered diff exceeds
///   `UNIFIED_DIFF_MAX_BYTES` are truncated at the cap with a footer marker.
fn render_bounded_unified_diff<'a>(
    path: &str,
    diff: &similar::TextDiff<'a, 'a, 'a, str>,
    source_lines: usize,
) -> String {
    let mut formatter = diff.unified_diff();
    formatter.context_radius(3);
    let total_hunks = formatter.iter_hunks().count();
    let total_diff_lines = formatter
        .iter_hunks()
        .map(|hunk| hunk.iter_changes().count())
        .sum::<usize>();
    let mut output = format!("--- a/{path}\n+++ b/{path}\n");
    let mut rendered_hunks = 0;
    let mut rendered_lines = 0;

    let hunks_to_render = total_hunks.min(UNIFIED_DIFF_MAX_RENDERED_HUNKS);
    'hunks: for (hunk_index, hunk) in formatter
        .iter_hunks()
        .take(hunks_to_render)
        .enumerate()
    {
        let remaining_lines = UNIFIED_DIFF_MAX_RENDERED_LINES - rendered_lines;
        let remaining_hunks = hunks_to_render - hunk_index;
        let hunk_budget = remaining_lines / remaining_hunks;
        if hunk_budget == 0 {
            break;
        }

        let header = format!("{}\n", hunk.header());
        if output.len() + header.len() + UNIFIED_DIFF_FOOTER_RESERVE_BYTES
            > UNIFIED_DIFF_MAX_BYTES
        {
            break;
        }
        output.push_str(&header);
        rendered_hunks += 1;

        let (hunk_line_count, delete_count, insert_count, equal_count) = hunk
            .iter_changes()
            .fold((0, 0, 0, 0), |(total, deleted, inserted, equal), change| {
                match change.tag() {
                    similar::ChangeTag::Delete => (total + 1, deleted + 1, inserted, equal),
                    similar::ChangeTag::Insert => (total + 1, deleted, inserted + 1, equal),
                    similar::ChangeTag::Equal => (total + 1, deleted, inserted, equal + 1),
                }
            });
        let equal_budget = if hunk_line_count > hunk_budget {
            equal_count.min(6).min(hunk_budget / 4)
        } else {
            0
        };
        let changed_budget = hunk_budget - equal_budget;
        let (delete_budget, insert_budget) = match (delete_count > 0, insert_count > 0) {
            (true, true) => (changed_budget / 2, changed_budget - changed_budget / 2),
            (true, false) => (changed_budget, 0),
            (false, true) => (0, changed_budget),
            (false, false) => (0, 0),
        };
        let mut deleted = 0;
        let mut inserted = 0;
        let mut equal = 0;
        let mut last_rendered_index = None;

        for (change_index, change) in hunk.iter_changes().enumerate() {
            let selected = hunk_line_count <= hunk_budget
                || match change.tag() {
                    similar::ChangeTag::Delete if deleted < delete_budget => {
                        deleted += 1;
                        true
                    }
                    similar::ChangeTag::Insert if inserted < insert_budget => {
                        inserted += 1;
                        true
                    }
                    similar::ChangeTag::Equal if equal < equal_budget => {
                        equal += 1;
                        true
                    }
                    _ => false,
                };
            if !selected {
                continue;
            }

            let value = change.value();
            let gap_marker = if last_rendered_index
                .map_or(change_index > 0, |previous| change_index > previous + 1)
            {
                "# ... diff lines omitted within hunk ...\n"
            } else {
                ""
            };
            let missing_newline_bytes = if value.ends_with('\n') {
                0
            } else {
                UNIFIED_DIFF_MISSING_NEWLINE_HINT.len()
            };
            let required = gap_marker.len() + 1 + value.len() + missing_newline_bytes;
            if output.len() + required + UNIFIED_DIFF_FOOTER_RESERVE_BYTES
                > UNIFIED_DIFF_MAX_BYTES
            {
                break 'hunks;
            }
            output.push_str(gap_marker);
            output.push(match change.tag() {
                similar::ChangeTag::Equal => ' ',
                similar::ChangeTag::Delete => '-',
                similar::ChangeTag::Insert => '+',
            });
            output.push_str(value);
            if !value.ends_with('\n') {
                output.push_str(UNIFIED_DIFF_MISSING_NEWLINE_HINT);
            }
            rendered_lines += 1;
            last_rendered_index = Some(change_index);
        }
    }

    let omitted_lines = total_diff_lines.saturating_sub(rendered_lines);
    let footer = format!(
        "# diff bounded: file has {source_lines} lines; rendered {rendered_lines} of \
         {total_diff_lines} diff lines across {rendered_hunks} of {total_hunks} hunks; \
         omitted {omitted_lines} diff lines. Bounded diff output is not patch-applicable and does \
         not indicate edit status; use dryRun/writeStatus for the outcome. Authoritative counts: \
         linesAdded / linesRemoved / newLineCount. Re-run dryRun on a narrower \
         range to inspect omitted changes.\n"
    );
    debug_assert!(footer.len() <= UNIFIED_DIFF_FOOTER_RESERVE_BYTES);
    output.push_str(&footer);
    output
}

fn generate_unified_diff(path: &str, original: &str, modified: &str) -> String {
    if original == modified {
        return String::new();
    }

    let orig_lines = original.lines().count();
    let modified_lines = modified.lines().count();
    let max_lines = orig_lines.max(modified_lines);
    if max_lines > UNIFIED_DIFF_MAX_LINES {
        let mut config = similar::TextDiff::configure();
        config.timeout(UNIFIED_DIFF_TIMEOUT);
        let diff = config.diff_lines(original, modified);
        return render_bounded_unified_diff(path, &diff, max_lines);
    }

    let diff = similar::TextDiff::from_lines(original, modified)
        .unified_diff()
        .header(&format!("a/{}", path), &format!("b/{}", path))
        .to_string();
    if diff.len() > UNIFIED_DIFF_MAX_BYTES {
        let prefix_budget = UNIFIED_DIFF_MAX_BYTES - UNIFIED_DIFF_FOOTER_RESERVE_BYTES;
        let cut = diff.floor_char_boundary(prefix_budget);
        let footer = format!(
            "\n# diff truncated: rendered diff is {} bytes, exceeds UNIFIED_DIFF_MAX_BYTES ({}). \
             This is a payload cap, not an edit-status signal; it does not limit edit size. \
             Use dryRun/writeStatus for the outcome. Authoritative counts: linesAdded / linesRemoved / \
             newLineCount. The portion of the \
             diff above is the leading {} bytes; the remainder was discarded. To inspect the \
             tail, re-run `dryRun: true` on a narrower line range.",
            diff.len(),
            UNIFIED_DIFF_MAX_BYTES,
            cut,
        );
        debug_assert!(footer.len() <= UNIFIED_DIFF_FOOTER_RESERVE_BYTES);
        return format!("{}{}", &diff[..cut], footer);
    }
    diff
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod tests;