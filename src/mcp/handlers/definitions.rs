//! xray_definitions handler: AST-based code definition search.
//!
//! The main entry point is [`handle_xray_definitions`], which orchestrates:
//! 1. Argument parsing ([`parse_definition_args`])
//! 2. Mode dispatch (audit / containsLine / normal search)
//! 3. Index-based candidate collection ([`collect_candidates`])
//! 4. Entry-level filtering ([`apply_entry_filters`])
//! 5. Code stats filtering ([`apply_stats_filters`])
//! 6. Sorting ([`sort_results`])
//! 7. Output formatting ([`format_search_output`])

use std::borrow::Cow;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::mcp::protocol::ToolCallResult;
use crate::definitions::{
    AngularTemplateSource, CodeStats, DefinitionEntry, DefinitionIndex, DefinitionKind,
    StaticValue,
};
use crate::ContentIndex;
use crate::mcp::lock_order;

use super::utils::{add_collection_accounting, attach_definition_index_result_status, attach_page_status, best_match_tier, build_page_status, build_result_status, continuation_token, inject_body_into_obj, inject_branch_warning, inject_index_degraded, json_to_string, name_similarity, parse_page_request_with_workspace, read_enum_string_opt, read_string, PageRequest};
use super::HandlerContext;
use super::advisory_hints::value_source_hint;
use super::file_scope::{intersect_sorted_candidate_ids, ResolvedFileScope};

// XML on-demand parsing lives in `super::xml_on_demand` behind the `lang-xml`
// feature flag. `definitions.rs` only re-exports `DefinitionSearchArgs` to that
// module; the handler itself is invoked via `xml_on_demand::try_intercept` in
// `handle_xray_definitions`.

/// Closed enum of accepted `sortBy` field names for `xray_definitions`.
///
/// MUST stay in sync with the `match field { ... }` arms in [`get_sort_value`].
/// Drift-guard: `test_all_sort_fields_drift_guard` pins the slice and asserts
/// each entry resolves through `get_sort_value` against a representative input.
pub(crate) const ALL_SORT_FIELDS: &[&str] = &[
    "cyclomaticComplexity",
    "cognitiveComplexity",
    "maxNestingDepth",
    "paramCount",
    "returnCount",
    "callCount",
    "lambdaCount",
    "lines",
];

// ─── Parsed arguments struct ─────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BodyTarget {
    pub source_hash: String,
    pub start_line: u32,
    pub end_line: u32,
}

/// Parsed and validated arguments for the xray_definitions tool.
/// Extracted from raw JSON [`Value`] by [`parse_definition_args`].
#[derive(Debug, Clone)]
pub(crate) struct DefinitionSearchArgs {
    pub original_args: Value,
    pub name_filter: Option<String>,
    pub kind_filter: Option<String>,
    pub attribute_filter: Option<String>,
    pub base_type_filter: Option<String>,
    pub base_type_transitive: bool,
    pub file_filter: Option<String>,
    pub parent_filter: Option<String>,
    pub contains_line: Option<u32>,
    pub use_regex: bool,
    pub max_results: usize,
    pub include_body: bool,
    pub include_doc_comments: bool,
    pub max_body_lines: usize,
    pub max_total_body_lines: usize,
    pub body_line_start: Option<u32>,
    pub body_line_end: Option<u32>,
    pub body_target: Option<BodyTarget>,
    pub audit: bool,
    pub audit_min_bytes: u64,
    pub cross_validate: bool,
    // Code stats
    pub sort_by: Option<String>,
    pub min_complexity: Option<u16>,
    pub min_cognitive: Option<u16>,
    pub min_nesting: Option<u8>,
    pub param_count: Option<u8>,
    pub min_params: Option<u8>,
    pub min_returns: Option<u8>,
    pub min_calls: Option<u16>,
    pub include_code_stats: bool,
    // Cross-index enrichment
    pub include_usage_count: bool,
    pub exact_name_only: bool,
    pub auto_correct: bool,
    pub exclude_patterns: super::utils::ExcludePatterns,
    pub file_filter_terms: Option<Vec<String>>,
    pub parent_filter_terms: Option<Vec<String>>,
    /// Raw `file=["X","Y"]` array entries WITHOUT lowercasing or slash
    /// normalization. Always populated (empty when no `file` filter set).
    /// Used by single-file code paths (XML on-demand parsing, containsLine
    /// substring match) that need to open or echo the original path. The
    /// derived `file_filter_terms` is normalized for index-side substring
    /// matching and MUST NOT be used as a real filesystem path on case-
    /// sensitive filesystems.
    pub file_filter_raw: Vec<String>,
}

impl DefinitionSearchArgs {
    /// Returns true if sorting or any code stats filter is active.
    pub fn has_stats_filter(&self) -> bool {
        self.sort_by.is_some()
            || self.min_complexity.is_some()
            || self.min_cognitive.is_some()
            || self.min_nesting.is_some()
            || self.param_count.is_some()
            || self.min_params.is_some()
            || self.min_returns.is_some()
            || self.min_calls.is_some()
    }
}

// ─── Argument parsing ────────────────────────────────────────────────

/// Parse and validate arguments from raw JSON into [`DefinitionSearchArgs`].
///
/// Returns `Err(message)` for validation failures (invalid containsLine, invalid sortBy).
fn parse_definition_args(args: &Value) -> Result<DefinitionSearchArgs, String> {
    // List-shaped params (`name`, `kind`, `file`, `parent`) accept array<string>
    // per the 2026-04-25 list-params migration. Internally they remain stored as
    // comma-joined `Option<String>` so existing downstream split-based consumers
    // (kind/name/file/parent filtering throughout this module) continue to work
    // unchanged. Cleanup of those splits is tracked separately.
    //
    // ACCEPTED TRADE-OFF: a literal `,` inside an array entry will still be
    // split by downstream consumers because the join+split bridge is lossy.
    // This is acceptable for these specific keys:
    //   - `kind`: closed enum (no commas possible).
    //   - `name`, `parent`: identifier-like values (commas illegal in target-
    //     language identifiers).
    //   - `file`: paths COULD theoretically contain `,` but it is rare; the
    //     follow-up cleanup that removes the comma-split downstream is the
    //     proper fix and is tracked as a separate task.
    //
    // `attribute` and `baseType` stay single-value strings (semantic single-
    // value, not lists).
    let names = super::utils::read_string_array(args, "name")?;
    let name_filter = if names.is_empty() { None } else { Some(names.join(",")) };
    let kinds = super::utils::read_kind_array(args)?;
    let kind_filter = if kinds.is_empty() { None } else { Some(kinds.join(",")) };
    let attribute_filter = read_string(args, "attribute")?;
    let base_type_filter = read_string(args, "baseType")?;
    let base_type_transitive = args.get("baseTypeTransitive").and_then(|v| v.as_bool()).unwrap_or(false);
    let files = super::utils::read_string_array(args, "file")?;
    let file_filter_raw = files.clone();
    let file_filter = if files.is_empty() { None } else { Some(files.join(",")) };
    let parents = super::utils::read_string_array(args, "parent")?;
    let parent_filter = if parents.is_empty() { None } else { Some(parents.join(",")) };

    let contains_line = match args.get("containsLine") {
        Some(v) if v.is_i64() || v.is_u64() => {
            match v.as_i64() {
                Some(n) if n < 1 => return Err(
                    format!("containsLine must be >= 1, got {}", n)
                ),
                Some(n) => Some(n as u32),
                None => None,
            }
        }
        _ => None,
    };

    let use_regex = args.get("regex").and_then(|v| v.as_bool()).unwrap_or(false);
    let max_results = args.get("maxResults")
        .and_then(|v| v.as_u64())
        .unwrap_or(100) as usize;
    let exclude_dir: Vec<String> = args.get("excludeDir")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    let include_doc_comments = args.get("includeDocComments").and_then(|v| v.as_bool()).unwrap_or(false);
    let include_body = args.get("includeBody").and_then(|v| v.as_bool()).unwrap_or(false)
        || include_doc_comments; // includeDocComments implies includeBody
    let max_body_lines = args.get("maxBodyLines").and_then(|v| v.as_u64()).unwrap_or(100) as usize;
    let max_total_body_lines = args.get("maxTotalBodyLines").and_then(|v| v.as_u64()).unwrap_or(500) as usize;
    let body_line_start = args.get("bodyLineStart").and_then(|v| v.as_u64()).map(|v| v as u32);
    let body_line_end = args.get("bodyLineEnd").and_then(|v| v.as_u64()).map(|v| v as u32);
    let audit = args.get("audit").and_then(|v| v.as_bool()).unwrap_or(false);
    let audit_min_bytes = args.get("auditMinBytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(500);
    let cross_validate = args.get("crossValidate").and_then(|v| v.as_bool()).unwrap_or(false);

    // Code stats parameters
    let sort_by = read_enum_string_opt(args, "sortBy", ALL_SORT_FIELDS)?;
    // DEF-H-006: validate numeric ranges instead of silently truncating with `as`.
    // Pre-fix `args.get("minNesting") = 300` became `Some(44_u8)` because `300_u64
    // as u8 == 44`, returning misleading results that looked legitimate. Now any
    // out-of-range value is rejected with a clear error.
    fn parse_bounded_u16(args: &Value, key: &str) -> Result<Option<u16>, String> {
        match args.get(key).and_then(|v| v.as_u64()) {
            Some(v) => u16::try_from(v)
                .map(Some)
                .map_err(|_| format!("{key} must be 0..={} (got {v})", u16::MAX)),
            None => Ok(None),
        }
    }
    fn parse_bounded_u8(args: &Value, key: &str) -> Result<Option<u8>, String> {
        match args.get(key).and_then(|v| v.as_u64()) {
            Some(v) => u8::try_from(v)
                .map(Some)
                .map_err(|_| format!("{key} must be 0..={} (got {v})", u8::MAX)),
            None => Ok(None),
        }
    }
    let min_complexity = parse_bounded_u16(args, "minComplexity")?;
    let min_cognitive = parse_bounded_u16(args, "minCognitive")?;
    let min_nesting = parse_bounded_u8(args, "minNesting")?;
    let param_count = args.get("paramCount").map(|value| {
        value.as_u64()
            .and_then(|count| u8::try_from(count).ok())
            .filter(|count| *count < u8::MAX)
            .ok_or_else(|| "paramCount must be an integer in 0..=254; 255 is a saturated index count".to_string())
    }).transpose()?;
    if param_count.is_some() && (contains_line.is_some() || audit) {
        return Err("paramCount is a search filter and cannot be combined with containsLine or audit".to_string());
    }
    let min_params = parse_bounded_u8(args, "minParams")?;
    let min_returns = parse_bounded_u8(args, "minReturns")?;
    let min_calls = parse_bounded_u16(args, "minCalls")?;

    // Compute derived fields
    let has_stats = sort_by.is_some()
        || min_complexity.is_some()
        || min_cognitive.is_some()
        || min_nesting.is_some()
        || param_count.is_some()
        || min_params.is_some()
        || min_returns.is_some()
        || min_calls.is_some();

    let include_code_stats = args.get("includeCodeStats").and_then(|v| v.as_bool()).unwrap_or(false)
        || has_stats;

    let include_usage_count = args.get("includeUsageCount").and_then(|v| v.as_bool()).unwrap_or(false);
    let exact_name_only = args.get("exactNameOnly").and_then(|v| v.as_bool()).unwrap_or(false);
    let auto_correct = args.get("autoCorrect").and_then(|v| v.as_bool()).unwrap_or(true);

    let body_target = args.get("bodyTarget").map(|value| {
        serde_json::from_value::<BodyTarget>(value.clone()).map_err(|error| format!("Invalid bodyTarget: {error}"))
    }).transpose()?;
    if let Some(target) = &body_target {
        let valid_hash = target.source_hash.strip_prefix("sha256:")
            .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
        if !valid_hash || target.start_line == 0 || target.end_line < target.start_line {
            return Err("bodyTarget requires a sha256 sourceHash and a valid definition line range".to_string());
        }
        if files.len() != 1 || names.len() != 1 || !exact_name_only || !include_body
            || contains_line.is_some() || audit || use_regex
            || args.get("offset").is_some() || args.get("continuationToken").is_some()
        {
            return Err("bodyTarget requires one file, one exact name, includeBody=true, and no containsLine, audit, regex, or list cursor".to_string());
        }
    }

    // Pre-compute filter patterns to avoid per-item allocations
    let exclude_patterns = super::utils::ExcludePatterns::from_dirs(&exclude_dir);
    let file_filter_terms = file_filter.as_ref().map(|ff| {
        ff.split(',')
            .map(|s| s.trim().replace('\\', "/").to_lowercase())
            .filter(|s| !s.is_empty())
            .collect::<Vec<String>>()
    });
    let parent_filter_terms = parent_filter.as_ref().map(|pf| {
        pf.split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect::<Vec<String>>()
    });

    Ok(DefinitionSearchArgs {
        original_args: args.clone(),
        name_filter,
        kind_filter,
        attribute_filter,
        base_type_filter,
        base_type_transitive,
        file_filter,
        parent_filter,
        contains_line,
        use_regex,
        max_results,
        include_body,
        include_doc_comments,
        max_body_lines,
        max_total_body_lines,
        body_line_start,
        body_line_end,
        body_target,
        audit,
        audit_min_bytes,
        cross_validate,
        sort_by,
        min_complexity,
        min_cognitive,
        min_nesting,
        param_count,
        min_params,
        min_returns,
        min_calls,
        include_code_stats,
        include_usage_count,
        exact_name_only,
        auto_correct,
        exclude_patterns,
        file_filter_terms,
        parent_filter_terms,
        file_filter_raw,
    })
}

// ─── Kind priority ───────────────────────────────────────────────────

/// Returns 0 for type-level definitions (class, interface, enum, struct, record),
/// 1 for everything else. Used as a tiebreaker in relevance ranking.
fn kind_priority(kind: &DefinitionKind) -> u8 {
    match kind {
        DefinitionKind::Class
        | DefinitionKind::Interface
        | DefinitionKind::Enum
        | DefinitionKind::Struct
        | DefinitionKind::Record => 0,
        _ => 1,
    }
}

// ─── Main entry point (orchestrator) ─────────────────────────────────

#[cfg(feature = "lang-xml")]
fn paginate_xml_on_demand_result(
    result: ToolCallResult,
    args: &DefinitionSearchArgs,
    page_request: &PageRequest,
) -> ToolCallResult {
    if result.is_error {
        return result;
    }
    let Some(content) = result.content.first() else {
        return result;
    };
    let Ok(mut output) = serde_json::from_str::<Value>(&content.text) else {
        return result;
    };
    let total = output
        .get("summary")
        .and_then(|summary| summary.get("totalResults"))
        .and_then(Value::as_u64)
        .and_then(|total| usize::try_from(total).ok())
        .or_else(|| output.get("definitions").and_then(Value::as_array).map(Vec::len))
        .unwrap_or(0);
    let Some(definitions) = output.get_mut("definitions").and_then(Value::as_array_mut) else {
        return result;
    };
    let offset = page_request.offset.min(definitions.len());
    definitions.drain(..offset);
    if args.max_results > 0 && definitions.len() > args.max_results {
        definitions.truncate(args.max_results);
    }
    let returned = definitions.len();
    let mut body = super::utils::BodyAccounting::default();
    if args.include_body {
        for entry in definitions {
            body.add(entry);
        }
    }
    if let Some(summary) = output.get_mut("summary") {
        summary["returned"] = json!(returned);
        summary["totalResults"] = json!(total);
        if args.include_body {
            if let Some(summary) = summary.as_object_mut() {
                summary.remove("totalBodyLinesAvailable");
            }
            body.attach_summary(summary);
        }
    }
    let mut result_status = build_definitions_result_status(args, page_request, returned, total, &body);
    result_status["safeForExactSemantics"] = json!(false);
    ToolCallResult::success(json_to_string(&super::utils::attach_result_status(output, result_status)))
}


pub(crate) fn handle_xray_definitions(ctx: &HandlerContext, args: &Value) -> ToolCallResult {
    let def_index = match &ctx.def_index {
        Some(idx) => idx,
        None => return ToolCallResult::error(
            "Definition index not available. Start server with --definitions flag.".to_string()
        ),
    };

    // LOCK ORDER (see docs/concurrency.md §"Lock Ordering Contract"):
    // acquire ctx.index (content) BEFORE ctx.def_index. Held for the
    // duration of this handler so inner helpers can read content through
    // the pre-acquired guard without re-entering the content lock, which
    // would be undefined for std::sync::RwLock on the same thread.
    //
    // A poisoned content lock is non-fatal here: the def-index handler
    // can still answer queries that do not need content enrichment.
    // `content_read` / `def_read` are RAII-instrumented: drop auto-
    // releases both the real RwLock guard and the lock-order counter.
    let content_guard = lock_order::content_read(&ctx.index);
    let content_idx: Option<&ContentIndex> = content_guard.as_deref();

    let index = match lock_order::def_read(def_index) {
        Ok(idx) => idx,
        Err(e) => {
            return ToolCallResult::error(format!(
                "Failed to acquire definition index lock: {}",
                e
            ));
        }
    };

    let search_start = Instant::now();

    // 1. Parse and validate arguments
    let parsed = match parse_definition_args(args) {
        Ok(a) => a,
        Err(msg) => return ToolCallResult::error(msg),
    };
    let page_request = match parse_page_request_with_workspace(
        ctx, "xray_definitions", args, can_auto_summary(&parsed),
    ) {
        Ok(request) => request,
        Err(message) => return ToolCallResult::error(message),
    };
    if page_request.requested {
        if parsed.audit {
            return ToolCallResult::error(
                "offset and continuationToken are not supported with audit=true".to_string(),
            );
        }
        if parsed.contains_line.is_some() {
            return ToolCallResult::error(
                "offset and continuationToken are not supported with containsLine".to_string(),
            );
        }
    }

    // 2. Audit mode — early return
    if parsed.audit {
        return handle_audit_mode(&index, &parsed, ctx);
    }

    // 2b. XML on-demand: intercept XML file requests before index-based logic.
    // See `super::xml_on_demand::try_intercept` for the contract — it returns
    // `Some(result)` iff the request is XML-shaped AND something the on-demand
    // parser can answer (containsLine or name filter).
    //
    // `&index.files` is passed so that on-demand can fall back to path-
    // component-aligned suffix resolution against the file index when the
    // user gives a basename / partial path that does not exist verbatim
    // under server_dir. See `todo_2026-04-25_definitions-file-suffix-matching.md`.
    #[cfg(feature = "lang-xml")]
    {
        let mut xml_args = parsed.clone();
        let xml_page_query = parsed.contains_line.is_none() && parsed.name_filter.is_some();
        if xml_page_query {
            xml_args.max_results = if parsed.max_results == 0 {
                usize::MAX
            } else {
                page_request.offset.saturating_add(parsed.max_results)
            };
        }
        if let Some(result) = super::xml_on_demand::try_intercept(
            &xml_args,
            search_start,
            ctx,
            &index.files,
        ) {
            if parsed.param_count.is_some() {
                return ToolCallResult::error("paramCount is not supported for XML definitions".to_string());
            }
            return if xml_page_query {
                paginate_xml_on_demand_result(result, &parsed, &page_request)
            } else {
                result
            };
        }
    }

    // 3. ContainsLine mode — early return
    if let Some(line_num) = parsed.contains_line {
        return handle_contains_line_mode(&index, &parsed, line_num, search_start, ctx, content_idx);
    }

    // 4. Resolve definition-local file scope once, then intersect it with
    // candidates from the secondary indexes before materializing entries.
    let file_scope = parsed.file_filter_terms.as_ref()
        .map(|_| ResolvedDefinitionFileScope::resolve(&index, &parsed));
    let candidate_selection = match collect_candidates_in_scope(
        &index,
        &parsed,
        file_scope.as_ref(),
    ) {
        Ok(result) => result,
        Err(msg) => return ToolCallResult::error(msg),
    };
    let scope_telemetry = file_scope.as_ref().map(|scope| DefinitionScopeTelemetry {
        candidate_definitions_before_file_scope: candidate_selection.before_file_scope,
        candidate_definitions_after_file_scope: candidate_selection.indices.len(),
        scope_files: scope.file_count(),
        scope_resolution_duration: scope.resolution_duration,
        diagnostic: scope.diagnostic.clone(),
    });
    let candidates = candidate_selection.indices;
    let def_to_term = candidate_selection.def_to_term;

    // 5. Apply entry-level filters (parent, excludeDir). File membership was
    // already applied by definition ID, so do not normalize paths per candidate.
    let mut results = apply_entry_filters_in_scope(
        &index,
        &candidates,
        &parsed,
        file_scope.is_some(),
    );

    // 6. Apply code stats filters
    let stats_info = match apply_stats_filters(&index, &mut results, &parsed) {
        Ok(info) => info,
        Err(msg) => return ToolCallResult::error(msg),
    };

    let total_results = results.len();
    if parsed.body_target.is_some() && total_results != 1 {
        return ToolCallResult::error(json_to_string(&json!({
            "error": {"code": "body_target_changed", "message": "Body target is missing, excluded, or ambiguous; restart the symbol lookup."}
        })));
    }

    // 6a. Auto-correction: if 0 results, try kind/name correction before generating hints
    if total_results == 0
        && !file_scope.as_ref().is_some_and(|scope| scope.files.is_empty())
        && let Some(corrected_result) = attempt_auto_correction(
            &index,
            &parsed,
            search_start,
            ctx,
            content_idx,
            &page_request,
        ) {
            return corrected_result;
        }

    // 7. Compute term breakdown (before truncation)
    let term_breakdown = compute_term_breakdown(&results, &def_to_term, &parsed);

    // 8. Sort results
    sort_results(&mut results, &index, &parsed);

    // 9. Auto-summary: if results won't fit AND it's a broad query, return grouped summary
    if !page_request.requested && should_auto_summary(&parsed, total_results) {
        return build_auto_summary_with_scope(
            &index,
            &results,
            &parsed,
            search_start,
            ctx,
            scope_telemetry.as_ref(),
            &page_request,
        );
    }

    // 10. Apply the stable sorted page.
    let offset = page_request.offset.min(results.len());
    results.drain(..offset);
    if parsed.max_results > 0 && results.len() > parsed.max_results {
        results.truncate(parsed.max_results);
    }

    let search_elapsed = search_start.elapsed();

    // 11. Format output
    format_search_output(
        &index,
        &results,
        &parsed,
        total_results,
        &stats_info,
        &term_breakdown,
        search_elapsed,
        ctx,
        content_idx,
        scope_telemetry.as_ref(),
        &page_request,
        None,
    )
}

// ─── Audit mode ──────────────────────────────────────────────────────

/// Sniff the first 4 KB of a file for common macro-invocation markers whose
/// body the tree-sitter parser does not descend into. Returns a comma-joined
/// marker list (e.g. `"proptest!, quickcheck!"`) or `None` if the file does
/// not exist / has no recognised markers. Best-effort — read failures are
/// silently treated as "no marker", since this is a diagnostic hint, not
/// a correctness check.
pub(super) fn detect_macro_definition_markers(path: &str) -> Option<String> {
    use std::fs::File;
    use std::io::Read;
    let mut buf = [0u8; 4096];
    let n = File::open(path).ok()?.read(&mut buf).ok()?;
    let head = std::str::from_utf8(&buf[..n]).ok()?;
    const MARKERS: &[&str] = &[
        "proptest! {",
        "quickcheck! {",
        "#[proptest",
        "#[quickcheck]",
        "lazy_static! {",
        "thread_local! {",
    ];
    let found: Vec<&str> = MARKERS.iter()
        .filter(|m| head.contains(*m))
        .copied()
        .collect();
    if found.is_empty() { None } else { Some(found.join(", ")) }
}

fn handle_audit_mode(
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
    ctx: &HandlerContext,
) -> ToolCallResult {
    let files_with_defs = index.file_index.len();
    let total_files = index.files.len();
    let files_without_defs = index.empty_file_ids.len();

    let suspicious: Vec<Value> = index.empty_file_ids.iter()
        .filter(|(_, size)| *size > args.audit_min_bytes)
        .map(|(fid, size)| {
            let path = index.files.get(*fid as usize).map(|s| s.as_str()).unwrap_or("?");
            let mut entry = json!({ "file": path, "bytes": size });
            // Sniff for known macro patterns whose body the tree-sitter parser
            // doesn't descend into — the file looks empty to the index even
            // though it defines real functions inside the macro. Saves the user
            // a manual `xray_grep` to figure out why a >500-byte file produced
            // zero definitions. Best-effort: read at most 4 KB, no error on
            // failure (file may have been deleted between index build and now).
            if let Some(markers) = detect_macro_definition_markers(path) {
                entry["hint"] = json!(format!(
                    "file contains macro invocation(s) ({markers}) whose body is \
                     not parsed by tree-sitter; function definitions inside the \
                     macro are invisible to xray_definitions. Use xray_grep \
                     terms=[\"fn \"] file=[\"{path}\"] to enumerate them."
                ));
            }
            entry
        })
        .collect();

    let mut output = json!({
        "audit": {
            "totalFiles": total_files,
            "filesWithDefinitions": files_with_defs,
            "filesWithoutDefinitions": files_without_defs,
            "readErrors": index.parse_errors,
            "lossyUtf8Files": index.lossy_file_count,
            "suspiciousFiles": suspicious.len(),
            "suspiciousThresholdBytes": args.audit_min_bytes,
        },
        "suspiciousFiles": suspicious,
    });

    // Cross-index validation
    if args.cross_validate {
        let cross = cross_validate_indexes(index, &ctx.server_dir(), &ctx.index_base);
        output["crossValidation"] = cross;
    }

    ToolCallResult::success(json_to_string(&output))
}

// ─── ContainsLine mode ───────────────────────────────────────────────

#[derive(Debug)]
struct ResolvedContainsLineFileScope {
    diagnostic: DefinitionScopeDiagnostic,
    files: ResolvedFileScope,
    exact_path_match: bool,
    resolution_duration: Duration,
}

fn resolve_contains_line_file_scope(
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
    file_filter: &str,
) -> ResolvedContainsLineFileScope {
    let started = Instant::now();
    let exact_file_id = index.path_to_id
        .get(&crate::path_identity_key(std::path::Path::new(file_filter)))
        .copied();
    let exact_path_match = exact_file_id.is_some();
    let file_substr = file_filter.replace('\\', "/").to_lowercase();
    let mut diagnostic = DefinitionScopeDiagnostic::default();
    let files = ResolvedFileScope::resolve_with_ids(
        &index.files,
        true,
        exact_file_id,
        |file_id, file_path| {
            if exact_path_match {
                let candidates = Some(index.file_index.get(&file_id).map_or(0, Vec::len));
                return !diagnostic.record_file(file_path, candidates, &args.exclude_patterns);
            }
            let normalized_path = file_path.replace('\\', "/").to_lowercase();
            if normalized_path.contains(&file_substr) {
                let candidates = Some(index.file_index.get(&file_id).map_or(0, Vec::len));
                !diagnostic.record_normalized_file(file_path, &normalized_path, candidates, &args.exclude_patterns)
            } else {
                false
            }
        },
    );

    ResolvedContainsLineFileScope {
        diagnostic,
        files,
        exact_path_match,
        resolution_duration: started.elapsed(),
    }
}


fn handle_contains_line_mode(
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
    line_num: u32,
    search_start: Instant,
    ctx: &HandlerContext,
    content_idx: Option<&ContentIndex>,
) -> ToolCallResult {
    // `containsLine` is conceptually "which definition contains line N in
    // FILE F" — a single-file question. After the 2026-04-25 list-params
    // migration `file` accepts an array, but multi-file requests are
    // ambiguous (line 42 of which file?) and used to silently degrade into
    // a substring match against the comma-joined bridge string. Reject
    // explicitly with a hint so the caller fixes their query.
    if args.file_filter_raw.len() > 1 {
        return ToolCallResult::error(format!(
            "containsLine requires a single file in 'file' (got {} entries: {:?}). \
             Run xray_definitions once per file: file=[\"{}\"], containsLine={}.",
            args.file_filter_raw.len(),
            args.file_filter_raw,
            args.file_filter_raw[0],
            line_num,
        ));
    }
    let file_filter = match args.file_filter_raw.first() {
        Some(f) => f,
        None => return ToolCallResult::error(
            "containsLine requires 'file' parameter to identify the file.".to_string()
        ),
    };
    let file_substr = file_filter.replace('\\', "/").to_lowercase();
    let file_scope = resolve_contains_line_file_scope(index, args, file_filter);
    let matched_any_file = !file_scope.files.is_empty();
    debug_assert!(!file_scope.exact_path_match || file_scope.files.len() <= 1);
    let candidate_definitions_after_file_scope: usize = file_scope.files.iter_ids()
        .filter_map(|file_id| index.file_index.get(&file_id))
        .map(Vec::len)
        .sum();
    let scope_telemetry = DefinitionScopeTelemetry {
        candidate_definitions_before_file_scope: index.file_index.values().map(Vec::len).sum(),
        candidate_definitions_after_file_scope,
        scope_files: file_scope.files.len(),
        scope_resolution_duration: file_scope.resolution_duration,
        diagnostic: file_scope.diagnostic.clone(),
    };

    let mut containing_defs: Vec<Value> = Vec::new();
    let mut file_cache: HashMap<String, Option<super::utils::BodySource>> = HashMap::new();
    let mut total_body_lines_emitted: usize = 0;

    for file_id in file_scope.files.iter_ids() {
        let Some(file_path) = index.files.get(file_id as usize) else {
            continue;
        };
        if let Some(def_indices) = index.file_index.get(&file_id) {
            let mut matching: Vec<(u32, &DefinitionEntry)> = def_indices.iter()
                .filter_map(|&di| index.definitions.get(di as usize).map(|definition| (di, definition)))
                .filter(|(_, definition)| definition.line_start <= line_num && definition.line_end >= line_num)
                .collect();

            // A2 fix: Apply kind filter
            if let Some(ref kind_str) = args.kind_filter {
                let kinds: Vec<&str> = kind_str.split(',').map(|s| s.trim()).collect();
                matching.retain(|(_, definition)| {
                    kinds.iter().any(|kind| definition.kind.as_str().eq_ignore_ascii_case(kind))
                });
            }
            // A2 fix: Apply parent filter
            if let Some(ref parent_str) = args.parent_filter {
                let parent_lower = parent_str.to_lowercase();
                let parent_terms: Vec<&str> = parent_lower.split(',').map(|s| s.trim()).collect();
                matching.retain(|(_, definition)| {
                    definition.parent.as_ref()
                        .map(|p| {
                            let p_lower = p.to_lowercase();
                            parent_terms.iter().any(|term| p_lower.contains(term))
                        })
                        .unwrap_or(false)
                });
            }

            // Sort by range size (smallest first = most specific)
            matching.sort_by_key(|(_, definition)| definition.line_end - definition.line_start);

            for (i, (def_idx, def)) in matching.iter().enumerate() {
                let mut obj = json!({
                    "name": def.name,
                    "kind": def.kind.as_str(),
                    "file": file_path,
                    "lines": format!("{}-{}", def.line_start, def.line_end),
                });
                if let Some(ref parent) = def.parent {
                    obj["parent"] = json!(parent);
                }
                if let Some(ref sig) = def.signature {
                    obj["signature"] = json!(sig);
                }
                if !def.modifiers.is_empty() {
                    obj["modifiers"] = json!(def.modifiers);
                }
                inject_ts_callable_metadata(index, def.file_id, *def_idx, &mut obj);
                inject_symbol_identity(index, *def_idx, &mut obj);
                if args.include_body {
                    if i == 0 {
                        obj["bodyAnchorLine"] = json!(line_num);
                        inject_body_into_obj(
                            &mut obj, file_path, def.line_start, def.line_end,
                            &mut file_cache, &mut total_body_lines_emitted,
                            args.max_body_lines, args.max_total_body_lines,
                            args.include_doc_comments,
                            args.body_line_start, args.body_line_end,
                        );
                    } else {
                        // Parent definition — metadata only, skip body to save budget
                        obj["bodyOmitted"] = json!(
                            "parent metadata only - read this parent's body only if the task requires it"
                        );
                    }
                }
                containing_defs.push(obj);
            }
        }
    }

    // Cross-index enrichment: add usageCount from content index
    // (read through pre-acquired content guard — see lock order contract
    // at the top of handle_xray_definitions).
    if args.include_usage_count
        && let Some(content_idx) = content_idx {
            for obj in &mut containing_defs {
                if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
                    let name_lower = name.to_lowercase();
                    let count = content_idx.index.get(&name_lower)
                        .map(|postings| postings.len())
                        .unwrap_or(0);
                    obj["usageCount"] = json!(count);
                }
            }
        }

    let search_elapsed = search_start.elapsed();
    let mut summary = json!({
        "totalResults": containing_defs.len(),
        "searchTimeMs": search_elapsed.as_secs_f64() * 1000.0,
    });
    inject_definition_scope_telemetry(&mut summary, Some(&scope_telemetry));
    let mut body = super::utils::BodyAccounting::default();
    if args.include_body {
        for entry in &containing_defs {
            body.add(entry);
        }
        body.attach_summary(&mut summary);
    }
    inject_branch_warning(&mut summary, ctx);
    inject_index_degraded(&mut summary, index.worker_panics);
    let mut output = json!({
        "containingDefinitions": containing_defs,
        "query": {
            "file": file_filter,
            "line": line_num,
        },
        "summary": summary,
    });

    // Diagnostic hint: if the substring matched zero indexed file paths AND
    // it looks like a basename with a non-supported extension, the silent
    // empty result is almost certainly a parser-support issue, not a
    // "no definition at this line" answer. Detection uses the runtime-active
    // `ctx.def_extensions` (intersection of --ext and parser support) so a
    // server started with `--ext cs` correctly hints on `.rs` queries even
    // though the binary was built with `lang-rust`. Bare-basename filters
    // (no dot) are intentionally NOT classified — they are legitimate
    // substring queries against multiple indexed files.
    if !matched_any_file && file_scope.diagnostic.files_before_exclusions == 0
        && let Some(ext) = unsupported_extension_hint_candidate(&file_substr, &ctx.def_extensions)
    {
        let active_list = if ctx.def_extensions.is_empty() {
            "(none active in this server)".to_string()
        } else {
            ctx.def_extensions.join(", ")
        };
        output["hint"] = json!(format!(
            "file '{file_filter}' has extension '.{ext}' with no active definition \
             parser in this server; containsLine returns no results regardless of \
             line number. Active extensions: {active_list}. Use \
             xray_info file=[\"{file_filter}\"] to confirm parser activation."
        ));
    }

    let mut result_status = json!({});
    if args.include_body {
        body.attach_status(&mut result_status);
    }
    let output = attach_definition_index_result_status(output, result_status, index);
    ToolCallResult::success(json_to_string(&output))
}

/// Classify `file_substr` (already lowercased, slashes normalised) as a
/// basename-with-unsupported-extension when it looks like `<prefix>.<ext>`
/// with a short alphanumeric `ext` not present in `active_exts`. Returns
/// `None` for bare basenames (no dot), dotted directory/version fragments
/// (`net8.0`, `My.Project`, where the suffix is too long or non-alphanumeric
/// to be a real extension), or extensions that are active in the index.
/// The strict heuristic is deliberate: false-positive hints would surface
/// on every dotted substring filter (a documented public contract).
pub(super) fn unsupported_extension_hint_candidate<'a>(file_substr: &'a str, active_exts: &[String]) -> Option<&'a str> {
    let (prefix, suffix) = file_substr.rsplit_once('.')?;
    if prefix.is_empty()
        || prefix.contains('.')
        || suffix.is_empty()
        || suffix.len() > 5
        || !suffix.chars().all(|c| c.is_ascii_alphabetic())
    {
        return None;
    }
    if active_exts.iter().any(|e| e.eq_ignore_ascii_case(suffix)) {
        return None;
    }
    Some(suffix)
}

// ─── Candidate collection (index-based filtering) ────────────────────

/// Collect candidate definition indices using index-based filters
/// (kind, attribute, baseType, name). Returns candidate indices and
/// a mapping from definition index to which name term matched it
/// (used for termBreakdown in multi-term queries).
#[derive(Debug)]
struct ResolvedDefinitionFileScope {
    diagnostic: DefinitionScopeDiagnostic,
    files: ResolvedFileScope,
    definition_ids: Vec<u32>,
    resolution_duration: Duration,
}

impl ResolvedDefinitionFileScope {
    fn resolve(index: &DefinitionIndex, args: &DefinitionSearchArgs) -> Self {
        let started = Instant::now();
        let root = std::path::Path::new(&index.root);
        let normalized_root = crate::clean_path(&index.root).to_lowercase();
        let file_terms: Vec<(String, bool)> = args
            .file_filter_raw
            .iter()
            .flat_map(|entry| entry.split(','))
            .filter_map(|entry| {
                let entry = entry.trim();
                if entry.is_empty() {
                    return None;
                }
                let fuzzy_term = entry.replace('\\', "/").to_lowercase();
                let path = std::path::Path::new(entry);
                let candidate = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    root.join(path)
                };
                let directory = candidate
                    .canonicalize()
                    .ok()
                    .filter(|path| path.is_dir())
                    .map(|path| crate::clean_path(&path.to_string_lossy()).to_lowercase())
                    .filter(|path| {
                        path.trim_end_matches('/') == normalized_root.trim_end_matches('/')
                            || super::utils::is_under_dir(path, &normalized_root)
                    });
                Some(match directory {
                    Some(directory) => (directory, true),
                    None => (fuzzy_term, false),
                })
            })
            .collect();
        let mut diagnostic = DefinitionScopeDiagnostic::default();
        let files = ResolvedFileScope::resolve_with_ids(&index.files, true, None, |file_id, file_path| {
            let normalized_path = file_path.replace('\\', "/").to_lowercase();
            file_terms.iter().any(|(term, is_directory)| {
                if *is_directory {
                    super::utils::is_under_dir(&normalized_path, term)
                } else {
                    normalized_path.contains(term)
                }
            }) && !diagnostic.record_normalized_file(
                file_path,
                &normalized_path,
                Some(index.file_index.get(&file_id).map_or(0, Vec::len)),
                &args.exclude_patterns,
            )
        });
        let mut definition_ids: Vec<u32> = files.iter_ids()
            .filter_map(|file_id| index.file_index.get(&file_id))
            .flatten()
            .copied()
            .collect();
        definition_ids.sort_unstable();
        definition_ids.dedup();

        Self {
            diagnostic,
            files,
            definition_ids,
            resolution_duration: started.elapsed(),
        }
    }

    fn file_count(&self) -> usize {
        self.files.len()
    }

    fn intersect_candidate_ids(&self, candidates: Vec<u32>) -> Vec<u32> {
        intersect_sorted_candidate_ids(&candidates, &self.definition_ids)
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct DefinitionScopeDiagnostic {
    files_before_exclusions: usize,
    files_after_exclusions: usize,
    candidates_before_exclusions: usize,
    candidates_after_exclusions: usize,
    unknown_candidates_before: bool,
    unknown_candidates_after: bool,
    excluded_files: Vec<Value>,
    excluded_sample_bytes: usize,
}

impl DefinitionScopeDiagnostic {
    pub(super) fn record_file(&mut self, file: &str, candidates: Option<usize>, patterns: &super::utils::ExcludePatterns) -> bool {
        let normalized = if patterns.is_empty() { String::new() } else { file.replace('\\', "/").to_lowercase() };
        self.record_normalized_file(file, &normalized, candidates, patterns)
    }

    fn record_normalized_file(&mut self, file: &str, normalized: &str, candidates: Option<usize>, patterns: &super::utils::ExcludePatterns) -> bool {
        self.files_before_exclusions += 1;
        self.candidates_before_exclusions += candidates.unwrap_or(0);
        self.unknown_candidates_before |= candidates.is_none();
        let excluded = patterns.matches(normalized);
        if !excluded {
            self.files_after_exclusions += 1;
            self.candidates_after_exclusions += candidates.unwrap_or(0);
            self.unknown_candidates_after |= candidates.is_none();
        } else if self.excluded_files.len() < 5 && file.len() <= 1024 {
            let mut matched = Vec::new();
            let mut omitted = 0;
            for pattern in patterns.matching_patterns(normalized) {
                if matched.len() < 5 && pattern.len() <= 256 {
                    matched.push(pattern);
                } else {
                    omitted += 1;
                }
            }
            let sample = json!({
                "file": file,
                "matchedPatterns": matched,
                "matchedPatternsOmitted": omitted,
            });
            let sample_bytes = sample.to_string().len();
            if self.excluded_sample_bytes + sample_bytes <= 1536 {
                self.excluded_sample_bytes += sample_bytes;
                self.excluded_files.push(sample);
            }
        }
        excluded
    }

    pub(super) fn to_json(&self, total_results: usize, source: &str) -> Value {
        let reason = if self.files_before_exclusions == 0 {
            "file_not_found"
        } else if self.files_after_exclusions == 0 {
            "fully_excluded"
        } else if self.files_after_exclusions < self.files_before_exclusions {
            "partially_excluded"
        } else if total_results == 0 {
            "symbol_not_found"
        } else {
            "in_scope"
        };
        let message = match reason {
            "file_not_found" => "The file filter matched no file in this source scope.",
            "fully_excluded" => "All files matched by the file filter were excluded by excludeDir.",
            "symbol_not_found" => "Files remain in scope, but no definition matches the requested filters or line.",
            "partially_excluded" => "excludeDir removed some files matched by the file filter; results cover the remaining scope.",
            _ => "Files matched by the file filter remain in scope.",
        };
        json!({
            "reason": reason,
            "message": message,
            "source": source,
            "filesBeforeExclusions": self.files_before_exclusions,
            "filesAfterExclusions": self.files_after_exclusions,
            "candidateDefinitionBasis": "file_scope_before_symbol_filters",
            "candidateDefinitionsBeforeExclusions": (!self.unknown_candidates_before).then_some(self.candidates_before_exclusions),
            "candidateDefinitionsAfterExclusions": (!self.unknown_candidates_after).then_some(self.candidates_after_exclusions),
            "excludedFiles": self.excluded_files,
            "excludedFilesOmitted": self.files_before_exclusions - self.files_after_exclusions - self.excluded_files.len(),
        })
    }
}

#[derive(Debug, Clone)]
struct DefinitionScopeTelemetry {
    diagnostic: DefinitionScopeDiagnostic,
    candidate_definitions_before_file_scope: usize,
    candidate_definitions_after_file_scope: usize,
    scope_files: usize,
    scope_resolution_duration: Duration,
}


#[derive(Debug)]
struct CollectedDefinitionCandidates {
    indices: Vec<u32>,
    def_to_term: HashMap<u32, usize>,
    before_file_scope: usize,
}

#[cfg(test)]
fn collect_candidates(
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
) -> Result<(Vec<u32>, HashMap<u32, usize>), String> {
    let file_scope = args.file_filter_terms.as_ref()
        .map(|_| ResolvedDefinitionFileScope::resolve(index, args));
    let selection = collect_candidates_in_scope(index, args, file_scope.as_ref())?;
    Ok((selection.indices, selection.def_to_term))
}

fn collect_candidates_in_scope(
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
    file_scope: Option<&ResolvedDefinitionFileScope>,
) -> Result<CollectedDefinitionCandidates, String> {
    let mut candidate_indices: Option<Vec<u32>> = None;
    let mut def_to_term: HashMap<u32, usize> = HashMap::new();

    // Filter by kind first (most selective usually)
    if let Some(ref kind_str) = args.kind_filter {
        let kind_parts: Vec<&str> = kind_str.split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let mut all_kind_indices = Vec::new();
        for part in &kind_parts {
            match part.parse::<DefinitionKind>() {
                Ok(kind) => {
                    if let Some(indices) = index.kind_index.get(&kind) {
                        all_kind_indices.extend(indices);
                    }
                }
                Err(e) => {
                    return Err(e);
                }
            }
        }
        all_kind_indices.sort_unstable();
        all_kind_indices.dedup();
        candidate_indices = Some(all_kind_indices);
    }

    // Filter by attribute
    if let Some(ref attr) = args.attribute_filter {
        let attr_lower = attr.to_lowercase();
        if let Some(indices) = index.attribute_index.get(&attr_lower) {
            candidate_indices = Some(match candidate_indices {
                Some(existing) => {
                    let set: std::collections::HashSet<u32> = indices.iter().cloned().collect();
                    existing.into_iter().filter(|i| set.contains(i)).collect()
                }
                None => indices.clone(),
            });
        } else {
            candidate_indices = Some(Vec::new());
        }
    }

    // Filter by base type (with optional transitive BFS traversal)
    if let Some(ref bt) = args.base_type_filter {
        let bt_lower = normalize_base_type(bt);
        let matching_indices = if args.base_type_transitive {
            collect_transitive_base_type_indices(index, &bt_lower)
        } else {
            let mut indices = Vec::new();
            for (key, idx_list) in &index.base_type_index {
                if base_type_matches(&compact_base_type(key), &bt_lower) {
                    indices.extend(idx_list);
                }
            }
            indices.sort_unstable();
            indices.dedup();
            indices
        };

        if matching_indices.is_empty() {
            candidate_indices = Some(Vec::new());
        } else {
            candidate_indices = Some(match candidate_indices {
                Some(existing) => {
                    let set: std::collections::HashSet<u32> = matching_indices.into_iter().collect();
                    existing.into_iter().filter(|i| set.contains(i)).collect()
                }
                None => matching_indices,
            });
        }
    }

    // Filter by name
    if let Some(ref name) = args.name_filter {
        if args.use_regex && !args.exact_name_only {
            // DEF-H-003: bound regex compile + match memory and reject overlong
            // patterns. Without these caps, an attacker-controlled pattern such as
            // `(a*)*b` or `(.*a){30}b` pinned a CPU thread for tens of seconds
            // inside the def-index read lock, starving the watcher writer.
            // 256 chars is roughly the longest legitimate identifier-style regex
            // we expect; longer inputs are almost certainly DoS attempts.
            const MAX_REGEX_LEN: usize = 256;
            const REGEX_SIZE_LIMIT: usize = 1 << 20; // 1 MiB compiled NFA
            const REGEX_DFA_SIZE_LIMIT: usize = 1 << 20; // 1 MiB DFA cache
            if name.len() > MAX_REGEX_LEN {
                return Err(format!(
                    "Regex pattern too long ({} chars, max {})",
                    name.len(),
                    MAX_REGEX_LEN
                ));
            }
            // Case-sensitive by default (consistent with `xray_grep` regex and
            // Rust regex convention). Users wanting case-insensitive matching
            // can opt in via inline flag `(?i)` — e.g. `(?i)^execute.*async$`.
            // Prior behaviour silently forced `case_insensitive(true)`, which
            // made character classes `[A-Z]`/`[a-z]` semantically identical and
            // returned spurious matches for anchored patterns.
            let re = match regex::RegexBuilder::new(name)
                .size_limit(REGEX_SIZE_LIMIT)
                .dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
                .build()
            {
                Ok(r) => r,
                Err(e) => return Err(format!("Invalid regex '{}': {}", name, e)),
            };
            // `name_index` keys are lowercased, so match against the original-case
            // `DefinitionEntry::name` (looked up via `definitions[idx]`) — required
            // for case-sensitive regex correctness.
            let mut matching_indices = Vec::new();
            for indices in index.name_index.values() {
                for idx in indices {
                    if let Some(def) = index.definitions.get(*idx as usize)
                        && re.is_match(&def.name)
                    {
                        matching_indices.push(*idx);
                    }
                }
            }
            candidate_indices = Some(match candidate_indices {
                Some(existing) => {
                    let set: std::collections::HashSet<u32> = matching_indices.into_iter().collect();
                    existing.into_iter().filter(|i| set.contains(i)).collect()
                }
                None => matching_indices,
            });
        } else {
            let terms: Vec<String> = name.split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            let mut matching_indices = Vec::new();
            for (n, indices) in &index.name_index {
                let matched_term = if args.exact_name_only {
                    terms.iter().position(|t| n == t)
                } else {
                    terms.iter().position(|t| n.contains(t))
                };
                if let Some(term_idx) = matched_term {
                    for idx in indices {
                        def_to_term.entry(*idx).or_insert(term_idx);
                    }
                    matching_indices.extend(indices);
                }
            }
            candidate_indices = Some(match candidate_indices {
                Some(existing) => {
                    let set: std::collections::HashSet<u32> = matching_indices.into_iter().cloned().collect();
                    existing.into_iter().filter(|i| set.contains(i)).collect()
                }
                None => matching_indices.into_iter().cloned().collect(),
            });
        }
    }

    if let Some(indices) = candidate_indices.as_mut() {
        indices.sort_unstable();
        indices.dedup();
    }
    let before_file_scope = candidate_indices.as_ref()
        .map(Vec::len)
        .unwrap_or_else(|| index.file_index.values().map(Vec::len).sum());

    let mut candidates = match (candidate_indices, file_scope) {
        (Some(indices), Some(scope)) => scope.intersect_candidate_ids(indices),
        (None, Some(scope)) => scope.definition_ids.clone(),
        (Some(indices), None) => indices,
        (None, None) => index.file_index.values()
            .flat_map(|definitions| definitions.iter().copied())
            .collect(),
    };

    candidates.sort_unstable();
    candidates.dedup();

    Ok(CollectedDefinitionCandidates {
        indices: candidates,
        def_to_term,
        before_file_scope,
    })
}

// ─── Entry-level filtering ───────────────────────────────────────────

/// Apply post-index filters on actual definition entries: file, parent, excludeDir.
#[cfg(test)]
fn apply_entry_filters<'a>(
    index: &'a DefinitionIndex,
    candidates: &[u32],
    args: &DefinitionSearchArgs,
) -> Vec<(u32, &'a DefinitionEntry)> {
    apply_entry_filters_in_scope(index, candidates, args, false)
}

fn apply_entry_filters_in_scope<'a>(
    index: &'a DefinitionIndex,
    candidates: &[u32],
    args: &DefinitionSearchArgs,
    file_scope_applied: bool,
) -> Vec<(u32, &'a DefinitionEntry)> {
    candidates.iter()
        .filter_map(|&idx| {
            let def = index.definitions.get(idx as usize)?;
            let file_path = index.files.get(def.file_id as usize)?;
            if let Some(target) = &args.body_target
                && (def.line_start != target.start_line || def.line_end != target.end_line
                    || crate::path_identity_key(std::path::Path::new(file_path))
                        != crate::path_identity_key(std::path::Path::new(&args.file_filter_raw[0])))
            {
                return None;
            }

            // Legacy callers can still pass global candidates. The handler
            // skips this path after ID-based file-scope intersection.
            if !file_scope_applied
                && let Some(ref file_terms) = args.file_filter_terms
            {
                let file_lower = file_path.replace('\\', "/").to_lowercase();
                if !file_terms.iter().any(|t| file_lower.contains(t.as_str())) {
                    return None;
                }
            }

            // Parent filter: use pre-parsed terms
            if let Some(ref parent_terms) = args.parent_filter_terms {
                match &def.parent {
                    Some(parent) => {
                        let parent_lower = parent.to_lowercase();
                        if !parent_terms.iter().any(|t| parent_lower.contains(t.as_str())) {
                            return None;
                        }
                    }
                    None => return None,
                }
            }

            // Scoped handler calls already applied excludeDir at file-ID
            // resolution; legacy/unscoped callers retain entry-level filtering.
            if !file_scope_applied && !args.exclude_patterns.is_empty() {
                let path_lower = file_path.to_lowercase().replace('\\', "/");
                if args.exclude_patterns.matches(&path_lower) {
                    return None;
                }
            }

            Some((idx, def))
        })
        .collect()
}

// ─── Code stats filtering ────────────────────────────────────────────

/// Information about stats filtering applied to results.
#[derive(Debug)]
struct StatsFilterInfo {
    /// Whether stats filters were actually applied (modified the result set).
    applied: bool,
    /// Number of results before stats filtering was applied.
    before_count: usize,
}

/// Apply code stats filters (minComplexity, minCognitive, etc.) to results.
/// Returns error if stats are needed but not available.
fn apply_stats_filters(
    index: &DefinitionIndex,
    results: &mut Vec<(u32, &DefinitionEntry)>,
    args: &DefinitionSearchArgs,
) -> Result<StatsFilterInfo, String> {
    let before_count = results.len();

    if !args.has_stats_filter() {
        return Ok(StatsFilterInfo { applied: false, before_count });
    }

    // sortBy='lines' works without code_stats, but metric filters always need code_stats
    let has_min_filters = args.min_complexity.is_some() || args.min_cognitive.is_some()
        || args.min_nesting.is_some() || args.param_count.is_some()
        || args.min_params.is_some() || args.min_returns.is_some() || args.min_calls.is_some();
    let needs_code_stats = has_min_filters || args.sort_by.as_deref() != Some("lines");

    if needs_code_stats && index.code_stats.is_empty() {
        return Err(
            "Code stats not available for this index. Run xray_reindex_definitions to compute metrics.".to_string()
        );
    }

    if needs_code_stats {
        results.retain(|(def_idx, def)| {
            let stats = match index.code_stats.get(def_idx) {
                Some(s) => s,
                None => return false,
            };

            if let Some(min) = args.min_complexity
                && stats.cyclomatic_complexity < min { return false; }
            if let Some(min) = args.min_cognitive
                && stats.cognitive_complexity < min { return false; }
            if let Some(min) = args.min_nesting
                && stats.max_nesting_depth < min { return false; }
            if let Some(exact) = args.param_count {
                let supports_param_count = index.files.get(def.file_id as usize)
                    .and_then(|path| std::path::Path::new(path).extension())
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| ["cs", "ts", "tsx", "rs"].iter()
                        .any(|supported| extension.eq_ignore_ascii_case(supported)));
                if !supports_param_count || stats.param_count != exact { return false; }
            }
            if let Some(min) = args.min_params
                && stats.param_count < min { return false; }
            if let Some(min) = args.min_returns
                && stats.return_count < min { return false; }
            if let Some(min) = args.min_calls
                && stats.call_count < min { return false; }
            true
        });

        return Ok(StatsFilterInfo { applied: true, before_count });
    }

    Ok(StatsFilterInfo { applied: false, before_count })
}

// ─── Term breakdown ──────────────────────────────────────────────────

/// Compute term breakdown for multi-term name queries.
/// Returns per-term result counts (computed from full result set before truncation).
fn compute_term_breakdown(
    results: &[(u32, &DefinitionEntry)],
    def_to_term: &HashMap<u32, usize>,
    args: &DefinitionSearchArgs,
) -> Option<Value> {
    if args.use_regex {
        return None;
    }

    let name = args.name_filter.as_deref()?;
    let terms: Vec<String> = name.split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    if terms.len() < 2 {
        return None;
    }

    let mut breakdown = serde_json::Map::new();
    for (i, term) in terms.iter().enumerate() {
        let count = results.iter()
            .filter(|(idx, _)| def_to_term.get(idx) == Some(&i))
            .count();
        breakdown.insert(term.clone(), json!(count));
    }
    Some(json!(breakdown))
}

/// Detect missing terms in multi-name queries when kind filter causes some terms to silently drop.
/// Returns a JSON array of `{term, reason}` objects for terms that exist in the index
/// but were filtered out by the kind constraint.
fn compute_missing_terms(
    index: &DefinitionIndex,
    defs_json: &[Value],
    args: &DefinitionSearchArgs,
) -> Option<Value> {
    // Only relevant for multi-name + kind filter + non-regex + results > 0
    if args.use_regex { return None; }
    let name = args.name_filter.as_deref()?;
    let kind_str = args.kind_filter.as_deref()?;

    let terms: Vec<String> = name.split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if terms.len() < 2 { return None; }
    if defs_json.is_empty() { return None; } // 0-result case handled by auto-correction

    // Determine which terms produced results (from JSON output)
    let found_names: std::collections::HashSet<String> = defs_json.iter()
        .filter_map(|d| d.get("name").and_then(|v| v.as_str()))
        .map(|n| n.to_lowercase())
        .collect();

    let mut missing = Vec::new();
    for term in &terms {
        let term_found = found_names.iter().any(|n| n.contains(term.as_str()));
        if term_found { continue; }

        // Check if this term exists in name_index with a DIFFERENT kind
        let mut actual_kinds: Vec<&str> = Vec::new();
        for (n, indices) in &index.name_index {
            if n.contains(term.as_str()) {
                for &idx in indices {
                    if let Some(def) = index.definitions.get(idx as usize) {
                        let k = def.kind.as_str();
                        if !actual_kinds.contains(&k) {
                            actual_kinds.push(k);
                        }
                    }
                }
            }
        }

        if !actual_kinds.is_empty() {
            missing.push(json!({
                "term": term,
                "reason": format!("kind mismatch: found as {}, not {}",
                    actual_kinds.join("/"), kind_str)
            }));
        } else {
            missing.push(json!({
                "term": term,
                "reason": "not found in index"
            }));
        }
    }

    if missing.is_empty() { None } else { Some(json!(missing)) }
}

// ─── Sorting ─────────────────────────────────────────────────────────

/// Sort results by metric (descending) or by relevance ranking.
fn sort_results(
    results: &mut Vec<(u32, &DefinitionEntry)>,
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
) {
    if let Some(ref sort_field) = args.sort_by {
        // Sort by metric (descending — worst first)
        results.sort_by(|(idx_a, def_a), (idx_b, def_b)| {
            let va = get_sort_value(index.code_stats.get(idx_a), def_a, sort_field);
            let vb = get_sort_value(index.code_stats.get(idx_b), def_b, sort_field);
            vb.cmp(&va)
        });
    } else if (args.name_filter.is_some() && !args.use_regex) || args.parent_filter.is_some() {
        // Relevance ranking when name or parent filter is active (not regex)
        let name_terms: Vec<String> = args.name_filter.as_deref()
            .map(|n| n.split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect())
            .unwrap_or_default();

        let parent_terms: Vec<String> = args.parent_filter.as_deref()
            .map(|p| p.split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect())
            .unwrap_or_default();

        results.sort_by(|(_, a), (_, b)| {
            let parent_tier_a = if !parent_terms.is_empty() {
                a.parent.as_deref().map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3)
            } else { 0 };
            let parent_tier_b = if !parent_terms.is_empty() {
                b.parent.as_deref().map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3)
            } else { 0 };

            parent_tier_a.cmp(&parent_tier_b)
                .then_with(|| {
                    if !name_terms.is_empty() {
                        let tier_a = best_match_tier(&a.name, &name_terms);
                        let tier_b = best_match_tier(&b.name, &name_terms);
                        tier_a.cmp(&tier_b)
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
                .then_with(|| kind_priority(&a.kind).cmp(&kind_priority(&b.kind)))
                .then_with(|| a.name.len().cmp(&b.name.len()))
                .then_with(|| a.name.cmp(&b.name))
        });
    }
}

// ─── Output formatting ──────────────────────────────────────────────

/// Format the final JSON output from filtered, sorted results.
#[derive(Debug, Clone)]
struct ParsedVersionedName {
    base: String,
    version: String,
}

fn trim_version_base(base: &str) -> String {
    base.trim_end_matches(['_', '-', '.'])
        .to_lowercase()
}

fn parse_versioned_name(name: &str) -> Option<ParsedVersionedName> {
    let trimmed = name.trim();
    if trimmed.len() < 3 {
        return None;
    }

    let digit_start = trimmed
        .char_indices()
        .rev()
        .find(|(_, ch)| !ch.is_ascii_digit())
        .map(|(idx, ch)| idx + ch.len_utf8())
        .unwrap_or(0);
    if digit_start < trimmed.len() {
        let digit_count = trimmed[digit_start..].chars().count();
        if digit_count >= 4 {
            let base = trim_version_base(&trimmed[..digit_start]);
            if !base.is_empty() {
                return Some(ParsedVersionedName {
                    base,
                    version: trimmed[digit_start..].to_string(),
                });
            }
        }
        if digit_start > 0 {
            let prefix = &trimmed[..digit_start];
            if let Some((v_idx, v_ch)) = prefix.char_indices().next_back()
                && (v_ch == 'v' || v_ch == 'V')
            {
                let base = trim_version_base(&trimmed[..v_idx]);
                if !base.is_empty() {
                    return Some(ParsedVersionedName {
                        base,
                        version: trimmed[v_idx..].to_string(),
                    });
                }
            }
        }
    }

    None
}

fn is_versioned_name_mismatch(requested: &str, candidate: &str) -> bool {
    match (parse_versioned_name(requested), parse_versioned_name(candidate)) {
        (Some(requested), Some(candidate)) => {
            requested.base == candidate.base && requested.version != candidate.version
        }
        _ => false,
    }
}

fn canonical_name_for_key(index: &DefinitionIndex, key: &str) -> String {
    index
        .name_index
        .get(key)
        .and_then(|indices| indices.first())
        .and_then(|idx| index.definitions.get(*idx as usize))
        .map(|def| def.name.clone())
        .unwrap_or_else(|| key.to_string())
}

fn requested_name_terms(args: &DefinitionSearchArgs) -> Vec<String> {
    if args.use_regex {
        return Vec::new();
    }
    args.name_filter
        .as_deref()
        .map(|name| {
            name.split(',')
                .map(|part| part.trim().to_lowercase())
                .filter(|part| !part.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn fuzzy_name_suggestions_enabled(args: &DefinitionSearchArgs) -> bool {
    !args.exact_name_only
}

fn suggested_name_matches(index: &DefinitionIndex, args: &DefinitionSearchArgs) -> Vec<Value> {
    let terms = requested_name_terms(args);
    if terms.is_empty() {
        return Vec::new();
    }

    let mut suggestions: Vec<(bool, f64, Value)> = Vec::new();
    for term in terms {
        for index_name in index.name_index.keys() {
            if index_name == &term {
                continue;
            }
            let versioned_mismatch = is_versioned_name_mismatch(&term, index_name);
            let score = name_similarity(&term, index_name);
            if !versioned_mismatch && score < AUTO_CORRECT_NAME_THRESHOLD {
                continue;
            }
            let reason = if versioned_mismatch {
                "same base name with different version suffix"
            } else {
                "nearest name match"
            };
            suggestions.push((
                versioned_mismatch,
                score,
                json!({
                    "requested": term.clone(),
                    "name": canonical_name_for_key(index, index_name),
                    "similarity": format!("{:.0}%", score * 100.0),
                    "reason": reason,
                    "versionedName": versioned_mismatch,
                }),
            ));
        }
    }

    suggestions.sort_by(|left, right| {
        right.0
            .cmp(&left.0)
            .then_with(|| right.1.partial_cmp(&left.1).unwrap_or(std::cmp::Ordering::Equal))
    });
    suggestions.dedup_by(|left, right| left.2.get("name") == right.2.get("name"));
    suggestions
        .into_iter()
        .take(5)
        .map(|(_, _, suggestion)| suggestion)
        .collect()
}

fn definitions_evidence_level(
    args: &DefinitionSearchArgs,
    fragment: bool,
) -> &'static str {
    if !args.include_body {
        "index_map"
    } else if fragment {
        "truncated_body"
    } else {
        "full_body"
    }
}

fn build_definitions_result_status(
    args: &DefinitionSearchArgs,
    page_request: &PageRequest,
    returned: usize,
    total_results: usize,
    body: &super::utils::BodyAccounting,
) -> Value {
    let body_complete = !body.line_cut && !body.unavailable && !body.unknown;
    let complete = page_request.offset == 0 && returned == total_results && body_complete;
    let status = if total_results == 0 {
        "not_found"
    } else if complete {
        "complete"
    } else {
        "partial"
    };
    let mut reasons = Vec::new();
    if total_results == 0 {
        reasons.push("no_matches".to_string());
    }
    if page_request.offset > 0 {
        reasons.push("pagination_offset".to_string());
    }
    if page_request.offset.saturating_add(returned) < total_results {
        reasons.push("max_results_limit".to_string());
    }
    if page_request.offset >= total_results && total_results > 0 {
        reasons.push("offset_out_of_range".to_string());
    }
    if body.line_cut {
        reasons.push("body_line_budget".to_string());
    }
    if body.unavailable {
        reasons.push("body_source_unavailable".to_string());
    }

    let exact_semantics_safe = args.include_body
        && body_complete
        && !body.fragment
        && !args.use_regex
        && args.file_filter.is_none()
        && args.parent_filter.is_none()
        && args.base_type_filter.is_none()
        && (args.name_filter.is_none() || args.exact_name_only);
    let mut result_status = build_result_status(
        status,
        complete,
        complete && !body.fragment,
        exact_semantics_safe,
        definitions_evidence_level(args, body.fragment),
        reasons,
    );
    let shown = if args.include_body {
        json!({ "definitions": returned, "bodyLines": body.shown })
    } else {
        json!({ "definitions": returned })
    };
    let total = if args.include_body && !body.unknown {
        json!({ "definitions": total_results, "bodyLines": body.requested })
    } else {
        json!({ "definitions": total_results })
    };
    add_collection_accounting(&mut result_status, shown, total);
    if body.unknown {
        result_status["totalKnown"] = json!(false);
    }
    attach_page_status(
        &mut result_status,
        "definitions",
        page_request,
        returned,
        total_results,
    );
    result_status["request"] = json!({
        "exactNameOnly": args.exact_name_only,
        "autoCorrect": args.auto_correct,
    });
    result_status
}

fn push_unique_query(queries: &mut Vec<Value>, query: Value) {
    if !queries.iter().any(|existing| existing == &query) {
        queries.push(query);
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SelectedDefinitionRead {
    #[serde(flatten)]
    scope: serde_json::Map<String, Value>,
    file: [String; 1],
    name: [String; 1],
    kind: [String; 1],
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<[String; 1]>,
    exact_name_only: bool,
    auto_correct: bool,
    include_body: bool,
    body_target: BodyTarget,
}

impl SelectedDefinitionRead {
    pub(crate) fn new(original: &Value, file: &str, def: &DefinitionEntry, source_hash: String) -> Self {
        let mut scope = original.as_object().cloned().unwrap_or_default();
        for key in ["file", "name", "kind", "parent", "exactNameOnly", "autoCorrect", "includeBody",
            "bodyTarget", "regex", "containsLine", "offset", "continuationToken", "audit", "auditMinBytes", "crossValidate"] {
            scope.remove(key);
        }
        Self {
            scope, file: [file.to_string()], name: [def.name.clone()], kind: [def.kind.as_str().to_string()],
            parent: def.parent.as_ref().map(|parent| [parent.clone()]),
            exact_name_only: true, auto_correct: false, include_body: true,
            body_target: BodyTarget { source_hash, start_line: def.line_start, end_line: def.line_end },
        }
    }
}

pub(crate) fn caller_read_scope(original: &Value) -> Result<Value, &'static str> {
    if super::arg_validation::check_unknown_args("xray_callers", original).is_some()
        || ["excludeFile", "ext"].iter().any(|key| original.get(*key).and_then(Value::as_array).is_some_and(|items| !items.is_empty()))
        || original.get("productionOnly").and_then(Value::as_bool) == Some(true) {
        return Err("No equivalent xray_definitions query can retain these caller restrictions; no source-read query was generated.");
    }
    let mut scope = json!({});
    for key in ["excludeDir", "maxBodyLines", "maxTotalBodyLines", "includeDocComments", "bodyLineStart", "bodyLineEnd"] {
        if let Some(value) = original.get(key) { scope[key] = value.clone(); }
    }
    Ok(scope)
}

pub(crate) const MAX_HINT_SOURCE_BYTES: usize = 1024 * 1024;

fn read_hint_source(path: &std::path::Path) -> Option<super::utils::BodySource> {
    use std::io::Read as _;

    let file = std::fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_HINT_SOURCE_BYTES as u64 { return None; }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take((MAX_HINT_SOURCE_BYTES + 1) as u64).read_to_end(&mut bytes).ok()?;
    if bytes.len() > MAX_HINT_SOURCE_BYTES { return None; }
    let content = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little_endian = bytes[0] == 0xff;
        let units = bytes[2..].as_chunks::<2>().0.iter().map(|pair| {
            if little_endian { u16::from_le_bytes([pair[0], pair[1]]) }
            else { u16::from_be_bytes([pair[0], pair[1]]) }
        });
        let mut content: String = char::decode_utf16(units)
            .map(|decoded| decoded.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
        if bytes.len() % 2 != 0 { content.push(char::REPLACEMENT_CHARACTER); }
        content
    } else {
        String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes)).into_owned()
    };
    Some(super::utils::BodySource::new(content))
}

pub(crate) fn selected_definition_read(
    original: &Value,
    index: &DefinitionIndex,
    def: &DefinitionEntry,
    file_cache: &mut HashMap<String, Option<super::utils::BodySource>>,
) -> Option<Value> {
    let file = index.files.get(def.file_id as usize)?;
    let file_identity = crate::path_identity_key(std::path::Path::new(file));
    let duplicates = index.name_index.get(&def.name.to_lowercase())?.iter()
        .filter_map(|position| index.definitions.get(*position as usize))
        .filter(|candidate| candidate.kind == def.kind && candidate.line_start == def.line_start && candidate.line_end == def.line_end
            && index.files.get(candidate.file_id as usize).is_some_and(|path| crate::path_identity_key(std::path::Path::new(path)) == file_identity))
        .take(2).count();
    if duplicates != 1 || def.name.contains(',') { return None; }
    let source = file_cache.entry(file.clone()).or_insert_with(|| read_hint_source(std::path::Path::new(file)));
    let source_hash = source.as_ref()?.hash_for_range(def.line_start, def.line_end)?;
    Some(json!(SelectedDefinitionRead::new(original, file, def, source_hash)))
}

fn add_definitions_next_queries(
    output: &mut Value,
    args: &DefinitionSearchArgs,
    index: &DefinitionIndex,
    results: &[(u32, &DefinitionEntry)],
    file_cache: &mut HashMap<String, Option<super::utils::BodySource>>,
) {
    if args.include_body || super::arg_validation::check_unknown_args("xray_definitions", &args.original_args).is_some() {
        return;
    }
    let mut queries = Vec::new();
    for (_, def) in results.iter().take(3) {
        let Some(query) = selected_definition_read(&args.original_args, index, def, file_cache) else {
            output["nextQueryUnavailable"] = json!("A selected definition is ambiguous, has no readable source snapshot for its range, or exceeds the 1 MiB (1048576 bytes) optional hint source limit; no exact read query was generated for it.");
            continue;
        };
        push_unique_query(&mut queries, json!({
            "tool": "xray_definitions", "args": query,
            "operation": "readSelectedDefinition",
            "reason": "Optional exact read of this selected definition if needed; the discovery query is unchanged.",
        }));
    }
    if !queries.is_empty() {
        output["recommendedNextQueries"] = Value::Array(queries);
    }
}


#[allow(clippy::too_many_arguments)]
fn format_search_output(
    index: &DefinitionIndex,
    results: &[(u32, &DefinitionEntry)],
    args: &DefinitionSearchArgs,
    total_results: usize,
    stats_info: &StatsFilterInfo,
    term_breakdown: &Option<Value>,
    search_elapsed: std::time::Duration,
    ctx: &HandlerContext,
    content_idx: Option<&ContentIndex>,
    scope_telemetry: Option<&DefinitionScopeTelemetry>,
    page_request: &PageRequest,
    auto_correction: Option<Value>,
) -> ToolCallResult {
    let mut file_cache: HashMap<String, Option<super::utils::BodySource>> = HashMap::new();
    let mut total_body_lines_emitted: usize = 0;
    let mut defs_json: Vec<Value> = results.iter().map(|(def_idx_value, def)| {
        format_definition_entry(
            index, *def_idx_value, def, args,
            &mut file_cache, &mut total_body_lines_emitted,
        )
    }).collect();
    let mut body = super::utils::BodyAccounting::default();
    if args.include_body {
        for entry in &defs_json {
            body.add(entry);
        }
    }
    if let Some(target) = &args.body_target
        && (defs_json.len() != 1 || defs_json[0]["bodySourceHash"].as_str() != Some(target.source_hash.as_str()))
    {
        return ToolCallResult::error(json_to_string(&json!({
            "error": {"code": "body_source_changed", "message": "Source changed or cannot be read; restart the body read. Do not combine these fragments."}
        })));
    }

    // Cross-index enrichment: add usageCount from content index
    // (read through pre-acquired content guard — see lock order contract
    // at the top of handle_xray_definitions).
    if args.include_usage_count
        && let Some(content_idx) = content_idx {
            for obj in &mut defs_json {
                if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
                    let name_lower = name.to_lowercase();
                    let count = content_idx.index.get(&name_lower)
                        .map(|postings| postings.len())
                        .unwrap_or(0);
                    obj["usageCount"] = json!(count);
                }
            }
        }

    let mut summary = build_search_summary(
        index, &defs_json, args, total_results,
        stats_info, term_breakdown, total_body_lines_emitted,
        body.requested, search_elapsed, ctx, content_idx,
    );
    if body.unknown || body.unavailable {
        summary.as_object_mut().unwrap().remove("totalBodyLinesAvailable");
    }
    inject_definition_scope_telemetry(&mut summary, scope_telemetry);

    let empty_file_scope = scope_telemetry.is_some_and(|scope| scope.scope_files == 0);
    if empty_file_scope {
        summary.as_object_mut().unwrap().remove("hint");
        if scope_telemetry.is_some_and(|scope| scope.diagnostic.files_before_exclusions == 0)
            && let Some(hint) = hint_unsupported_extension(args, ctx)
                .or_else(|| hint_file_fuzzy_match(index, args))
        {
            summary["hint"] = json!(hint);
        }
    }
    let suggestions = if total_results == 0 && !empty_file_scope && fuzzy_name_suggestions_enabled(args) {
        suggested_name_matches(index, args)
    } else {
        Vec::new()
    };
    let mut result_status = build_definitions_result_status(
        args,
        page_request,
        defs_json.len(),
        total_results,
        &body,
    );
    if !suggestions.is_empty()
        && suggestions.iter().any(|suggestion| {
            suggestion
                .get("versionedName")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        && let Some(reasons) = result_status.get_mut("reasons").and_then(Value::as_array_mut)
    {
        reasons.push(json!("versioned_name_exact_miss"));
    }

    let mut output = if suggestions.is_empty() {
        json!({
            "definitions": defs_json,
            "summary": summary,
        })
    } else {
        json!({
            "suggestedMatches": suggestions,
            "definitions": defs_json,
            "summary": summary,
        })
    };
    if !empty_file_scope {
        add_definitions_next_queries(&mut output, args, index, results, &mut file_cache);
    }
    if let Some(correction) = auto_correction {
        result_status["status"] = json!("corrected");
        result_status["safeForExhaustiveClaims"] = json!(false);
        result_status["safeForExactSemantics"] = json!(false);
        if let Some(reasons) = result_status.get_mut("reasons").and_then(Value::as_array_mut) {
            let reason = correction.get("type").and_then(Value::as_str).unwrap_or("autoCorrected");
            reasons.push(json!(reason));
        }
        result_status["correction"] = correction;
    }
    let output = attach_definition_index_result_status(output, result_status, index);

    ToolCallResult::success(json_to_string(&output))
}

fn inject_ts_callable_metadata(index: &DefinitionIndex, file_id: u32, def_idx: u32, obj: &mut Value) {
    if let Some(positions) = index.ts_optional_parameters(file_id, def_idx) {
        obj["optionalParameters"] = json!(positions);
    }
    if let Some(implementation) = index.ts_method_declaration(file_id, def_idx) {
        obj["declarationOnly"] = json!(true);
        if let Some(implementation) = implementation.and_then(|id| index.definitions.get(id as usize)) {
            obj["implementation"] = json!({
                "line": implementation.line_start,
                "lines": format!("{}-{}", implementation.line_start, implementation.line_end),
            });
        }
    }
}

/// Format a single definition entry as a JSON object.
fn inject_symbol_identity(index: &DefinitionIndex, def_idx: u32, obj: &mut Value) {
    if let Some(symbol_id) = index.ts_symbol_id(def_idx) {
        obj["symbolId"] = json!(symbol_id);
        return;
    }
    let Some(callable) = index.csharp_semantics.callable_for_definition(def_idx) else {
        return;
    };
    obj["symbolId"] = json!(callable.symbol_id.as_public_id());
    if let Some(qualified_type) = index.csharp_semantics.strings.get(callable.qualified_parent) {
        obj["qualifiedType"] = json!(qualified_type);
    }
}


fn format_definition_entry(
    index: &DefinitionIndex,
    def_idx: u32,
    def: &DefinitionEntry,
    args: &DefinitionSearchArgs,
    file_cache: &mut HashMap<String, Option<super::utils::BodySource>>,
    total_body_lines_emitted: &mut usize,
) -> Value {
    let file_path = index.files.get(def.file_id as usize)
        .map(|s| s.as_str())
        .unwrap_or("");

    let mut obj = json!({
        "name": def.name,
        "kind": def.kind.as_str(),
        "file": file_path,
        "lines": format!("{}-{}", def.line_start, def.line_end),
    });

    if !def.modifiers.is_empty() {
        obj["modifiers"] = json!(def.modifiers);
    }
    if !def.attributes.is_empty() {
        obj["attributes"] = json!(def.attributes);
    }
    if !def.base_types.is_empty() {
        obj["baseTypes"] = json!(def.base_types);
    }
    // Value-source hint — Property/Field with attribute(s) carrying string-literal
    // arguments often binds to external configuration (manifest / appsettings /
    // env / secret store). Surface the literals as ready-to-grep keys.
    // See user-stories/xray-response-hints-for-incomplete-results.md (AI 3).
    if let Some(h) = value_source_hint(def) {
        obj["valueSourceHint"] = json!(h);
    }
    if let Some(ref sig) = def.signature {
        obj["signature"] = json!(sig);
    }
    if let Some(ref parent) = def.parent {
        obj["parent"] = json!(parent);
    }
    inject_ts_callable_metadata(index, def.file_id, def_idx, &mut obj);
    inject_symbol_identity(index, def_idx, &mut obj);
    // Angular template metadata
    if let Some(component) = index.angular_components.get(&def_idx) {
        match &component.selector {
            StaticValue::Static(selector) => {
                obj["selector"] = json!(selector);
                obj["selectorState"] = json!("static");
            }
            StaticValue::Dynamic { reason } => {
                obj["selectorState"] = json!("dynamic");
                obj["selectorStateReason"] = json!(reason);
            }
            StaticValue::Missing => {
                obj["selectorState"] = json!("missing");
            }
        }
        match &component.template {
            AngularTemplateSource::External { relative_path } => {
                obj["templateSource"] = json!("external");
                obj["templatePath"] = json!(relative_path);
                obj["templateState"] = json!("available");
            }
            AngularTemplateSource::UnavailableExternal {
                relative_path,
                reason,
            } => {
                obj["templateSource"] = json!("external");
                obj["templatePath"] = json!(relative_path);
                obj["templateState"] = json!("unavailable");
                obj["templateStateReason"] = json!(reason);
            }
            AngularTemplateSource::Inline { .. } => {
                obj["templateSource"] = json!("inline");
                obj["templateState"] = json!("available");
            }
            AngularTemplateSource::Dynamic { reason } => {
                obj["templateSource"] = json!("dynamic");
                obj["templateState"] = json!("dynamic");
                obj["templateStateReason"] = json!(reason);
            }
            AngularTemplateSource::Missing => {
                obj["templateSource"] = json!("missing");
                obj["templateState"] = json!("missing");
            }
        }
    } else {
        for (selector, selector_indices) in &index.selector_index {
            if selector_indices.contains(&def_idx) {
                obj["selector"] = json!(selector);
                break;
            }
        }
    }
    if let Some(children) = index.template_children.get(&def_idx) {
        obj["templateChildren"] = json!(children);
    }

    if args.include_body {
        inject_body_into_obj(
            &mut obj, file_path, def.line_start, def.line_end,
            file_cache, total_body_lines_emitted,
            args.max_body_lines, args.max_total_body_lines,
            args.include_doc_comments,
            args.body_line_start, args.body_line_end,
        );
    }

    // Inject codeStats if requested
    if args.include_code_stats
        && let Some(stats) = index.code_stats.get(&def_idx) {
            let lines = def.line_end.saturating_sub(def.line_start) + 1;
            obj["codeStats"] = json!({
                "lines": lines,
                "cyclomaticComplexity": stats.cyclomatic_complexity,
                "cognitiveComplexity": stats.cognitive_complexity,
                "maxNestingDepth": stats.max_nesting_depth,
                "paramCount": stats.param_count,
                "returnCount": stats.return_count,
                "callCount": stats.call_count,
                "lambdaCount": stats.lambda_count,
            });
        }

    obj
}

/// Build a contextual nextStepHint for Angular component definitions.
///
/// Parent navigation is selector-based because templates reference selectors, while
/// child navigation is class-based because `direction='down'` starts from the
/// component definition and follows its indexed `templateChildren`.
fn angular_component_next_step_hint(defs_json: &[Value]) -> Option<String> {
    let mut selectors: Vec<String> = Vec::new();
    let mut child_component: Option<String> = None;

    for def in defs_json {
        if let Some(selector) = def.get("selector").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            if selectors.len() < 3 && !selectors.iter().any(|existing| existing == selector) {
                selectors.push(selector.to_string());
            }

            if child_component.is_none() {
                let has_template_children = def
                    .get("templateChildren")
                    .and_then(|v| v.as_array())
                    .is_some_and(|children| !children.is_empty());
                if has_template_children
                    && let Some(name) = def.get("name").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
                {
                    child_component = Some(name.to_string());
                }
            }
        }
    }

    if selectors.is_empty() {
        return None;
    }

    let selector_list = selectors
        .iter()
        .map(|selector| format!("'{}'", selector))
        .collect::<Vec<_>>()
        .join(", ");
    let mut hint = format!(
        "Angular components detected (selectors: {}). Find parent templates: xray_callers method=[\"{}\"] direction='up'.",
        selector_list,
        selectors[0],
    );

    if let Some(name) = child_component {
        hint.push_str(&format!(
            " Find child components: xray_callers method=[\"{}\"] direction='down'.",
            name,
        ));
    }

    Some(hint)
}


/// Build the summary JSON object for the search response.
#[allow(clippy::too_many_arguments)]
fn build_search_summary(
    index: &DefinitionIndex,
    defs_json: &[Value],
    args: &DefinitionSearchArgs,
    total_results: usize,
    stats_info: &StatsFilterInfo,
    term_breakdown: &Option<Value>,
    total_body_lines_emitted: usize,
    total_body_lines_available: usize,
    search_elapsed: std::time::Duration,
    ctx: &HandlerContext,
    content_idx: Option<&ContentIndex>,
) -> Value {
    let active_definitions: usize = index.file_index.values().map(|v| v.len()).sum();
    let mut summary = json!({
        "totalResults": total_results,
        "returned": defs_json.len(),
        "searchTimeMs": search_elapsed.as_secs_f64() * 1000.0,
        "indexFiles": index.files.len(),
        "totalDefinitions": active_definitions,
    });

    // Hint: kind="property" returning 0 results for TypeScript — suggest kind="field"
    if total_results == 0
        && let Some(ref kind_str) = args.kind_filter
            && kind_str.eq_ignore_ascii_case("property") {
                // Check if there ARE "field" definitions that would match the same filters
                let has_fields = index.kind_index.get(&DefinitionKind::Field)
                    .map(|v| !v.is_empty())
                    .unwrap_or(false);
                if has_fields {
                    summary["hint"] = json!(
                        "kind='property' returned 0 results. In TypeScript, class members are indexed as kind='field', \
                         while only interface property signatures use kind='property'. Try kind='field' instead."
                    );
                }
            }

    // Hint for large transitive hierarchies
    if args.base_type_transitive && total_results > 5000
        && let Some(ref bt) = args.base_type_filter {
            summary["hint"] = json!(format!(
                "Hierarchy of '{}' has {} transitive descendants. Consider adding 'kind' or 'file' filters to narrow results.",
                bt, total_results
            ));
        }

    // Hint: name+kind mismatch — user asked for name=X with kind=method/property/field,
    // but X is actually a class/interface/struct. Suggest using parent=X instead.
    if let Some(ref kind_str) = args.kind_filter {
        let is_member_kind = kind_str.eq_ignore_ascii_case("method")
            || kind_str.eq_ignore_ascii_case("property")
            || kind_str.eq_ignore_ascii_case("field")
            || kind_str.eq_ignore_ascii_case("constructor");
        if is_member_kind
            && total_results > 0
            && summary.get("hint").is_none()
        {
            // Check if ALL returned results are type-level (class/interface/struct/enum/record)
            let all_type_level = defs_json.iter().all(|d| {
                d.get("kind").and_then(|k| k.as_str()).map(|k| {
                    matches!(k, "class" | "interface" | "struct" | "enum" | "record")
                }).unwrap_or(false)
            });
            if let (true, Some(name_val)) = (all_type_level, args.name_filter.as_ref()) {
                let first_kind = defs_json.first()
                    .and_then(|d| d.get("kind").and_then(|k| k.as_str()))
                    .unwrap_or("class");
                summary["hint"] = json!(format!(
                    "'{}' is a {}. To find its members, use parent='{}' with kind='{}' instead of name='{}'.",
                    name_val, first_kind, name_val, kind_str, name_val
                ));
            }
        }
    }

    // ─── Zero-result hints (A/B/C/D) ────────────────────────────────
    // Generate contextual hints when search returns 0 results to help LLM self-correct.
    // Only one hint per query (first matching wins). Guards ensure no overwrite of existing hints.
    if total_results == 0 {
        generate_zero_result_hints(index, args, &mut summary, ctx, content_idx);
    }

    if index.parse_errors > 0 {
        summary["readErrors"] = json!(index.parse_errors);
    }
    if index.lossy_file_count > 0 {
        summary["lossyUtf8Files"] = json!(index.lossy_file_count);
    }
    if args.include_body {
        summary["totalBodyLinesReturned"] = json!(total_body_lines_emitted);
        if total_body_lines_emitted < total_body_lines_available {
            summary["totalBodyLinesAvailable"] = json!(total_body_lines_available);
        }
    }
    if let Some(ref sort_field) = args.sort_by {
        summary["sortedBy"] = json!(sort_field);
    }
    if stats_info.applied {
        summary["statsFiltersApplied"] = json!(true);
        summary["afterStatsFilter"] = json!(total_results);
        summary["beforeStatsFilter"] = json!(stats_info.before_count);
    }
    if args.include_code_stats && index.code_stats.is_empty() {
        summary["codeStatsAvailable"] = json!(false);
    }
    if let Some(breakdown) = term_breakdown {
        summary["termBreakdown"] = breakdown.clone();
    }
    if let Some(missing) = compute_missing_terms(index, defs_json, args) {
        summary["missingTerms"] = missing;
    }
    if let Some(hint) = angular_component_next_step_hint(defs_json) {
        summary["nextStepHint"] = json!(hint);
    }
    inject_branch_warning(&mut summary, ctx);
    inject_index_degraded(&mut summary, index.worker_panics);

    summary
}

// ─── Utility functions ───────────────────────────────────────────────

/// Extract a numeric value from CodeStats for sorting.
fn get_sort_value(stats: Option<&CodeStats>, def: &DefinitionEntry, field: &str) -> u32 {
    match field {
        "lines" => def.line_end.saturating_sub(def.line_start) + 1,
        _ => {
            let s = match stats {
                Some(s) => s,
                None => return 0,
            };
            match field {
                "cyclomaticComplexity" => s.cyclomatic_complexity as u32,
                "cognitiveComplexity" => s.cognitive_complexity as u32,
                "maxNestingDepth" => s.max_nesting_depth as u32,
                "paramCount" => s.param_count as u32,
                "returnCount" => s.return_count as u32,
                "callCount" => s.call_count as u32,
                "lambdaCount" => s.lambda_count as u32,
                _ => 0,
            }
        }
    }
}

/// Cross-validate definition index files against the file-list index on disk.
///
/// Loads the FileIndex from disk (adhoc, not kept in memory), then compares:
/// - Files in file-list but missing from definition index (filtered by def extensions)
/// - Files in definition index but missing from file-list
///
/// Returns a JSON object with the cross-validation results.
fn cross_validate_indexes(
    def_index: &crate::definitions::DefinitionIndex,
    server_dir: &str,
    index_base: &std::path::Path,
) -> serde_json::Value {
    // Try to load FileIndex from disk
    let file_index = match crate::index::load_index(server_dir, index_base) {
        Ok(fi) => fi,
        Err(_) => {
            return serde_json::json!({
                "status": "skipped",
                "reason": "File-list index not found on disk. Run xray_reindex or xray_fast first."
            });
        }
    };

    let def_extensions: std::collections::HashSet<String> = def_index.extensions.iter()
        .map(|e| e.to_lowercase())
        .collect();

    // Build set of definition index file paths (lowercased for comparison)
    let def_files: std::collections::HashSet<String> = def_index.files.iter()
        .map(|f| f.to_lowercase())
        .collect();

    // Files in file-list matching definition extensions but NOT in definition index
    let mut in_filelist_not_in_defs: Vec<String> = Vec::new();
    for entry in &file_index.entries {
        if entry.is_dir { continue; }
        let ext = std::path::Path::new(&entry.path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .unwrap_or_default();
        if !def_extensions.contains(&ext) { continue; }
        if !def_files.contains(&entry.path.to_lowercase()) {
            in_filelist_not_in_defs.push(entry.path.clone());
        }
    }

    // Files in definition index but NOT in file-list
    let filelist_paths: std::collections::HashSet<String> = file_index.entries.iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.path.to_lowercase())
        .collect();

    let mut in_defs_not_in_filelist: Vec<String> = Vec::new();
    for def_file in &def_index.files {
        if !filelist_paths.contains(&def_file.to_lowercase()) {
            in_defs_not_in_filelist.push(def_file.clone());
        }
    }

    // Cap results to avoid huge output
    let max_report = 50;
    let total_missing_from_defs = in_filelist_not_in_defs.len();
    let total_missing_from_filelist = in_defs_not_in_filelist.len();
    in_filelist_not_in_defs.truncate(max_report);
    in_defs_not_in_filelist.truncate(max_report);

    serde_json::json!({
        "status": "ok",
        "fileListFiles": file_index.entries.len(),
        "defIndexFiles": def_index.files.len(),
        "inFileListNotInDefIndex": total_missing_from_defs,
        "inDefIndexNotInFileList": total_missing_from_filelist,
        "sampleMissingFromDefIndex": in_filelist_not_in_defs,
        "sampleMissingFromFileList": in_defs_not_in_filelist,
    })
}

fn normalize_base_type(type_name: &str) -> String {
    compact_base_type(&type_name.to_lowercase()).into_owned()
}

fn compact_base_type(type_name: &str) -> Cow<'_, str> {
    if type_name.chars().any(char::is_whitespace) {
        let mut compacted: String = type_name.chars()
            .filter(|character| !character.is_whitespace())
            .collect();
        if compacted.starts_with("global::") {
            compacted.drain(..8);
        }
        Cow::Owned(compacted)
    } else {
        Cow::Borrowed(type_name.strip_prefix("global::").unwrap_or(type_name))
    }
}

fn base_type_simple_name(type_name: &str) -> &str {
    let mut depth = 0_usize;
    let mut start = 0;
    for (offset, character) in type_name.char_indices() {
        match character {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            '.' | ':' if depth == 0 => start = offset + character.len_utf8(),
            _ => {}
        }
    }
    &type_name[start..]
}

fn base_type_matches(declared_type: &str, query: &str) -> bool {
    if !declared_type.contains(query) {
        return false;
    }
    let query_simple = base_type_simple_name(query);
    let declared_simple = base_type_simple_name(declared_type);
    let candidate = if query_simple == query { declared_simple } else { declared_type };
    let candidate = if query_simple.contains('<') {
        candidate
    } else {
        let generic_suffix_len = declared_simple.find('<')
            .map_or(0, |offset| declared_simple.len() - offset);
        &candidate[..candidate.len() - generic_suffix_len]
    };
    candidate == query
}

/// Traverse outer base-type names only, with a maximum of 10 inheritance edges.
/// Descendant lookup is name-only: namespaces and generic substitutions are not resolved.
fn collect_transitive_base_type_indices(
    index: &crate::definitions::DefinitionIndex,
    base_type_name: &str,
) -> Vec<u32> {
    const MAX_BFS_DEPTH: usize = 10;

    let mut result: Vec<u32> = Vec::new();
    let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut queue: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut descendants: HashMap<String, Vec<u32>> = HashMap::new();

    let seed_name = base_type_simple_name(base_type_name).split('<').next().unwrap();
    visited.insert(seed_name.to_string());
    for (key, indices) in &index.base_type_index {
        let declared_type = compact_base_type(key);
        let outer_name = base_type_simple_name(&declared_type).split('<').next().unwrap();
        descendants.entry(outer_name.to_string()).or_default().extend(indices);
        if base_type_matches(&declared_type, base_type_name) {
            result.extend(indices);
            for &def_idx in indices {
                if let Some(def) = index.definitions.get(def_idx as usize) {
                    let name = def.name.to_lowercase();
                    if visited.insert(name.clone()) {
                        queue.push_back(name);
                    }
                }
            }
        }
    }

    let mut depth = 1;
    while !queue.is_empty() && depth < MAX_BFS_DEPTH {
        let level_size = queue.len();
        for _ in 0..level_size {
            let current_type = queue.pop_front().unwrap();
            if let Some(indices) = descendants.get(&current_type) {
                result.extend(indices);
                for &def_idx in indices {
                    if let Some(def) = index.definitions.get(def_idx as usize) {
                        let name = def.name.to_lowercase();
                        if visited.insert(name.clone()) {
                            queue.push_back(name);
                        }
                    }
                }
            }
        }
        depth += 1;
    }

    // Deduplicate
    result.sort_unstable();
    result.dedup();
    result
}

// ─── Auto-correction for 0 results ───────────────────────────────────

/// Attempt to auto-correct the query when 0 results are found.
/// Tries two corrections in priority order:
/// A. Kind mismatch — remove kind filter, find the correct kind, re-run
/// B. Nearest name match — fix name to nearest match (≥85% similarity), re-run
///
/// Returns `Some(ToolCallResult)` with corrected results + resultStatus correction metadata,
/// or `None` if no correction produced results.
fn attempt_auto_correction(
    index: &DefinitionIndex,
    original_args: &DefinitionSearchArgs,
    search_start: Instant,
    ctx: &HandlerContext,
    content_idx: Option<&ContentIndex>,
    page_request: &PageRequest,
) -> Option<ToolCallResult> {
    if !original_args.auto_correct || original_args.exact_name_only {
        return None;
    }

    // A. Kind mismatch: kind filter is set + name/file filter exists
    if let Some(ref original_kind) = original_args.kind_filter
        && (original_args.name_filter.is_some() || original_args.file_filter.is_some())
            && let Some(result) = try_kind_correction(index, original_args, original_kind, search_start, ctx, content_idx, page_request) {
                return Some(result);
            }

    // B. Nearest name match (≥85% similarity)
    if let Some(ref original_name) = original_args.name_filter
        && !original_args.use_regex
            && let Some(result) = try_name_correction(index, original_args, original_name, search_start, ctx, content_idx, page_request) {
                return Some(result);
            }

    None
}

/// Try auto-correcting a kind mismatch.
/// Removes the kind filter, collects candidates, finds the most common kind,
/// then re-runs the full pipeline with the corrected kind.
fn try_kind_correction(
    index: &DefinitionIndex,
    original_args: &DefinitionSearchArgs,
    original_kind: &str,
    search_start: Instant,
    ctx: &HandlerContext,
    content_idx: Option<&ContentIndex>,
    page_request: &PageRequest,
) -> Option<ToolCallResult> {
    let mut probe_args = original_args.clone();
    probe_args.kind_filter = None;

    let file_scope = probe_args.file_filter_terms.as_ref()
        .map(|_| ResolvedDefinitionFileScope::resolve(index, &probe_args));
    let candidate_selection = collect_candidates_in_scope(
        index,
        &probe_args,
        file_scope.as_ref(),
    ).ok()?;
    let filtered = apply_entry_filters_in_scope(
        index,
        &candidate_selection.indices,
        &probe_args,
        file_scope.is_some(),
    );

    if filtered.is_empty() {
        return None;
    }

    // Summarize available kinds for the correction message
    let mut kind_counts: HashMap<&str, usize> = HashMap::new();
    for (_, def) in &filtered {
        *kind_counts.entry(def.kind.as_str()).or_insert(0) += 1;
    }
    let mut kinds_sorted: Vec<(&&str, &usize)> = kind_counts.iter().collect();
    kinds_sorted.sort_by(|a, b| b.1.cmp(a.1));
    let kinds_str: Vec<String> = kinds_sorted.iter()
        .map(|(k, c)| format!("{} {}", c, k))
        .collect();

    // Return ALL results without kind filter (don't guess which kind the user wanted)
    let mut corrected_args = original_args.clone();
    corrected_args.kind_filter = None;

    run_corrected_search(index, &corrected_args, search_start, ctx, content_idx, page_request, json!({
        "type": "kindCorrected",
        "original": { "kind": original_kind },
        "corrected": { "kind": null },
        "availableKinds": kinds_str.join(", "),
        "reason": format!(
            "kind='{}' returned 0 results. Removed kind filter — found {} definitions ({})",
            original_kind, filtered.len(), kinds_str.join(", ")
        ),
    }))
}

/// Try auto-correcting a name mismatch via nearest match (≥85% Jaro-Winkler).
/// Finds the closest name in the definition index and re-runs the search.
const AUTO_CORRECT_NAME_THRESHOLD: f64 = 0.80;
/// Minimum length ratio (shorter/longer) for auto-correction to fire.
/// Prevents partial-match corrections like "xray_definitions" → "search" (ratio 6/18 = 0.33).
const AUTO_CORRECT_MIN_LENGTH_RATIO: f64 = 0.6;

fn try_name_correction(
    index: &DefinitionIndex,
    original_args: &DefinitionSearchArgs,
    original_name: &str,
    search_start: Instant,
    ctx: &HandlerContext,
    content_idx: Option<&ContentIndex>,
    page_request: &PageRequest,
) -> Option<ToolCallResult> {
    let search_lower = original_name.to_lowercase();
    let mut best_name: Option<String> = None;
    let mut best_score: f64 = 0.0;

    for index_name in index.name_index.keys() {
        // Length-ratio prefilter for `try_name_correction` (bug #5 in
        // docs/bug-reports/bug-report_xray-unbounded-work-hot-paths_2026-05-03.md).
        //
        // The same `length_ratio < AUTO_CORRECT_MIN_LENGTH_RATIO` guard
        // already existed BELOW the score check before this commit; moving
        // it BEFORE the per-name `name_similarity()` call is purely a perf
        // refactor and does not change which corrections fire. The trade-off
        // (Jaro-Winkler can score `cheeseburger` vs `cheese` at ~0.90 even
        // with length_ratio 0.5 — see review finding #1) was accepted by the
        // pre-fix code and is preserved as-is here. A safer Jaro-aware
        // prefilter is tracked as deferred work in the bug report.
        let len_ratio = search_lower.len().min(index_name.len()) as f64
            / search_lower.len().max(index_name.len()) as f64;
        if len_ratio < AUTO_CORRECT_MIN_LENGTH_RATIO {
            continue;
        }
        let score = name_similarity(&search_lower, index_name);
        if score >= AUTO_CORRECT_NAME_THRESHOLD && score > best_score {
            // Length-ratio guard already applied above; keep the versioned-name
            // exclusion here because it depends on the actual string content,
            // not just lengths.
            if is_versioned_name_mismatch(&search_lower, index_name) {
                continue;
            }
            best_score = score;
            best_name = Some(index_name.clone());
        }
    }

    let corrected_name = best_name?;

    let mut corrected_args = original_args.clone();
    corrected_args.name_filter = Some(corrected_name.clone());

    run_corrected_search(index, &corrected_args, search_start, ctx, content_idx, page_request, json!({
        "type": "nameCorrected",
        "original": { "name": original_name },
        "corrected": { "name": &corrected_name },
        "similarity": format!("{:.0}%", best_score * 100.0),
        "reason": format!(
            "name='{}' returned 0 results, auto-corrected to name='{}' ({:.0}% similarity)",
            original_name, corrected_name, best_score * 100.0
        ),
    }))
}

/// Execute the full search pipeline with corrected args and resultStatus correction metadata.
/// Returns `Some(ToolCallResult)` if the corrected search produces results, `None` otherwise.
fn run_corrected_search(
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
    search_start: Instant,
    ctx: &HandlerContext,
    content_idx: Option<&ContentIndex>,
    page_request: &PageRequest,
    auto_correction: Value,
) -> Option<ToolCallResult> {
    let file_scope = args.file_filter_terms.as_ref()
        .map(|_| ResolvedDefinitionFileScope::resolve(index, args));
    let candidate_selection = collect_candidates_in_scope(index, args, file_scope.as_ref()).ok()?;
    let scope_telemetry = file_scope.as_ref().map(|scope| DefinitionScopeTelemetry {
        candidate_definitions_before_file_scope: candidate_selection.before_file_scope,
        candidate_definitions_after_file_scope: candidate_selection.indices.len(),
        scope_files: scope.file_count(),
        scope_resolution_duration: scope.resolution_duration,
        diagnostic: scope.diagnostic.clone(),
    });
    let candidates = candidate_selection.indices;
    let def_to_term = candidate_selection.def_to_term;
    let mut results = apply_entry_filters_in_scope(
        index,
        &candidates,
        args,
        file_scope.is_some(),
    );

    // Apply stats filters (ignore error — correction is best-effort)
    let stats_info = apply_stats_filters(index, &mut results, args).ok()?;

    let total_results = results.len();
    if total_results == 0 {
        return None; // Correction didn't produce results
    }

    let term_breakdown = compute_term_breakdown(&results, &def_to_term, args);
    sort_results(&mut results, index, args);

    let offset = page_request.offset.min(results.len());
    results.drain(..offset);
    if args.max_results > 0 && results.len() > args.max_results {
        results.truncate(args.max_results);
    }

    let search_elapsed = search_start.elapsed();

    Some(format_search_output(
        index, &results, args, total_results, &stats_info,
        &term_breakdown, search_elapsed, ctx, content_idx,
        scope_telemetry.as_ref(), page_request, Some(auto_correction),
    ))
}


// ─── Zero-result hint generation ─────────────────────────────────────

/// Generate contextual hints when xray_definitions returns 0 results.
/// Helps LLMs self-correct common mistakes (wrong kind, typos, wrong tool).
///
/// Hint priority (first matching wins, via `.or_else()` chain):
/// E. Unsupported extension — file filter has an extension not in the definition index
/// A. Wrong `kind` — definitions exist with same name/file but different kind
/// C. File has definitions — file matches but other filters (name/kind/parent) are too narrow
/// F. File fuzzy match — nearest file path when file filter returns 0 results
/// B. Nearest name — typo/wrong name, suggest closest match by edit distance
/// D. Name in content index — name exists as text but not as an AST definition name
/// Hint E: File filter extension not supported by definition index.
/// Must be checked FIRST — most actionable hint for unsupported file types.
fn hint_unsupported_extension(
    args: &DefinitionSearchArgs,
    ctx: &HandlerContext,
) -> Option<String> {
    if ctx.def_extensions.is_empty() {
        return None;
    }
    let ff = args.file_filter.as_ref()?;
    let terms: Vec<&str> = ff.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    for term in &terms {
        if let Some(dot_pos) = term.rfind('.') {
            let ext_lower = term[dot_pos + 1..].to_lowercase();

            // XML extensions are handled by on-demand parsing, not the definition index.
            // If we reach this hint, it means the on-demand handler didn't activate
            // (e.g., no containsLine or name filter was specified). Delegate the UX
            // phrasing to the `xml_on_demand` module so the copy lives in one place.
            #[cfg(feature = "lang-xml")]
            if crate::definitions::parser_xml::is_xml_extension(&ext_lower) {
                return Some(super::xml_on_demand::hint_for_xml_extension(&ext_lower));
            }

            if !ext_lower.is_empty()
                && !ctx.def_extensions.iter().any(|e| e == &ext_lower)
            {
                let def_supported = ctx.def_extensions.iter()
                    .map(|e| format!(".{}", e)).collect::<Vec<_>>().join(", ");

                let content_exts: Vec<&str> = ctx.server_ext.split(',')
                    .map(|s| s.trim()).collect();
                let in_content_index = content_exts.iter()
                    .any(|e| e.eq_ignore_ascii_case(&ext_lower));

                if in_content_index {
                    return Some(format!(
                        "Extension '.{}' is not in the definition index (AST parsing supports: {}). \
                         However, .{} files ARE indexed in the content index. \
                         Use xray_grep terms='<query>' ext='{}' showLines=true for content search.",
                        ext_lower, def_supported, ext_lower, ext_lower
                    ));
                } else {
                    return Some(format!(
                        "Extension '.{}' is not supported by any index \
                         (definition index supports: {}, content index supports: {}). \
                         Use read_file to access this file directly.",
                        ext_lower, def_supported, ctx.server_ext
                    ));
                }
            }
        }
    }
    None
}

/// Hint A: Wrong kind — find what kinds exist for matching name/file.
fn collect_hint_candidates<'a>(
    index: &'a DefinitionIndex,
    args: &DefinitionSearchArgs,
) -> Option<Vec<(u32, &'a DefinitionEntry)>> {
    let file_scope = args.file_filter_terms.as_ref()
        .map(|_| ResolvedDefinitionFileScope::resolve(index, args));
    let selection = collect_candidates_in_scope(index, args, file_scope.as_ref()).ok()?;
    let mut results = apply_entry_filters_in_scope(
        index,
        &selection.indices,
        args,
        file_scope.is_some(),
    );
    apply_stats_filters(index, &mut results, args).ok()?;
    Some(results)
}

fn hint_wrong_kind(
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
) -> Option<String> {
    if args.kind_filter.is_none()
        || (args.name_filter.is_none() && args.file_filter.is_none())
    {
        return None;
    }
    let kind_str = args.kind_filter.as_ref().unwrap();
    let mut relaxed_args = args.clone();
    relaxed_args.kind_filter = None;
    let candidates = collect_hint_candidates(index, &relaxed_args)?;
    let mut kind_counts: HashMap<&str, usize> = HashMap::new();
    for (_, definition) in candidates {
        *kind_counts.entry(definition.kind.as_str()).or_insert(0) += 1;
    }

    if kind_counts.is_empty() {
        return None;
    }
    let total: usize = kind_counts.values().sum();
    let mut kinds_sorted: Vec<(&&str, &usize)> = kind_counts.iter().collect();
    kinds_sorted.sort_by(|a, b| b.1.cmp(a.1));
    let kinds_str: Vec<String> = kinds_sorted.iter()
        .map(|(k, c)| format!("{} {}", c, k))
        .collect();
    let top_kind = kinds_sorted[0].0;
    Some(format!(
        "0 results with kind='{}'. Without kind filter: {} definitions found ({}). Did you mean kind='{}'?",
        kind_str, total, kinds_str.join(", "), top_kind
    ))
}

/// Hint C: File has definitions but other filters (name/kind/parent) are too narrow.
fn hint_file_has_defs_but_filters_narrow(
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
) -> Option<String> {
    let ff = args.file_filter.as_ref()?;
    let mut matching_file_defs = 0usize;
    let mut matching_kinds: HashMap<&str, usize> = HashMap::new();

    for (&file_id, def_indices) in &index.file_index {
        if file_matches_filter(index, file_id, ff) {
            for &idx in def_indices {
                if let Some(def) = index.definitions.get(idx as usize) {
                    matching_file_defs += 1;
                    *matching_kinds.entry(def.kind.as_str()).or_insert(0) += 1;
                }
            }
        }
    }

    if matching_file_defs == 0 {
        return None;
    }
    let mut kinds_sorted: Vec<(&&str, &usize)> = matching_kinds.iter().collect();
    kinds_sorted.sort_by(|a, b| b.1.cmp(a.1));
    let kinds_str: Vec<String> = kinds_sorted.iter()
        .map(|(k, c)| format!("{} {}", c, k))
        .collect();

    let mut extra = String::new();

    // Cross-file hint: check if name matches exist in OTHER files
    if let Some(ref name) = args.name_filter {
        let mut relaxed_args = args.clone();
        relaxed_args.file_filter = None;
        relaxed_args.file_filter_terms = None;
        relaxed_args.file_filter_raw.clear();
        let candidates = collect_hint_candidates(index, &relaxed_args).unwrap_or_default();

        let mut cross_file_paths: Vec<String> = Vec::new();
        for (_, definition) in candidates {
            if !file_matches_filter(index, definition.file_id, ff)
                && let Some(path) = index.files.get(definition.file_id as usize) {
                    let short = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
                    if !cross_file_paths.contains(&short) {
                        cross_file_paths.push(short);
                    }
                }
        }
        cross_file_paths.sort();
        cross_file_paths.truncate(3);

        if !cross_file_paths.is_empty() {
            extra.push_str(&format!(
                " Found '{}' in {} — consider removing file filter or using file='{}'.",
                name, cross_file_paths.join(", "), cross_file_paths[0]
            ));
        } else {
            extra.push_str(" xray_definitions searches AST definition names, not string content. Use xray_grep for content search.");
        }
    }

    Some(format!(
        "File '{}' has {} definitions ({}), but none match your other filters (name/kind/parent).{}",
        ff, matching_file_defs, kinds_str.join(", "), extra
    ))
}

/// Hint F: File fuzzy-match — suggest nearest file path when file filter returns 0 results.
fn hint_file_fuzzy_match(
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
) -> Option<String> {
    let ff = args.file_filter.as_ref()?;
    let normalize = |s: &str| -> String {
        s.replace(['\\', '/', '-', '_'], "").to_lowercase()
    };
    let ff_normalized = normalize(ff);
    if ff_normalized.is_empty() {
        return None;
    }

    let mut best_match: Option<(String, usize)> = None;
    let mut seen_paths: std::collections::HashSet<String> = std::collections::HashSet::new();

    for (file_id, def_indices) in &index.file_index {
        if let Some(file_path) = index.files.get(*file_id as usize) {
            let path_lower = file_path.replace('\\', "/").to_lowercase();
            let path_normalized = normalize(&path_lower);
            if path_normalized.contains(&ff_normalized)
                && seen_paths.insert(path_lower.clone()) {
                    for segment in path_lower.split('/') {
                        let seg_normalized = normalize(segment);
                        if seg_normalized.contains(&ff_normalized) || ff_normalized.contains(&seg_normalized) {
                            let count = def_indices.len();
                            match &best_match {
                                None => {
                                    best_match = Some((segment.to_string(), count));
                                }
                                Some((previous_path, prev_count)) => {
                                    if count > *prev_count || (count == *prev_count && segment.len() > previous_path.len()) {
                                        best_match = Some((segment.to_string(), count));
                                    }
                                }
                            }
                        }
                    }
                }
        }
    }

    let (nearest_path, def_count) = best_match?;
    Some(format!(
        "No definitions found for file='{}'. Nearest match: '{}' ({} definitions). Retry with file='{}'.",
        ff, nearest_path, def_count, nearest_path
    ))
}

/// Hint B: Nearest name match — suggest closest name by edit distance.
fn hint_nearest_name(
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
) -> Option<String> {
    if args.use_regex {
        return None;
    }
    let search_name = args.name_filter.as_ref()?.to_lowercase();
    let mut best_match: Option<(String, usize)> = None;
    let mut best_score: f64 = 0.0;

    for (name, indices) in &index.name_index {
        // NOTE: bug #5 explored adding a length-ratio prefilter here for the
        // same reason as `try_name_correction`. Reverted: this site is the
        // observability-only `hint_nearest_name` path. A length-ratio gate
        // would silently suppress valid Jaro-Winkler matches — e.g.
        // `cheeseburger` vs `cheese` has length_ratio 0.5 but Jaro-Winkler
        // ~0.90 (above the 0.80 threshold). For the auto-correction path
        // the same gate is acceptable because the existing pre-fix code
        // already had it; here it would be a fresh behavior change. The
        // perf hole is documented in the bug report's "deferred" section.
        let score = name_similarity(&search_name, name);
        if score > best_score && score > 0.8 {
            best_score = score;
            best_match = Some((name.clone(), indices.len()));
        }
    }

    let (name, count) = best_match?;
    Some(format!(
        "0 results for name='{}'. Nearest match: '{}' ({} definitions, similarity {:.0}%)",
        search_name, name, count, best_score * 100.0
    ))
}

/// Hint D: Name found in content index but not in definitions.
fn hint_name_in_content_not_defs(
    args: &DefinitionSearchArgs,
    ctx: &HandlerContext,
    content_idx: Option<&ContentIndex>,
) -> Option<String> {
    let name = args.name_filter.as_ref()?;
    if !ctx.content_ready.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    let content_idx = content_idx?;
    let terms = requested_name_terms(args);
    let display_terms = name.split(',')
        .map(str::trim)
        .filter(|term| !term.is_empty());
    let matches: Vec<(&str, usize)> = terms.iter()
        .zip(display_terms)
        .filter_map(|(term, display)| content_idx.index.get(term).map(|postings| (display, postings.len())))
        .collect();
    if matches.is_empty() {
        return None;
    }
    if terms.len() == 1 {
        return Some(format!(
            "'{}' not found as an AST definition name, but appears in {} files as text content. \
             xray_definitions searches structural names (classes, methods, etc.), not arbitrary text. \
             Use xray_grep terms='{}' for content search.",
            name, matches[0].1, name
        ));
    }

    let details = matches.iter()
        .map(|(term, count)| format!("'{}' in {} file{}", term, count, if *count == 1 { "" } else { "s" }))
        .collect::<Vec<_>>()
        .join(", ");
    let grep_terms = matches.iter()
        .map(|(term, _)| format!("'{}'", term))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "Requested names were not found as AST definition names. Text content matches: {}. \
         Use xray_grep terms=[{}] for content search.",
        details, grep_terms
    ))
}

/// Orchestrator: generate zero-result hints with priority chain.
fn generate_zero_result_hints(
    index: &DefinitionIndex,
    args: &DefinitionSearchArgs,
    summary: &mut Value,
    ctx: &HandlerContext,
    content_idx: Option<&ContentIndex>,
) {
    let hint = hint_unsupported_extension(args, ctx)
        .or_else(|| hint_wrong_kind(index, args))
        .or_else(|| hint_file_has_defs_but_filters_narrow(index, args))
        .or_else(|| hint_file_fuzzy_match(index, args));
    let hint = if hint.is_some() || !fuzzy_name_suggestions_enabled(args) {
        hint
    } else {
        hint_nearest_name(index, args)
    };
    let hint = hint.or_else(|| hint_name_in_content_not_defs(args, ctx, content_idx));

    if let Some(hint_text) = hint {
        summary["hint"] = json!(hint_text);
    }
}

// ─── Auto-summary for broad queries ──────────────────────────────────

/// Container kinds eligible for topDefinitions (classes, interfaces, etc.)
const CONTAINER_KINDS: &[DefinitionKind] = &[
    DefinitionKind::Class,
    DefinitionKind::Interface,
    DefinitionKind::Struct,
    DefinitionKind::Enum,
    DefinitionKind::Record,
];

/// Check whether auto-summary should activate instead of returning truncated entries.
/// Conditions: broad query (no name filter, no body) with more results than maxResults.
fn should_auto_summary(args: &DefinitionSearchArgs, total_results: usize) -> bool {
    total_results > args.max_results && can_auto_summary(args)
}

fn can_auto_summary(args: &DefinitionSearchArgs) -> bool {
    args.max_results > 0
        && args.name_filter.is_none()
        && !args.include_body
        && args.sort_by.is_none() // sortBy means user wants ranked individual results, not summary
}

/// Internal accumulator for grouping definitions by directory.
#[derive(Default)]
struct AutoSummaryGroup {
    counts: HashMap<String, usize>,
    /// (name, line_count) for container kinds — used to pick topDefinitions
    containers: Vec<(String, u32)>,
}

impl AutoSummaryGroup {
    fn add(&mut self, def: &DefinitionEntry) {
        let kind_name = def.kind.as_str().to_string();
        *self.counts.entry(kind_name).or_insert(0) += 1;
        if CONTAINER_KINDS.contains(&def.kind) {
            let line_count = def.line_end.saturating_sub(def.line_start) + 1;
            self.containers.push((def.name.clone(), line_count));
        }
    }

    fn total(&self) -> usize {
        self.counts.values().sum()
    }

    fn top_definitions(&self, n: usize) -> Vec<String> {
        let mut sorted = self.containers.clone();
        sorted.sort_by_key(|b| std::cmp::Reverse(b.1));
        sorted.truncate(n);
        sorted.into_iter().map(|(name, _)| name).collect()
    }
}

/// Build a directory-grouped summary instead of returning truncated entries.
/// Called when should_auto_summary() returns true.
fn inject_definition_scope_telemetry(
    summary: &mut Value,
    telemetry: Option<&DefinitionScopeTelemetry>,
) {
    let Some(telemetry) = telemetry else {
        return;
    };

    summary["candidateDefinitionsBeforeFileScope"] =
        json!(telemetry.candidate_definitions_before_file_scope);
    summary["candidateDefinitionsAfterFileScope"] =
        json!(telemetry.candidate_definitions_after_file_scope);
    summary["scopeFiles"] = json!(telemetry.scope_files);
    summary["scopeDiagnostic"] = telemetry.diagnostic.to_json(
        summary["totalResults"].as_u64().unwrap_or(0) as usize,
        "definition_index",
    );
    summary["scopeResolutionMs"] =
        json!(telemetry.scope_resolution_duration.as_secs_f64() * 1000.0);
}


#[cfg(test)]
fn build_auto_summary(
    index: &DefinitionIndex,
    results: &[(u32, &DefinitionEntry)],
    args: &DefinitionSearchArgs,
    search_start: Instant,
    ctx: &HandlerContext,
) -> ToolCallResult {
    let page_request = parse_page_request_with_workspace(ctx, "xray_definitions", &json!({}), true)
        .expect("unpaginated test query");
    build_auto_summary_with_scope(
        index,
        results,
        args,
        search_start,
        ctx,
        None,
        &page_request,
    )
}

fn build_auto_summary_with_scope(
    index: &DefinitionIndex,
    results: &[(u32, &DefinitionEntry)],
    args: &DefinitionSearchArgs,
    search_start: Instant,
    ctx: &HandlerContext,
    scope_telemetry: Option<&DefinitionScopeTelemetry>,
    page_request: &PageRequest,
) -> ToolCallResult {
    let total_results = results.len();
    let file_filter_base = args.file_filter.as_deref().unwrap_or("");
    // When the caller did not narrow with `file=`, group relative to the
    // workspace root so absolute paths don't collapse into a single "C:"
    // (Windows drive letter) or "" bucket.
    let group_base: &str = if file_filter_base.is_empty() {
        index.root.as_str()
    } else {
        file_filter_base
    };
    let mut groups: HashMap<String, AutoSummaryGroup> = HashMap::new();

    for (_, def) in results {
        let file_path = match index.files.get(def.file_id as usize) {
            Some(p) => p.as_str(),
            None => continue,
        };
        let group_key = extract_group_directory(file_path, group_base);
        groups.entry(group_key).or_default().add(def);
    }

    // Sort groups by total count desc
    let mut sorted_groups: Vec<(String, AutoSummaryGroup)> = groups.into_iter().collect();
    sorted_groups.sort_by_key(|b| std::cmp::Reverse(b.1.total()));

    // Format JSON groups
    let groups_json: Vec<Value> = sorted_groups.iter().map(|(dir, data)| {
        let top = data.top_definitions(3);
        json!({
            "directory": dir,
            "total": data.total(),
            "counts": data.counts,
            "topDefinitions": top,
        })
    }).collect();

    let hint = "No individual definition was selected. Refine the discovery query within its original scope and exclusions before choosing an exact read.";

    let active_definitions: usize = index.file_index.values().map(|v| v.len()).sum();
    let mut summary = json!({
        "totalResults": total_results,
        "returned": 0,
        "autoSummaryMode": true,
        "searchTimeMs": search_start.elapsed().as_secs_f64() * 1000.0,
        "indexFiles": index.files.len(),
        "totalDefinitions": active_definitions,
    });
    inject_definition_scope_telemetry(&mut summary, scope_telemetry);
    inject_branch_warning(&mut summary, ctx);
    inject_index_degraded(&mut summary, index.worker_panics);

    let mut result_status = build_result_status(
        "summary_only",
        false,
        false,
        false,
        "index_map",
        vec!["auto_summary_threshold".to_string()],
    );
    add_collection_accounting(
        &mut result_status,
        json!({ "definitions": 0, "groups": sorted_groups.len() }),
        json!({ "definitions": total_results, "groups": sorted_groups.len() }),
    );
    let mut page = build_page_status("definitions", page_request, 0, total_results, true);
    page["nextOffset"] = json!(0);
    page["continuationToken"] = json!(continuation_token(
        page_request.index_epoch, 0, &page_request.query_fingerprint,
    ));
    result_status["page"] = page;
    let output = json!({
        "autoSummary": {
            "groups": groups_json,
            "totalDefinitions": total_results,
            "groupCount": sorted_groups.len(),
            "hint": hint,
        },
        "summary": summary,
    });
    let output = attach_definition_index_result_status(output, result_status, index);

    ToolCallResult::success(json_to_string(&output))
}

/// Extract the group directory from a file path relative to a file_filter base.
///
/// If file_filter="Services/", file_path=".../Services/Auth/UserService.cs" → "Auth"
/// If the file is directly in base: ".../Services/Helpers.cs" → "(root)"
/// Without file_filter: groups by first path component.
fn extract_group_directory(file_path: &str, file_filter_base: &str) -> String {
    let normalized = file_path.replace('\\', "/");

    // Find where the base ends in the file path (case-insensitive)
    let relative = if !file_filter_base.is_empty() {
        let base_norm = file_filter_base.replace('\\', "/").to_lowercase();
        let lower = normalized.to_lowercase();
        if let Some(pos) = lower.find(&base_norm) {
            &normalized[pos + base_norm.len()..]
        } else {
            &normalized
        }
    } else {
        &normalized
    };

    // Strip leading slash
    let relative = relative.strip_prefix('/').unwrap_or(relative);

    // Defensive strip of a Windows drive prefix (e.g. `C:`) left over when
    // the input was an absolute Windows path and no base relativization
    // happened (no `file=` scope, or base not found in path). Without this,
    // every absolute Windows path collapses to a single `C:` bucket.
    // Only fires when the ORIGINAL path actually started with `X:/` — avoids
    // mis-stripping a legitimate Unix directory literally named `c:`.
    let relative = if path_is_absolute_windows(&normalized) {
        match relative.split_once('/') {
            Some((head, tail)) if is_windows_drive(head) => tail,
            _ => relative,
        }
    } else {
        relative
    };

    // Take first path component as group
    if let Some(sep_pos) = relative.find('/') {
        relative[..sep_pos].to_string()
    } else {
        "(root)".to_string()
    }
}

fn is_windows_drive(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn path_is_absolute_windows(normalized: &str) -> bool {
    let bytes = normalized.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'/'
}

/// Check if a file (by file_id) matches a comma-separated file filter string.
fn file_matches_filter(index: &DefinitionIndex, file_id: u32, filter: &str) -> bool {
    let path = match index.files.get(file_id as usize) {
        Some(p) => p,
        None => return false,
    };
    let path_lower = path.replace('\\', "/").to_lowercase();
    let terms: Vec<String> = filter.split(',')
        .map(|s| s.trim().replace('\\', "/").to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    terms.iter().any(|t| path_lower.contains(t.as_str()))
}


#[cfg(test)]
#[path = "definitions_tests.rs"]
mod tests;
