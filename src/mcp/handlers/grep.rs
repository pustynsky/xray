//! xray_grep handler: token search, substring search, phrase search.

#[cfg(test)]
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tracing::{debug, info, warn};

use crate::mcp::protocol::ToolCallResult;
use crate::{read_file_lossy, tokenize, ContentIndex};
use crate::phrase_search::collect_phrase_line_candidates;
#[cfg(test)]
use crate::phrase_search::intersect_sorted_unique;
use crate::index::build_trigram_index_from_tokens;
use code_xray::{normalize_identifier_for_file_stem, score_token_tf_idf};

#[allow(unused_imports)] // `self` needed by test submodules for utils::ExcludePatterns
use super::utils::{self,
    build_line_content_from_matches, inject_branch_warning, is_under_dir, json_to_string,
    find_matching_tokens_for_term, matches_ext_filter, partition_verified_lines,
    read_enum_string_with_default, stale_lines_warning, stale_phrase_warning,
    validate_search_dir,
};
use super::file_scope::ResolvedFileScope;
use super::token_regex::{
    compile_token_regex_patterns, expand_compiled_token_regex_for_scope, RegexExpansion,
    TokenRegexStrategyOverride, TokenSearchTelemetry,
};
#[cfg(test)]
use super::token_regex::{
    expand_compiled_token_regex, RegexExpansionDedup, TOKEN_REGEX_PREVIEW_MAX,
};
use super::HandlerContext;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LexicalScoringModel {
    TfIdfFileStem,
    #[cfg(test)]
    SmoothedTfIdf,
    #[cfg(test)]
    Bm25 { k1: f64, b: f64 },
}

#[cfg(test)]
thread_local! {
    static TEST_LEXICAL_SCORING_MODEL: Cell<LexicalScoringModel> =
        const { Cell::new(LexicalScoringModel::TfIdfFileStem) };
}

fn active_lexical_scoring_model() -> LexicalScoringModel {
    #[cfg(test)]
    {
        TEST_LEXICAL_SCORING_MODEL.get()
    }
    #[cfg(not(test))]
    {
        LexicalScoringModel::TfIdfFileStem
    }
}

#[cfg(test)]
pub(crate) fn with_test_lexical_scoring_model<T>(
    model: LexicalScoringModel,
    action: impl FnOnce() -> T,
) -> T {
    TEST_LEXICAL_SCORING_MODEL.with(|active| {
        let previous = active.replace(model);
        struct Reset<'a> {
            active: &'a Cell<LexicalScoringModel>,
            previous: LexicalScoringModel,
        }
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.active.set(self.previous);
            }
        }
        let _reset = Reset { active, previous };
        action()
    })
}

#[allow(clippy::too_many_arguments)]
fn score_lexical_term(
    model: LexicalScoringModel,
    occurrences: usize,
    total_docs: f64,
    doc_freq: f64,
    tfidf_idf: f64,
    file_len: f64,
    #[cfg_attr(not(test), allow(unused_variables))]
    average_file_len: f64,
    file_path: &str,
    normalized_file_stem_term: Option<&str>,
) -> f64 {
    if total_docs <= 0.0 || doc_freq <= 0.0 {
        return 0.0;
    }
    let file_len = file_len.max(1.0);
    let frequency = occurrences as f64;
    match model {
        LexicalScoringModel::TfIdfFileStem => {
            score_token_tf_idf(
                frequency / file_len,
                tfidf_idf,
                file_path,
                normalized_file_stem_term,
            )
        }
        #[cfg(test)]
        LexicalScoringModel::SmoothedTfIdf => {
            let idf = ((total_docs + 1.0) / (doc_freq + 1.0)).ln() + 1.0;
            let average_file_len = average_file_len.max(1.0);
            let average_single_occurrence_tf =
                1.0_f64.ln_1p() / average_file_len.ln_1p();
            let tf = frequency.ln_1p()
                / file_len.ln_1p()
                / average_single_occurrence_tf
                / average_file_len;
            score_token_tf_idf(tf, idf, file_path, normalized_file_stem_term)
        }
        #[cfg(test)]
        LexicalScoringModel::Bm25 { k1, b } => {
            let idf = (1.0 + (total_docs - doc_freq + 0.5).max(0.0) / (doc_freq + 0.5)).ln();
            let average_file_len = average_file_len.max(1.0);
            let denominator = frequency
                + k1 * (1.0 - b + b * file_len / average_file_len);
            let term_score = if denominator > 0.0 {
                idf * frequency * (k1 + 1.0) / denominator / average_file_len
            } else {
                0.0
            };
            let file_stem_score = score_token_tf_idf(
                0.0,
                idf,
                file_path,
                normalized_file_stem_term,
            );
            term_score + file_stem_score
        }
    }
}

#[path = "grep_literal_extract.rs"]
mod grep_literal_extract;
// Mounted here because the benchmark compiles `grep_literal_extract.rs` alone.
#[cfg(test)]
#[path = "grep_literal_extract_tests.rs"]
mod grep_literal_extract_tests;
use grep_literal_extract::FragmentQuery;

/// Closed enum of accepted `mode` values for `xray_grep`.
///
/// Drift-guard: `test_all_grep_modes_drift_guard` pins the slice; any change
/// here must be paired with a downstream branch update in the term-combining
/// logic that consumes `mode_and`.
pub(crate) const ALL_GREP_MODES: &[&str] = &["or", "and"];

/// Shared parameters for substring and phrase search modes.
/// Eliminates 10+ positional parameters from handle_substring_search and handle_phrase_search.
pub(crate) struct GrepSearchParams<'a> {
    /// File extension filter. Empty = no filter; otherwise each entry is one
    /// extension (no leading dot, case-insensitive). Migrated from
    /// `Option<String>` (comma-split) to a slice in 2026-04-25.
    pub ext_filter: &'a [String],
    pub show_lines: bool,
    pub context_lines: usize,
    pub max_results: usize,
    pub page_request: super::utils::PageRequest,
    pub mode_and: bool,
    pub count_only: bool,
    pub search_start: Instant,
    pub dir_filter: &'a Option<String>,
    /// Optional file path/name substring filter. Empty = no filter; otherwise
    /// each entry is one substring (case-insensitive, separator-normalized, OR semantics) matched
    /// against both the full file path and the basename.
    /// Ignored when `exact_file_path` is `Some(_)` — that mode supersedes
    /// substring scoping.
    pub file_filter: &'a [String],
    /// When `Some(path)`, the file's full normalized path must equal this value
    /// exactly (case-insensitive, `\` normalized to `/`). Set ONLY by the
    /// `dir=<file>` auto-convert branch in `parse_grep_args`. The previous
    /// basename-only check let `subdir/Service.cs` leak when the user pointed
    /// `dir=<root>/Service.cs`; full-path equality closes that hole. User-provided
    /// `file=` keeps substring/comma-OR semantics (this stays `None`).
    pub exact_file_path: &'a Option<String>,
    /// Optional canonical form of `exact_file_path`, populated ONLY when the
    /// canonical file is still inside the workspace. This is a narrow fallback
    /// for Windows short/long path-form mismatches (`RUNNER~1` vs `runneradmin`)
    /// while preserving logical-path semantics for symlinked workspace paths.
    pub exact_file_path_canonical: &'a Option<String>,
    /// Pre-computed exclude dir patterns (avoids per-file allocations)
    pub exclude_patterns: super::utils::ExcludePatterns,
    /// Pre-lowercased, separator-normalized exclude path substrings
    pub exclude_lower: Vec<String>,
    /// Optional note to include in response summary when `dir=` was auto-converted
    /// from a file path to parent dir + file filter.
    pub dir_auto_converted_note: Option<String>,
    /// When true (default) and the query is multi-term substring-OR, post-process
    /// results so a dominant common term cannot starve rare-term matches out of
    /// the response. See [`apply_auto_balance`].
    pub auto_balance: bool,
    /// Optional explicit cap (in files) for the dominant-only group when
    /// auto-balance triggers. `None` lets [`apply_auto_balance`] derive it from
    /// `2 * second_max` clamped to `[20, 100]`.
    pub max_occurrences_per_term: Option<usize>,
    /// Time spent waiting for read lock on content index (ms).
    /// Non-zero indicates lock contention from concurrent writers.
    pub lock_wait_ms: f64,
    /// When true, trigram rebuild was skipped (scope narrow or auto-phrase).
    /// Trigram-backed prefilters must be disabled to avoid false negatives
    /// from stale trigram data.
    pub trigram_stale: bool,
    /// User-visible mode requested before any internal auto-switch.
    pub requested_mode: &'a str,
    /// When true, strip per-file payload to {path, occurrences} in the final
    /// response (no `lines`, `lineContent`, `score`, etc.). Lets callers ask
    /// the `grep -l` question without tripping the global response byte cap.
    /// `count_only=true` still takes precedence (returns no per-file detail).
    pub files_only: bool,
    /// User-requested `maxResults` saved here when `invert=true`, since the
    /// inner forward search must run uncapped (every dispatcher truncates
    /// before serializing `files`, which would silently misclassify
    /// truncated matches as non-matches). `apply_invert` applies this cap
    /// to the FINAL complement. `0` (the default) means no invert cap.
    pub invert_cap: usize,
    pub invert: bool,
}

pub(crate) struct FileScoreEntry {
    pub file_path: String,
    pub lines: Vec<u32>,
    pub tf_idf: f64,
    pub occurrences: usize,
    pub terms_matched: usize,
    /// Per-term occurrence counts, indexed by term position in the parsed
    /// `terms_str` (grown lazily during scoring). Required by
    /// [`apply_auto_balance`] to detect a single dominant term and trim
    /// dominant-only files when one term swamps the rest.
    pub per_term_occurrences: Vec<usize>,
}

#[derive(Default)]
struct SubstringSearchDiag {
    index_search_ms: f64,
    scoring_ms: f64,
    ranking_ms: f64,
    matched_token_count: usize,
    posting_entries_checked: usize,
    unique_matched_files: usize,
}

/// A single file match from phrase search, with matched lines and optionally cached content.
pub(crate) struct PhraseFileMatch {
    pub file_path: String,
    pub lines: Vec<u32>,
    pub content: Option<String>,
}

/// Outcome of [`apply_auto_balance`]. Surfaced in the response as
/// `summary.autoBalance` so callers can tell that the result set was trimmed
/// (and which term was dominant) rather than silently see fewer rows.
#[derive(Debug, Clone)]
pub(crate) struct AutoBalanceInfo {
    pub dominant_term: String,
    pub dominant_occurrences: usize,
    pub second_max_occurrences: usize,
    pub min_nonzero_occurrences: usize,
    pub ratio: f64,
    pub cap: usize,
    pub dropped_files: usize,
}

struct AutoBalancePlan {
    dominant_idx: usize,
    dominant_term: String,
    dominant_occurrences: usize,
    second_max_occurrences: usize,
    min_nonzero_occurrences: usize,
    cap: usize,
}

impl AutoBalancePlan {
    fn into_info(self, dropped_files: usize) -> AutoBalanceInfo {
        AutoBalanceInfo {
            dominant_term: self.dominant_term,
            dominant_occurrences: self.dominant_occurrences,
            second_max_occurrences: self.second_max_occurrences,
            min_nonzero_occurrences: self.min_nonzero_occurrences,
            ratio: self.dominant_occurrences as f64
                / self.min_nonzero_occurrences.max(1) as f64,
            cap: self.cap,
            dropped_files,
        }
    }
}

fn plan_auto_balance(
    per_term_occurrences: &[usize],
    raw_terms: &[String],
    user_cap: Option<usize>,
) -> Option<AutoBalancePlan> {
    let nonzero: Vec<usize> = per_term_occurrences
        .iter()
        .copied()
        .filter(|&occurrences| occurrences > 0)
        .collect();
    if nonzero.len() < 2 {
        return None;
    }

    let dominant_occurrences = *nonzero.iter().max()?;
    let min_nonzero_occurrences = *nonzero.iter().min()?;
    if dominant_occurrences < min_nonzero_occurrences.saturating_mul(10) {
        return None;
    }

    let dominant_idx = per_term_occurrences
        .iter()
        .enumerate()
        .max_by_key(|&(_, &occurrences)| occurrences)
        .map(|(idx, _)| idx)?;
    let mut sorted = per_term_occurrences.to_vec();
    sorted.sort_unstable();
    let second_max_occurrences = sorted.iter().rev().nth(1).copied().unwrap_or(0);
    let cap = user_cap
        .unwrap_or_else(|| second_max_occurrences.saturating_mul(2).clamp(20, 100));

    Some(AutoBalancePlan {
        dominant_idx,
        dominant_term: raw_terms.get(dominant_idx).cloned().unwrap_or_default(),
        dominant_occurrences,
        second_max_occurrences,
        min_nonzero_occurrences,
        cap,
    })
}

/// Trim dominant-only files when ONE term contributes >10x more occurrences
/// than the rarest matched term. Without this, mixed queries like
/// `terms="TODO, clearTimeout, localStorage"` are dominated by `localStorage`
/// (~2k matches) and the rare TODO/clearTimeout matches get pushed off the
/// `maxResults` window — the user sees a noisy list of `localStorage`-only
/// files and concludes the rare terms don't exist.
///
/// Strategy: keep every file matched by ≥2 distinct terms (cross-term
/// relevance is the high-signal case). Among files matched ONLY by the
/// dominant term, keep the top `cap` by `tf_idf` and drop the rest. Returns
/// `None` when no balancing is needed (single-matched-term query, ratio
/// below threshold, or no dominant-only files to drop).
///
/// Cap derivation: `user_cap` if provided, else `2 * second_max_occurrences`
/// clamped to `[20, 100]` — small enough to keep the response focused, large
/// enough that the dominant term's strongest hits still surface.
#[derive(Debug, Clone)]
struct GrepPage {
    offset: usize,
    returned: usize,
    total: usize,
}

fn paginate_grep_results<T>(
    results: &mut Vec<T>,
    request: &super::utils::PageRequest,
    max_results: usize,
) -> Result<GrepPage, ToolCallResult> {
    let total = results.len();
    if request.offset > total {
        return Err(ToolCallResult::error(format!(
            "offset {} exceeds the ranked file count {}",
            request.offset, total,
        )));
    }

    let end = if max_results == 0 {
        total
    } else {
        request.offset.saturating_add(max_results).min(total)
    };
    if request.offset > 0 {
        results.drain(..request.offset);
    }
    results.truncate(end.saturating_sub(request.offset));

    Ok(GrepPage {
        offset: request.offset,
        returned: results.len(),
        total,
    })
}

fn grep_page_value(
    page: &GrepPage,
    request: &super::utils::PageRequest,
) -> Value {
    let next_offset = page.offset.saturating_add(page.returned);
    let mut page_json = json!({
        "unit": "files",
        "offset": page.offset,
        "returned": page.returned,
        "total": page.total,
        "totalKnown": true,
        "workspaceGeneration": request.workspace_generation,
        "indexEpoch": request.index_epoch,
        "queryFingerprint": request.query_fingerprint,
    });
    if page.returned > 0 && next_offset < page.total {
        page_json["nextOffset"] = json!(next_offset);
        page_json["continuationToken"] = json!(super::utils::continuation_token(
            request.index_epoch,
            next_offset,
            &request.query_fingerprint,
        ));
    }
    page_json
}

fn attach_grep_page(
    mut result: ToolCallResult,
    page: &GrepPage,
    request: &super::utils::PageRequest,
) -> ToolCallResult {
    let Some(content) = result.content.first_mut() else {
        return result;
    };
    let Ok(mut output) = serde_json::from_str::<Value>(&content.text) else {
        return result;
    };

    output["resultStatus"]["page"] = grep_page_value(page, request);
    if page.offset > 0
        && let Some(reasons) = output["resultStatus"]["reasons"].as_array_mut()
    {
        reasons.retain(|reason| reason != "max_results");
        if !reasons.iter().any(|reason| reason == "pagination") {
            reasons.push(json!("pagination"));
        }
    }
    content.text = json_to_string(&output);
    result
}

fn finish_grep_page(
    result: ToolCallResult,
    page: Option<&GrepPage>,
    request: &super::utils::PageRequest,
) -> ToolCallResult {
    match page {
        Some(page) => attach_grep_page(result, page, request),
        None => result,
    }
}

pub(crate) fn apply_auto_balance(
    results: &mut Vec<FileScoreEntry>,
    term_count: usize,
    raw_terms: &[String],
    user_cap: Option<usize>,
) -> Option<AutoBalanceInfo> {
    if term_count < 2 || results.is_empty() {
        return None;
    }

    // Aggregate per-term occurrences across the *full* result set (this runs
    // before max_results truncation, so the imbalance signal is accurate).
    let mut per_term_occ = vec![0usize; term_count];
    for r in results.iter() {
        for (i, &occ) in r.per_term_occurrences.iter().enumerate() {
            if i < term_count {
                per_term_occ[i] += occ;
            }
        }
    }

    let plan = plan_auto_balance(&per_term_occ, raw_terms, user_cap)?;
    let dominant_idx = plan.dominant_idx;
    let cap = plan.cap;

    // Sort by tf_idf descending to keep the strongest dominant-only files.
    // Stable indices via enumerate so we can mirror the "keep" decision
    // back into the original `results` order at the end.
    let mut indexed: Vec<(usize, f64, bool)> = results
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let dom_only = r
                .per_term_occurrences
                .get(dominant_idx)
                .copied()
                .unwrap_or(0)
                > 0
                && r.per_term_occurrences
                    .iter()
                    .enumerate()
                    .all(|(j, &occ)| j == dominant_idx || occ == 0);
            (i, r.tf_idf, dom_only)
        })
        .collect();
    indexed.sort_by(|left, right| {
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| results[left.0].file_path.cmp(&results[right.0].file_path))
    });

    let mut keep = vec![true; results.len()];
    let mut kept_dominant_only = 0usize;
    let mut dropped = 0usize;
    for (orig_idx, _tf, dom_only) in &indexed {
        if *dom_only {
            if kept_dominant_only < cap {
                kept_dominant_only += 1;
            } else {
                keep[*orig_idx] = false;
                dropped += 1;
            }
        }
    }

    if dropped == 0 {
        return None;
    }

    let mut idx = 0usize;
    results.retain(|_| {
        let k = keep[idx];
        idx += 1;
        k
    });

    Some(plan.into_info(dropped))
}

/// Render an [`AutoBalanceInfo`] into the response summary so the caller can
/// see (a) which term was dominant, (b) how many files were dropped, and
/// (c) the opt-out instructions.
fn inject_auto_balance(summary: &mut Value, info: &AutoBalanceInfo) {
    let warning = format!(
        "Auto-balanced: '{}' had {} occurrences ({:.0}× more than the rarest matched term: {}). \
         {} dominant-only file(s) trimmed beyond cap={} to keep rare-term matches visible. \
         Pass autoBalance=false to disable, or maxOccurrencesPerTerm=N to set an explicit cap.",
        info.dominant_term,
        info.dominant_occurrences,
        info.ratio,
        info.min_nonzero_occurrences,
        info.dropped_files,
        info.cap,
    );
    summary["autoBalance"] = json!({
        "dominantTerm": info.dominant_term,
        "dominantOccurrences": info.dominant_occurrences,
        "secondMaxOccurrences": info.second_max_occurrences,
        "minNonzeroOccurrences": info.min_nonzero_occurrences,
        "ratio": (info.ratio * 100.0).round() / 100.0,
        "cap": info.cap,
        "droppedFiles": info.dropped_files,
        "hint": warning.clone(),
    });
    // Append to existing warnings array (or create one) so warning-aware
    // clients see it without having to look at a new field.
    let warnings_entry = summary.as_object_mut().and_then(|m| {
        m.entry("warnings".to_string()).or_insert_with(|| json!([])).as_array_mut()
    });
    if let Some(arr) = warnings_entry {
        arr.push(json!(warning));
    }
}

/// Build the common grep summary JSON with readErrors, lossyUtf8Files, and branchWarning.
/// When `include_index_stats` is true, adds indexFiles, indexTokens, searchTimeMs, indexLoadTimeMs.
#[allow(clippy::too_many_arguments)]
fn build_grep_base_summary(
    total_files: usize,
    total_occurrences: usize,
    terms: &Value,
    search_mode: &str,
    index: &ContentIndex,
    search_elapsed: std::time::Duration,
    ctx: &HandlerContext,
    include_index_stats: bool,
    lock_wait_ms: f64,
) -> Value {
    let mut summary = json!({
        "totalFiles": total_files,
        "totalOccurrences": total_occurrences,
        "termsSearched": terms,
        "searchMode": search_mode,
    });
    if include_index_stats {
        summary["indexFiles"] = json!(index.files.len());
        summary["indexTokens"] = json!(index.index.len());
        summary["searchTimeMs"] = json!(search_elapsed.as_secs_f64() * 1000.0);
        summary["indexLoadTimeMs"] = json!(0.0);
        if lock_wait_ms > 0.5 {
            summary["lockWaitMs"] = json!(format!("{:.1}", lock_wait_ms));
        }
    }
    if index.read_errors > 0 {
        summary["readErrors"] = json!(index.read_errors);
    }
    if index.lossy_file_count > 0 {
        summary["lossyUtf8Files"] = json!(index.lossy_file_count);
    }
    inject_branch_warning(&mut summary, ctx);
    if let Some(hint) = line_regex_perf_hint(
        search_mode,
        search_elapsed.as_millis() as u64,
        index.files.len(),
        false, // default copy assumes no prefilter; lineRegex callers may
               // override via `apply_literal_prefilter_summary` when the
               // prefilter actually ran.
        None,
        None,
    ) {
        // Use a dedicated `perfHint` field so a later truncation pass
        // (`truncate_large_response`, which writes `summary["hint"]`) cannot
        // overwrite this guidance. A slow lineRegex scan over a large repo is
        // exactly the kind of response most likely to trip the byte cap, so
        // overloading the same key would silently swallow the perf hint.
        summary["perfHint"] = json!(hint);
    }
    summary
}

fn grep_requested_mode(parsed: &ParsedGrepArgs) -> &'static str {
    if parsed.use_line_regex {
        "lineRegex"
    } else if parsed.use_phrase {
        "phrase"
    } else if parsed.use_regex {
        "regex"
    } else if parsed.use_substring {
        "substring"
    } else {
        "token"
    }
}

fn effective_mode_family(effective_mode: &str) -> &str {
    if effective_mode.starts_with("substring") {
        "substring"
    } else if effective_mode.starts_with("mixed") {
        "mixed"
    } else if effective_mode.starts_with("phrase") {
        "phrase"
    } else if effective_mode.starts_with("lineRegex") {
        "lineRegex"
    } else if matches!(effective_mode, "or" | "and") {
        "token"
    } else {
        effective_mode
    }
}

fn grep_cost_class(effective_mode: &str, mode_changed: bool) -> &'static str {
    if mode_changed || matches!(effective_mode_family(effective_mode), "phrase" | "lineRegex") {
        "expensive"
    } else {
        "normal"
    }
}

fn build_grep_execution(
    params: &GrepSearchParams,
    effective_mode: &str,
    reason: Option<&str>,
    prefilter_used: bool,
    candidate_files: Option<usize>,
    files_scanned: Option<usize>,
) -> Value {
    let effective_family = effective_mode_family(effective_mode);
    let mode_changed = params.requested_mode != effective_family;
    let effective_reason = reason.or_else(|| {
        if params.requested_mode == "substring" && effective_family == "phrase" {
            Some("term contains punctuation or whitespace that tokenizer strips")
        } else if params.requested_mode == "lineRegex" && !prefilter_used {
            Some("lineRegex ran without a literal prefilter")
        } else {
            None
        }
    });
    let mut execution = json!({
        "requestedMode": params.requested_mode,
        "effectiveMode": effective_family,
        "modeChanged": mode_changed,
        "costClass": grep_cost_class(effective_mode, mode_changed),
        "prefilterUsed": prefilter_used,
    });
    if let Some(reason) = effective_reason {
        execution["reason"] = json!(reason);
    }
    if let Some(candidate_files) = candidate_files {
        execution["candidateFiles"] = json!(candidate_files);
    }
    if let Some(files_scanned) = files_scanned {
        execution["filesScanned"] = json!(files_scanned);
    }
    execution
}

fn build_substring_execution(
    params: &GrepSearchParams,
    search_mode: &str,
    raw_terms: &[String],
    total_files: usize,
) -> Value {
    let mut execution = build_grep_execution(params, search_mode, None, false, Some(total_files), None);
    if effective_mode_family(search_mode) == "mixed" {
        execution["perTermModes"] = Value::Array(raw_terms.iter().map(|term| {
            let mode = if has_non_token_chars(term) { "phrase" } else { "substring" };
            json!({ "term": term, "mode": mode })
        }).collect());
    }
    execution
}

fn build_grep_result_status(
    returned_files: usize,
    returned_occurrences: usize,
    total_files: usize,
    total_occurrences: usize,
    count_only: bool,
) -> Value {
    if count_only {
        let mut status = super::utils::build_result_status(
            "counts_only",
            true,
            true,
            false,
            "counts_only",
            Vec::new(),
        );
        status["total"] = json!({ "files": total_files, "occurrences": total_occurrences });
        status["totalKnown"] = json!(true);
        return status;
    }

    let not_found = total_files == 0 && total_occurrences == 0;
    let partial = returned_files < total_files;
    let mut status = super::utils::build_result_status(
        if not_found { "not_found" } else if partial { "partial" } else { "complete" },
        !partial,
        !partial,
        false,
        "snippet",
        if not_found {
            vec!["no_matches".to_string()]
        } else if partial {
            vec!["max_results".to_string()]
        } else {
            Vec::new()
        },
    );
    super::utils::add_collection_accounting(
        &mut status,
        json!({ "files": returned_files, "occurrences": returned_occurrences }),
        json!({ "files": total_files, "occurrences": total_occurrences }),
    );
    status
}

#[derive(serde::Serialize)]
struct GrepFollowUpArgs {
    #[serde(flatten)]
    scope: serde_json::Map<String, Value>,
    terms: Vec<String>,
}

enum GrepFollowUpMode {
    CleanTokens,
    LiteralLines,
    LineRegex,
    LiteralPhrase,
}

impl GrepFollowUpArgs {
    fn new(original: &Value, terms: Vec<String>) -> Self {
        let mut scope = original.as_object().cloned().unwrap_or_default();
        for key in ["terms", "offset", "continuationToken"] { scope.remove(key); }
        Self { scope, terms }
    }

    fn alternative(original: &Value, terms: Vec<String>, mode: GrepFollowUpMode) -> Self {
        let mut query = Self::new(original, terms);
        for key in ["regex", "phrase", "lineRegex", "substring"] { query.scope.remove(key); }
        match mode {
            GrepFollowUpMode::LiteralLines => {
                query.terms = query.terms.iter().map(|term| regex::escape(term)).collect();
                query.scope.insert("lineRegex".to_string(), json!(true));
            }
            GrepFollowUpMode::LineRegex => { query.scope.insert("lineRegex".to_string(), json!(true)); }
            GrepFollowUpMode::LiteralPhrase => { query.scope.insert("phrase".to_string(), json!(true)); }
            GrepFollowUpMode::CleanTokens => {
                query.scope.insert("substring".to_string(), json!(true));
                if query.terms.len() >= 2 { query.scope.insert("mode".to_string(), json!("and")); }
            }
        }
        query
    }
}

fn add_grep_next_queries(output: &mut Value, original: &Value) {
    let is_partial = output
        .get("resultStatus")
        .and_then(|status| status.get("status"))
        .and_then(Value::as_str)
        == Some("partial");
    let is_expensive = output
        .get("execution")
        .and_then(|execution| execution.get("costClass"))
        .and_then(Value::as_str)
        == Some("expensive");
    let regex_alternatives = original.get("regex").and_then(Value::as_bool) == Some(true)
        && original.get("lineRegex").and_then(Value::as_bool) != Some(true)
        && original.get("terms").and_then(Value::as_array).is_some_and(|terms|
            terms.iter().filter_map(Value::as_str).any(|term| term.contains([' ', '^', '$'])));
    if !is_partial && !is_expensive && !regex_alternatives {
        return;
    }

    let Some(terms) = original.get("terms").and_then(Value::as_array) else { return; };
    let terms: Vec<String> = terms.iter().filter_map(Value::as_str).map(str::to_string).collect();
    let mut suggestions = Vec::new();
    if is_partial && original.get("invert").and_then(Value::as_bool) != Some(true) {
        let mut query = GrepFollowUpArgs::new(original, terms.clone());
        query.scope.insert("countOnly".to_string(), json!(true));
        suggestions.push(json!({
            "tool": "xray_grep",
            "args": query,
            "reason": "Count matches in the original scope and search mode; inspect coverage before claiming completeness.",
        }));
    }
    if is_expensive && output.pointer("/execution/requestedMode").and_then(Value::as_str) == Some("substring") {
        let clean_tokens = extract_clean_tokens_from_terms(&json!(terms));
        if !clean_tokens.is_empty() {
            suggestions.push(json!({
                "tool": "xray_grep",
                "args": GrepFollowUpArgs::alternative(original, clean_tokens, GrepFollowUpMode::CleanTokens),
                "semanticsChanged": true,
                "reason": "Alternative search: drop punctuation and intersect surviving tokens. This changes the match set, not just execution cost.",
            }));
        }
        suggestions.push(json!({
            "tool": "xray_grep",
            "args": GrepFollowUpArgs::alternative(original, terms.clone(), GrepFollowUpMode::LiteralLines),
            "semanticsChanged": true,
            "reason": "Alternative search: match escaped literals on case-sensitive source lines instead of indexed tokens or phrases.",
        }));
    }
    if regex_alternatives {
        for (mode, reason) in [
            (GrepFollowUpMode::LineRegex, "Alternative search: apply regex to case-sensitive source lines, not indexed tokens; anchors and whitespace change meaning."),
            (GrepFollowUpMode::LiteralPhrase, "Alternative search: treat the regex patterns as literal phrases; regex operators no longer have special meaning."),
        ] {
            suggestions.push(json!({
                "tool": "xray_grep", "args": GrepFollowUpArgs::alternative(original, terms.clone(), mode),
                "semanticsChanged": true, "reason": reason,
            }));
        }
    }
    if !suggestions.is_empty() {
        output["recommendedNextQueries"] = json!(suggestions);
    }
}

/// Re-tokenize user-provided terms using the same algorithm the content index
/// uses (`crate::tokenize` with `min_len=2`), and de-duplicate the result while
/// preserving first-occurrence order. Powers the
/// `recommendedNextQueries` rewrite suggestion that turns an auto-switched
/// phrase-mode query (slow path) back into a substring AND-intersect query
/// (fast path) when the user pasted a punctuated identifier expression like
/// `Foo.Bar<T>(IEnumerable<X>)` or `commandType: CommandType.StoredProcedure`.
///
/// Tokens shorter than 2 characters are dropped: a 1-char token like `T` (the
/// generic parameter) would force a near-full-corpus scan and starve the
/// AND-intersection of any narrowing power.
fn extract_clean_tokens_from_terms(terms: &Value) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let Some(arr) = terms.as_array() else {
        return out;
    };
    for item in arr {
        let Some(s) = item.as_str() else { continue };
        for tok in tokenize(s, 2) {
            if seen.insert(tok.clone()) {
                out.push(tok);
            }
        }
    }
    out
}

const GREP_SUMMARY_METRIC_FIELDS: &[&str] = &[
    "indexFiles",
    "indexTokens",
    "searchTimeMs",
    "indexLoadTimeMs",
    "lockWaitMs",
    "lineRegexScan",
    "literalPrefilter",
    "indexSearchMs",
    "scoringMs",
    "rankingMs",
    "previewReadMs",
    "previewBuildMs",
    "responseFinalizeMs",
    "matchedTokenCount",
    "postingEntriesChecked",
    "uniqueMatchedFiles",
];

fn strip_grep_metrics(output: &mut Value) {
    let Some(summary) = output.get_mut("summary").and_then(Value::as_object_mut) else {
        return;
    };
    for field in GREP_SUMMARY_METRIC_FIELDS {
        summary.remove(*field);
    }

    let mut remove_phrase_detail = false;
    if let Some(detail) = summary.get_mut("phraseDetail").and_then(Value::as_object_mut) {
        detail.retain(|field, _| matches!(
            field.as_str(),
            "missingTokens"
                | "staleCandidateFiles"
                | "recoveredStaleFiles"
                | "unresolvedStaleFiles"
                | "readErrorFiles"
                | "workerPanics"
        ));
        remove_phrase_detail = detail.is_empty();
    }
    if remove_phrase_detail {
        summary.remove("phraseDetail");
    }
}

fn finalize_grep_output(
    mut output: Value,
    result_status: Value,
    execution: Value,
    _terms: &Value,
    params: &GrepSearchParams,
) -> Value {
    let mut ordered = serde_json::Map::new();
    ordered.insert("execution".to_string(), execution);
    if let Value::Object(map) = output {
        for (key, value) in map {
            if key != "execution" && key != "resultStatus" {
                ordered.insert(key, value);
            }
        }
    }
    output = Value::Object(ordered);
    output = super::utils::attach_result_status(output, result_status);
    if params.files_only {
        apply_files_only(&mut output);
    }
    maybe_emit_file_glob_warning(&mut output, params);
    output
}

/// Strip every per-file entry in `output.files` down to `{path, occurrences}`
/// and tag `summary.filesOnly=true`. Lets callers ask the `grep -l` question
/// without paying for line bodies (and without tripping the global response
/// byte cap, which truncates the `files` array first when oversize).
///
/// `count_only=true` short-circuits earlier and never builds a `files`
/// array, so this helper is a no-op for that path.
fn apply_files_only(output: &mut Value) {
    if let Some(files) = output.get_mut("files").and_then(|f| f.as_array_mut()) {
        for entry in files.iter_mut() {
            if let Some(obj) = entry.as_object_mut() {
                obj.retain(|k, _| matches!(k.as_str(), "path" | "occurrences"));
            }
        }
    }
    if let Some(summary) = output.get_mut("summary").and_then(|s| s.as_object_mut()) {
        summary.insert("filesOnly".to_string(), Value::Bool(true));
    }
}

/// Detect a common UX trap: `file=["**/*.rs"]` or `file=["foo*.toml"]` with
/// zero matches. `passes_file_filters` treats `file=` entries as
/// case-insensitive substrings, so a literal glob metachar (`*`, `?`, `[`, `{`)
/// silently filters out everything. When the user clearly typed a glob AND
/// got zero file hits, surface a one-line warning in `summary.warnings`
/// rather than letting them assume the corpus has no matches.
///
/// Only fires when `totalFiles == 0` to avoid false positives — if any glob
/// entry happens to substring-match real paths, the result is correct.
fn maybe_emit_file_glob_warning(output: &mut Value, params: &GrepSearchParams) {
    if params.file_filter.is_empty() {
        return;
    }
    let total_files = output
        .get("summary")
        .and_then(|s| s.get("totalFiles"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if total_files != 0 {
        return;
    }
    let glob_entries: Vec<String> = params
        .file_filter
        .iter()
        .filter(|e| e.chars().any(|c| matches!(c, '*' | '?' | '[' | '{')))
        .cloned()
        .collect();
    if glob_entries.is_empty() {
        return;
    }
    let Some(summary) = output.get_mut("summary").and_then(|s| s.as_object_mut()) else {
        return;
    };
    let warnings = summary
        .entry("warnings".to_string())
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    if let Some(map) = warnings.as_object_mut() {
        map.insert(
            "fileFilterLiteralGlob".to_string(),
            serde_json::json!({
                "entries": glob_entries,
                "hint": "file= entries are matched as case-insensitive substrings, \
                         not glob patterns. Replace e.g. file=[\"**/*.rs\"] with \
                         ext=[\"rs\"], or file=[\"foo*.toml\"] with file=[\"foo\"] \
                         ext=[\"toml\"].",
            }),
        );
    }
}

/// Invert (`grep -L`) post-process: turn the result of a normal grep into
/// the list of in-scope files that did NOT match. Mutates `result` in place
/// by parsing the embedded JSON, replacing the `files` array with the
/// complement (filtered by `passes_file_filters`), and rewriting summary +
/// resultStatus accounting. Set by `parse_grep_args` only when `invert=true`
/// AND an explicit scope is present (file=, dir=, ext=, or exact_file_path).
///
/// Always implies `files_only=true` (enforced at parse time); the per-file
/// payload is just `{path}`.
///
/// Pre-truncation count is preserved as `summary.totalFilesInScope` so the
/// caller can see the universe size even after `max_results` capping.
fn apply_invert(
    mut result: ToolCallResult,
    index: &ContentIndex,
    params: &GrepSearchParams,
    scope: &ResolvedFileScope,
) -> ToolCallResult {
    let Some(content) = result.content.first_mut() else { return result; };
    let mut output: Value = match serde_json::from_str(&content.text) {
        Ok(v) => v,
        Err(_) => return result,
    };

    // 1. Collect paths that DID match from the inner result.
    let mut matched: HashSet<String> = HashSet::new();
    if let Some(files) = output.get("files").and_then(|f| f.as_array()) {
        for entry in files {
            if let Some(path) = entry.get("path").and_then(|p| p.as_str()) {
                matched.insert(path.to_string());
            }
        }
    }

    // 2. Walk the same resolved universe used by the forward search.
    let mut complement: Vec<String> = Vec::new();
    let total_in_scope = scope.len();
    for file_id in scope.iter_ids() {
        let file_path = &index.files[file_id as usize];
        if matched.contains(file_path) {
            continue;
        }
        complement.push(file_path.clone());
    }
    complement.sort();
    let total_complement = complement.len();
    let page = match paginate_grep_results(
        &mut complement,
        &params.page_request,
        params.invert_cap,
    ) {
        Ok(page) => page,
        Err(error) => return error,
    };
    let shown_files = complement.len();
    let truncated = page.offset > 0 || shown_files < total_complement;

    // 3. Replace files array with stripped `{path}` entries. apply_files_only
    //    runs afterwards in finalize_grep_output for the forward path, but the
    //    inverted listing skips that pipeline — so emit the final shape here.
    let files_json: Vec<Value> = complement
        .into_iter()
        .map(|p| serde_json::json!({ "path": p }))
        .collect();
    output["files"] = Value::Array(files_json);

    // 4. Rewrite summary accounting. Preserve search timing, mode, index
    //    stats; overwrite the file/occurrence counters and add invert flags.
    if let Some(summary) = output.get_mut("summary").and_then(|s| s.as_object_mut()) {
        summary.insert("invert".to_string(), Value::Bool(true));
        summary.insert("filesOnly".to_string(), Value::Bool(true));
        summary.insert("totalFiles".to_string(), serde_json::json!(total_complement));
        summary.insert("totalFilesInScope".to_string(), serde_json::json!(total_in_scope));
        summary.insert(
            "totalFilesWithMatches".to_string(),
            serde_json::json!(matched.len()),
        );
        summary.insert("totalOccurrences".to_string(), serde_json::json!(0));
    }

    // 5. Rewrite resultStatus shown/total/omitted so completeness flags reflect
    //    the inverted (post-cap) result, not the inner forward search.
    if let Some(rs) = output.get_mut("resultStatus").and_then(|r| r.as_object_mut()) {
        rs.insert(
            "shown".to_string(),
            serde_json::json!({ "files": shown_files, "occurrences": 0 }),
        );
        rs.insert(
            "total".to_string(),
            serde_json::json!({ "files": total_complement, "occurrences": 0 }),
        );
        rs.insert(
            "omitted".to_string(),
            serde_json::json!({
                "files": if truncated { total_complement - shown_files } else { 0 },
                "occurrences": 0,
            }),
        );
        rs.insert(
            "status".to_string(),
            Value::String(if truncated { "partial".to_string() } else { "complete".to_string() }),
        );
        rs.insert("complete".to_string(), Value::Bool(!truncated));
        // The inner forward search ran uncapped (`max_results=0`) under invert,
        // so its `safeForExhaustiveClaims=true` reflects the matched set, not
        // the inverted listing. Recompute against the post-cap complement so
        // downstream consumers can trust the flag for "did any files miss".
        rs.insert(
            "safeForExhaustiveClaims".to_string(),
            Value::Bool(!truncated),
        );
        // Mirror the standard `reasons` contract: empty when complete, list
        // `max_results` when the cap dropped some of the complement.
        let reasons: Vec<Value> = if page.offset > 0 {
            vec![Value::String("pagination".to_string())]
        } else if truncated {
            vec![Value::String("max_results".to_string())]
        } else {
            Vec::new()
        };
        rs.insert("reasons".to_string(), Value::Array(reasons));
    }
    output["resultStatus"]["page"] = grep_page_value(&page, &params.page_request);

    content.text = json_to_string(&output);
    result
}

/// Threshold (milliseconds) above which a `lineRegex` scan is considered slow
/// enough to warrant a performance hint in the response. Patterns that reduce
/// to a fixed substring should run via `terms=[...]` (trigram-prefiltered) and
/// finish in well under 10 ms even on large repos.
const LINE_REGEX_SLOW_MS: u64 = 2000;

/// Lower bound on indexed file count for the slow-scan hint. On tiny repos a
/// 2 s lineRegex scan is not actionable advice (the user already has fast
/// feedback) — only surface the hint when the cost actually scales with
/// repo size.
const LINE_REGEX_LARGE_INDEX_FILES: usize = 1000;

const LINE_REGEX_DOMINANT_PHASE_MIN_MS: u64 = 100;
const LINE_REGEX_PARALLEL_SCAN_MIN_FILES: usize = 512;
const LINE_REGEX_PARALLEL_SCAN_MAX_THREADS: usize = 8;

#[cfg(not(test))]
const LINE_REGEX_MAX_CONTENT_CACHE_BYTES: usize = 256 * 1024 * 1024; // 256 MiB
#[cfg(test)]
const LINE_REGEX_MAX_CONTENT_CACHE_BYTES: usize = 4 * 1024; // 4 KiB

const LINE_REGEX_RESPONSE_FINALIZE_PLACEHOLDER_MS: u64 = 9_999_999_999_999;
const LINE_REGEX_PERF_HINT_PLACEHOLDER: &str = "__xray_line_regex_perf_hint_placeholder__";

/// AC-1: returns a human-readable performance hint when a `lineRegex` query
/// triggered a costly full-file scan. Returns `None` for non-lineRegex modes,
/// fast scans, or small indexes — i.e. when the hint would be noise.
///
/// Pure function: thresholds are module-level `const`s so the helper is unit
/// testable without spinning up a real index. Callers inject the returned
/// string into `summary["perfHint"]` (a dedicated key, distinct from the
/// generic `summary["hint"]` written by `truncate_large_response`, so the
/// two pieces of guidance can coexist on a truncated response).
///
/// `index_files` is the size of the indexed corpus (upper bound on the scan
/// set). The actual count of files read depends on file/ext/dir filters and
/// is not threaded through here, so the message uses upper-bound phrasing
/// ("index of N files") rather than implying every file was read.
/// Set of indexed file IDs, one bit per file. Common words have hundreds of
/// thousands of postings, and hashing each file ID would dominate the lookup.
#[derive(Clone)]
struct FileSet(Vec<u64>);

impl FileSet {
    fn empty(index: &ContentIndex) -> Self {
        Self(vec![0; index.files.len().div_ceil(64)])
    }

    fn insert(&mut self, file_id: u32) {
        if let Some(word) = self.0.get_mut(file_id as usize / 64) {
            *word |= 1 << (file_id % 64);
        }
    }

    fn union_with(&mut self, other: &Self) {
        for (word, other) in self.0.iter_mut().zip(&other.0) {
            *word |= other;
        }
    }

    fn intersect_with(&mut self, other: &Self) {
        for (word, other) in self.0.iter_mut().zip(&other.0) {
            *word &= other;
        }
    }

    fn len(&self) -> usize {
        self.0.iter().map(|word| word.count_ones() as usize).sum()
    }

    fn is_empty(&self) -> bool {
        self.0.iter().all(|&word| word == 0)
    }

    fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.iter().enumerate().flat_map(|(position, &word)| {
            (0..64).filter(move |bit| word >> bit & 1 == 1)
                .map(move |bit| position as u32 * 64 + bit)
        })
    }
}

/// Tokens per thread in [`files_containing_substring`]. Smaller lookups finish
/// faster than a thread starts.
const LOOKUP_TOKENS_PER_THREAD: usize = 4_096;

/// Files with a token that contains `term` as a substring.
fn files_containing_substring(term: &str, index: &ContentIndex) -> FileSet {
    let collect = |tokens: &[&str]| {
        let mut files = FileSet::empty(index);
        for &token in tokens {
            for posting in index.index.get(token).into_iter().flatten() {
                files.insert(posting.file_id);
            }
        }
        files
    };
    let tokens = find_matching_tokens_for_term(term, &index.trigram);
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get())
        .min(LINE_REGEX_PARALLEL_SCAN_MAX_THREADS)
        .min(tokens.len() / LOOKUP_TOKENS_PER_THREAD);
    if threads < 2 {
        return collect(&tokens);
    }
    std::thread::scope(|scope| {
        let workers: Vec<_> = tokens.chunks(tokens.len().div_ceil(threads))
            .map(|chunk| scope.spawn(|| collect(chunk)))
            .collect();
        let mut files = FileSet::empty(index);
        for worker in workers {
            match worker.join() {
                Ok(found) => files.union_with(&found),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        files
    })
}

/// Information about an attempted literal-trigram prefilter pass for
/// `lineRegex` mode. Populated by [`compute_literal_prefilter`] and exposed
/// by [`apply_literal_prefilter_summary`] as `summary.literalPrefilter` so
/// clients can see whether/why the prefilter narrowed the search.
#[derive(Debug, Clone, Default)]
struct LiteralPrefilterInfo {
    /// Whether the prefilter actually narrowed the iteration. `false` when
    /// extraction failed for any required pattern, when the OR-mode contract
    /// admitted an unprefilterable pattern, or when the candidate ratio
    /// exceeded [`LITERAL_PREFILTER_MAX_RATIO`] (short-circuit fallback).
    used: bool,
    /// Number of files in the candidate set when `used == true`. When
    /// `short_circuited` is set, this is the candidate count that *would* have
    /// been used had the ratio guard not tripped (informational).
    candidate_files: usize,
    /// `index.files.len()` snapshot at the time the prefilter ran.
    total_files: usize,
    /// Lowercased word fragments required by the patterns, e.g. `["pub"]` for
    /// `pub fn` because `fn` is too short for a trigram. Which of them must
    /// occur together is not shown. Capped at 5 entries when serialised; full
    /// list kept here for debug logging.
    extracted_fragments: Vec<String>,
    /// True iff the candidate ratio exceeded
    /// [`LITERAL_PREFILTER_MAX_RATIO`] and we fell back to the full scan.
    short_circuited: bool,
    /// Human-readable explanation when `used == false`. Surfaced in the
    /// summary so clients understand why the prefilter was skipped.
    reason: Option<String>,
    /// Number of files in `index.files` that survive `passes_file_filters`
    /// (i.e. respect `dir`/`file`/`ext`/`exclude` scope), regardless of the
    /// trigram prefilter. `None` when no scope filter is set — in that case
    /// the unscoped `total_files` already answers the question. Surfaced as
    /// `summary.literalPrefilter.totalFilesAfterScope` so clients can tell
    /// "prefilter narrowed" apart from "scope narrowed" (the cross-validation
    /// finding that motivated the alternation-split advisory revert).
    total_files_after_scope: Option<usize>,
    /// Intersection of the candidate set with the scope-filtered file set.
    /// `None` when no scope filter is set OR when no candidate set was
    /// produced (`used == false`). Surfaced as
    /// `summary.literalPrefilter.candidateFilesAfterScope`.
    candidate_files_after_scope: Option<usize>,
}

#[derive(Debug, Clone, Default)]
struct LineRegexScanTelemetry {
    compile_duration: Duration,
    literal_prefilter_duration: Duration,
    scope_count_duration: Duration,
    scan_duration: Duration,
    candidate_filter_duration: Duration,
    scope_filter_duration: Duration,
    read_duration: Duration,
    whole_file_precheck_duration: Duration,
    line_eval_duration: Duration,
    match_bookkeeping_duration: Duration,
    merge_duration: Duration,
    sort_dedup_duration: Duration,
    rank_truncate_duration: Duration,
    response_build_duration: Duration,
    response_finalize_duration: Duration,
    parallel_scan: bool,
    worker_threads: usize,
    files_considered: usize,
    scope_files: usize,
    scheduled_files: usize,
    files_visited: usize,
    files_skipped_by_prefilter: usize,
    files_skipped_by_scope: usize,
    files_read: usize,
    bytes_read: usize,
    whole_file_precheck_files: usize,
    whole_file_precheck_matched_files: usize,
    line_eval_files: usize,
    line_eval_lines: usize,
    matched_files: usize,
}

#[derive(Debug, Clone, Default)]
struct LineRegexFileCounters {
    files_visited: usize,
    files_skipped_by_prefilter: usize,
    files_skipped_by_scope: usize,
    files_read: usize,
    bytes_read: usize,
    whole_file_precheck_files: usize,
    whole_file_precheck_matched_files: usize,
    line_eval_files: usize,
    line_eval_lines: usize,
}

#[derive(Debug, Clone, Default)]
struct LineRegexFileTimings {
    candidate_filter_duration: Duration,
    scope_filter_duration: Duration,
    read_duration: Duration,
    whole_file_precheck_duration: Duration,
    line_eval_duration: Duration,
    match_bookkeeping_duration: Duration,
}

#[derive(Debug, Clone, Default)]
struct LineRegexFileScanOutput {
    path: Option<String>,
    matched_lines_by_pattern: Vec<(usize, Vec<u32>)>,
    counters: LineRegexFileCounters,
    timings: LineRegexFileTimings,
}

impl LineRegexScanTelemetry {
    fn add_file_scan_output(&mut self, output: &LineRegexFileScanOutput) {
        self.candidate_filter_duration += output.timings.candidate_filter_duration;
        self.scope_filter_duration += output.timings.scope_filter_duration;
        self.read_duration += output.timings.read_duration;
        self.whole_file_precheck_duration += output.timings.whole_file_precheck_duration;
        self.line_eval_duration += output.timings.line_eval_duration;
        self.match_bookkeeping_duration += output.timings.match_bookkeeping_duration;
        self.files_visited = self.files_visited.saturating_add(output.counters.files_visited);
        self.files_skipped_by_prefilter = self.files_skipped_by_prefilter
            .saturating_add(output.counters.files_skipped_by_prefilter);
        self.files_skipped_by_scope = self.files_skipped_by_scope
            .saturating_add(output.counters.files_skipped_by_scope);
        self.files_read = self.files_read.saturating_add(output.counters.files_read);
        self.bytes_read = self.bytes_read.saturating_add(output.counters.bytes_read);
        self.whole_file_precheck_files = self.whole_file_precheck_files
            .saturating_add(output.counters.whole_file_precheck_files);
        self.whole_file_precheck_matched_files = self.whole_file_precheck_matched_files
            .saturating_add(output.counters.whole_file_precheck_matched_files);
        self.line_eval_files = self.line_eval_files.saturating_add(output.counters.line_eval_files);
        self.line_eval_lines = self.line_eval_lines.saturating_add(output.counters.line_eval_lines);
    }

    fn compile_ms(&self) -> u64 {
        duration_ms_u64(self.compile_duration)
    }

    fn literal_prefilter_ms(&self) -> u64 {
        duration_ms_u64(self.literal_prefilter_duration)
    }

    fn scope_count_ms(&self) -> u64 {
        duration_ms_u64(self.scope_count_duration)
    }

    fn scan_ms(&self) -> u64 {
        duration_ms_u64(self.scan_duration)
    }

    fn candidate_filter_ms(&self) -> u64 {
        duration_ms_u64(self.candidate_filter_duration)
    }

    fn scope_filter_ms(&self) -> u64 {
        duration_ms_u64(self.scope_filter_duration)
    }

    fn read_ms(&self) -> u64 {
        duration_ms_u64(self.read_duration)
    }

    fn whole_file_precheck_ms(&self) -> u64 {
        duration_ms_u64(self.whole_file_precheck_duration)
    }

    fn line_eval_ms(&self) -> u64 {
        duration_ms_u64(self.line_eval_duration)
    }

    fn match_bookkeeping_ms(&self) -> u64 {
        duration_ms_u64(self.match_bookkeeping_duration)
    }

    fn merge_ms(&self) -> u64 {
        duration_ms_u64(self.merge_duration)
    }

    fn sort_dedup_ms(&self) -> u64 {
        duration_ms_u64(self.sort_dedup_duration)
    }

    fn rank_truncate_ms(&self) -> u64 {
        duration_ms_u64(self.rank_truncate_duration)
    }

    fn response_build_ms(&self) -> u64 {
        duration_ms_u64(self.response_build_duration)
    }

    fn response_finalize_ms(&self) -> u64 {
        duration_ms_u64(self.response_finalize_duration)
    }

    fn measured_scan_phase_ms(&self) -> u64 {
        self.candidate_filter_ms()
            .saturating_add(self.scope_filter_ms())
            .saturating_add(self.read_ms())
            .saturating_add(self.whole_file_precheck_ms())
            .saturating_add(self.line_eval_ms())
            .saturating_add(self.match_bookkeeping_ms())
    }

    fn scan_bottleneck_ms(&self, phase_ms: u64) -> u64 {
        let scan_wall_ms = self.scan_ms();
        let measured_scan_ms = self.measured_scan_phase_ms();
        if !self.parallel_scan || scan_wall_ms == 0 || measured_scan_ms <= scan_wall_ms {
            return phase_ms;
        }
        let scaled = u128::from(phase_ms)
            .saturating_mul(u128::from(scan_wall_ms))
            / u128::from(measured_scan_ms);
        scaled.min(u128::from(u64::MAX)) as u64
    }

    fn candidate_filter_bottleneck_ms(&self) -> u64 {
        self.scan_bottleneck_ms(self.candidate_filter_ms())
    }

    fn scope_filter_bottleneck_ms(&self) -> u64 {
        self.scan_bottleneck_ms(self.scope_filter_ms())
    }

    fn read_bottleneck_ms(&self) -> u64 {
        self.scan_bottleneck_ms(self.read_ms())
    }

    fn whole_file_precheck_bottleneck_ms(&self) -> u64 {
        self.scan_bottleneck_ms(self.whole_file_precheck_ms())
    }

    fn line_eval_bottleneck_ms(&self) -> u64 {
        self.scan_bottleneck_ms(self.line_eval_ms())
    }

    fn match_bookkeeping_bottleneck_ms(&self) -> u64 {
        self.scan_bottleneck_ms(self.match_bookkeeping_ms())
    }

    fn observed_total_ms(&self) -> u64 {
        self.scan_ms()
            .saturating_add(self.merge_ms())
            .saturating_add(self.sort_dedup_ms())
            .saturating_add(self.rank_truncate_ms())
            .saturating_add(self.response_build_ms())
            .saturating_add(self.response_finalize_ms())
    }

    fn scan_residual_ms(&self) -> u64 {
        self.scan_ms().saturating_sub(self.measured_scan_phase_ms())
    }

    fn to_json(&self) -> Value {
        json!({
            "compileMs": self.compile_ms(),
            "literalPrefilterMs": self.literal_prefilter_ms(),
            "scopeCountMs": self.scope_count_ms(),
            "scanMs": self.scan_ms(),
            "parallelScan": self.parallel_scan,
            "workerThreads": self.worker_threads,
            "scanWallMs": self.scan_ms(),
            "readMs": self.read_bottleneck_ms(),
            "readSumMs": self.read_ms(),
            "wholeFilePrecheckMs": self.whole_file_precheck_bottleneck_ms(),
            "wholeFilePrecheckSumMs": self.whole_file_precheck_ms(),
            "lineEvalMs": self.line_eval_bottleneck_ms(),
            "lineEvalSumMs": self.line_eval_ms(),
            "candidateFilterMs": self.candidate_filter_bottleneck_ms(),
            "candidateFilterSumMs": self.candidate_filter_ms(),
            "scopeFilterMs": self.scope_filter_bottleneck_ms(),
            "scopeFilterSumMs": self.scope_filter_ms(),
            "matchBookkeepingMs": self.match_bookkeeping_bottleneck_ms(),
            "matchBookkeepingSumMs": self.match_bookkeeping_ms(),
            "mergeMs": self.merge_ms(),
            "sortDedupMs": self.sort_dedup_ms(),
            "rankTruncateMs": self.rank_truncate_ms(),
            "responseBuildMs": self.response_build_ms(),
            "responseFinalizeMs": self.response_finalize_ms(),
            "scanResidualMs": self.scan_residual_ms(),
            "schemaVersion": 2,
            "filesConsidered": self.files_considered,
            "scopeFiles": self.scope_files,
            "scheduledFiles": self.scheduled_files,
            "filesVisited": self.files_visited,
            "filesSkippedByPrefilter": self.files_skipped_by_prefilter,
            "filesSkippedByScope": self.files_skipped_by_scope,
            "filesRead": self.files_read,
            "bytesRead": self.bytes_read,
            "wholeFilePrecheckFiles": self.whole_file_precheck_files,
            "wholeFilePrecheckMatchedFiles": self.whole_file_precheck_matched_files,
            "lineEvalFiles": self.line_eval_files,
            "lineEvalLines": self.line_eval_lines,
            "matchedFiles": self.matched_files,
        })
    }
}

fn duration_ms_u64(duration: Duration) -> u64 {
    let millis = duration.as_millis();
    millis.min(u128::from(u64::MAX)) as u64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineRegexBottleneck {
    FileRead,
    WholeFilePrecheck,
    LineEvaluation,
    Filtering,
    MatchBookkeeping,
    MergeSortOrResponse,
    ScanResidual,
    NoClearDominantPhase,
}

fn classify_line_regex_bottleneck(telemetry: &LineRegexScanTelemetry) -> LineRegexBottleneck {
    let merge_sort_or_response_ms = telemetry
        .merge_ms()
        .saturating_add(telemetry.sort_dedup_ms())
        .saturating_add(telemetry.rank_truncate_ms())
        .saturating_add(telemetry.response_build_ms())
        .saturating_add(telemetry.response_finalize_ms());
    let filtering_ms = telemetry
        .candidate_filter_bottleneck_ms()
        .saturating_add(telemetry.scope_filter_bottleneck_ms());
    let phases = [
        (LineRegexBottleneck::FileRead, telemetry.read_bottleneck_ms()),
        (
            LineRegexBottleneck::WholeFilePrecheck,
            telemetry.whole_file_precheck_bottleneck_ms(),
        ),
        (LineRegexBottleneck::LineEvaluation, telemetry.line_eval_bottleneck_ms()),
        (LineRegexBottleneck::Filtering, filtering_ms),
        (
            LineRegexBottleneck::MatchBookkeeping,
            telemetry.match_bookkeeping_bottleneck_ms(),
        ),
        (LineRegexBottleneck::MergeSortOrResponse, merge_sort_or_response_ms),
        (LineRegexBottleneck::ScanResidual, telemetry.scan_residual_ms()),
    ];
    let (phase, phase_ms) = phases
        .into_iter()
        .max_by_key(|(_, phase_ms)| *phase_ms)
        .unwrap_or((LineRegexBottleneck::NoClearDominantPhase, 0));
    if phase_ms < LINE_REGEX_DOMINANT_PHASE_MIN_MS
        || phase_ms.saturating_mul(4) < telemetry.observed_total_ms()
    {
        LineRegexBottleneck::NoClearDominantPhase
    } else {
        phase
    }
}

fn line_regex_phase_hint(
    telemetry: &LineRegexScanTelemetry,
    search_elapsed_ms: u64,
    index_files: usize,
    prefilter_used: bool,
    prefilter_reason: Option<&str>,
) -> String {
    let prefilter_context = if prefilter_used {
        format!(
            "The literal-trigram prefilter narrowed the scan to {} candidate files.",
            telemetry.scheduled_files
        )
    } else if let Some(reason) = prefilter_reason {
        format!(
            "The literal-trigram prefilter was attempted but did not narrow the search \
             (execution.reason: \"{}\").",
            reason
        )
    } else {
        "The literal-trigram prefilter could not narrow the search.".to_string()
    };

    let phase_context = match classify_line_regex_bottleneck(telemetry) {
        LineRegexBottleneck::FileRead => "Measured telemetry shows file reads dominate the scan; narrow scope with dir=/file=/ext= or use a literal terms=[\"...\"] query when possible.",
        LineRegexBottleneck::WholeFilePrecheck => "Measured telemetry shows whole-file regex prechecks dominate; simplify the regex or require a distinctive word of 3+ characters anywhere in it (in every alternative).",
        LineRegexBottleneck::LineEvaluation => "Measured telemetry shows per-line regex evaluation is the dominant phase; simplify lookarounds, unicode classes, and nested quantifiers.",
        LineRegexBottleneck::Filtering => "Measured telemetry shows candidate/scope filtering dominates; narrow dir=/file=/ext= filters or use more selective file filters.",
        LineRegexBottleneck::MatchBookkeeping => "Measured telemetry shows match bookkeeping dominates; reduce showLines/context work or narrow the match set.",
        LineRegexBottleneck::MergeSortOrResponse => "Measured telemetry shows merge/sort/truncation/response building dominates; reduce maxResults/showLines/contextLines or narrow the match set.",
        LineRegexBottleneck::ScanResidual => "Measured telemetry shows significant residual scan-loop overhead outside named phases; inspect summary.lineRegexScan before choosing the next optimization.",
        LineRegexBottleneck::NoClearDominantPhase => "No single measured phase clearly dominates; inspect summary.lineRegexScan for the phase breakdown before choosing a mitigation.",
    };

    format!(
        "lineRegex took {}ms over an index of {} files. {} {} See `xray_help tool=\"xray_grep\"` for full guidance.",
        search_elapsed_ms, index_files, prefilter_context, phase_context
    )
}

fn apply_line_regex_scan_summary(summary: &mut Value, telemetry: &LineRegexScanTelemetry) {
    if let Some(obj) = summary.as_object_mut() {
        obj.insert("lineRegexScan".to_string(), telemetry.to_json());
    }
}

fn finalize_line_regex_summary(
    summary: &mut Value,
    prefilter_info: &LiteralPrefilterInfo,
    scan_telemetry: &mut LineRegexScanTelemetry,
    total_elapsed_ms: u64,
    search_mode: &str,
) -> String {
    apply_literal_prefilter_summary(
        summary,
        prefilter_info,
        scan_telemetry,
        total_elapsed_ms,
        search_mode,
    );
    if search_mode.starts_with("lineRegex")
        && prefilter_info.total_files >= LINE_REGEX_LARGE_INDEX_FILES
        && let Some(obj) = summary.as_object_mut()
    {
        obj.insert(
            "perfHint".to_string(),
            json!(LINE_REGEX_PERF_HINT_PLACEHOLDER),
        );
    }
    scan_telemetry.response_finalize_duration =
        Duration::from_millis(LINE_REGEX_RESPONSE_FINALIZE_PLACEHOLDER_MS);
    apply_line_regex_scan_summary(summary, scan_telemetry);
    scan_telemetry.response_finalize_duration = Duration::default();
    json_to_string(summary)
}

fn replace_response_finalize_placeholder(response: String, response_finalize_ms: u64) -> String {
    response.replacen(
        &format!(
            "\"responseFinalizeMs\":{}",
            LINE_REGEX_RESPONSE_FINALIZE_PLACEHOLDER_MS
        ),
        &format!("\"responseFinalizeMs\":{}", response_finalize_ms),
        1,
    )
}

fn replace_perf_hint_placeholder(response: String, hint: Option<String>) -> String {
    let placeholder_json = json_to_string(&json!(LINE_REGEX_PERF_HINT_PLACEHOLDER));
    let placeholder_field = format!("\"perfHint\":{}", placeholder_json);
    if let Some(hint) = hint {
        return response.replacen(
            &placeholder_field,
            &format!("\"perfHint\":{}", json_to_string(&json!(hint))),
            1,
        );
    }
    for pattern in [
        format!(",{}", placeholder_field),
        format!("{},", placeholder_field),
        placeholder_field,
    ] {
        if response.contains(&pattern) {
            return response.replacen(&pattern, "", 1);
        }
    }
    response
}

fn final_line_regex_perf_hint(
    search_mode: &str,
    total_elapsed_ms: u64,
    prefilter_info: &LiteralPrefilterInfo,
    scan_telemetry: &LineRegexScanTelemetry,
) -> Option<String> {
    line_regex_perf_hint(
        search_mode,
        total_elapsed_ms,
        prefilter_info.total_files,
        prefilter_info.used,
        Some(scan_telemetry),
        prefilter_info.reason.as_deref(),
    )
}


/// Maximum ratio of `candidate_files / total_files` at which the literal
/// prefilter is considered worth applying. Above this threshold the trigram
/// intersection cost is comparable to (or worse than) just reading every
/// surviving file, so we fall back to the original full-scan path. 0.5 is
/// an empirically chosen midpoint; refine after AC-4 measurements land.
const LITERAL_PREFILTER_MAX_RATIO: f64 = 0.5;

/// Limit on the index tokens that the prefilter checks per file in scope. On a
/// 180k-file index a token costs about 0.5 us and a file scan about 65 us, so
/// the lookup stays below a tenth of the scan it tries to avoid.
const PREFILTER_LOOKUP_TOKENS_PER_FILE: usize = 12;
/// Lookups below this size take at most about 20 ms and are always allowed.
const PREFILTER_LOOKUP_MIN_TOKENS: usize = 32_768;

/// Evaluates a [`FragmentQuery`] against the trigram index. Each distinct
/// fragment is looked up once per request. Fragments that would exceed
/// `token_budget` are treated as [`FragmentQuery::Any`].
struct FragmentFiles<'a> {
    index: &'a ContentIndex,
    cache: HashMap<String, Rc<FileSet>>,
    token_budget: usize,
}

impl<'a> FragmentFiles<'a> {
    fn new(index: &'a ContentIndex, files_in_scope: usize) -> Self {
        Self {
            index,
            cache: HashMap::new(),
            token_budget: files_in_scope
                .saturating_mul(PREFILTER_LOOKUP_TOKENS_PER_FILE)
                .max(PREFILTER_LOOKUP_MIN_TOKENS),
        }
    }

    /// Upper bound on the tokens to check for `query`: a token with the
    /// fragment is listed under each of its trigrams, so the rarest one counts.
    fn lookup_tokens(&self, query: &FragmentQuery) -> usize {
        match query {
            FragmentQuery::Any => 0,
            FragmentQuery::Fragment(text) if self.cache.contains_key(text) => 0,
            FragmentQuery::Fragment(text) => {
                utils::ordered_trigram_posting_lists(text, &self.index.trigram)
                    .map_or(0, |posting_lists| posting_lists[0].len())
            }
            FragmentQuery::And(parts) | FragmentQuery::Or(parts) => {
                parts.iter().map(|part| self.lookup_tokens(part)).sum()
            }
        }
    }

    /// Files that satisfy `query`, or `None` when it does not constrain them.
    fn matching(&mut self, query: &FragmentQuery) -> Option<Rc<FileSet>> {
        match query {
            FragmentQuery::Any => None,
            FragmentQuery::Fragment(text) => {
                if let Some(files) = self.cache.get(text) {
                    return Some(Rc::clone(files));
                }
                self.token_budget = self.token_budget.checked_sub(self.lookup_tokens(query))?;
                let files = Rc::new(files_containing_substring(text, self.index));
                self.cache.insert(text.clone(), Rc::clone(&files));
                Some(files)
            }
            FragmentQuery::And(parts) => {
                // Rare words first: they narrow the most and cost the least.
                let mut parts: Vec<_> = parts.iter().collect();
                parts.sort_by_cached_key(|part| self.lookup_tokens(part));
                let mut common: Option<Rc<FileSet>> = None;
                for part in parts {
                    let Some(files) = self.matching(part) else { continue };
                    match &mut common {
                        None => common = Some(files),
                        Some(common) => Rc::make_mut(common).intersect_with(&files),
                    }
                    if common.as_ref().is_some_and(|files| files.is_empty()) {
                        break;
                    }
                }
                common
            }
            FragmentQuery::Or(parts) => {
                // One skipped alternative makes the other lookups useless.
                if self.lookup_tokens(query) > self.token_budget {
                    return None;
                }
                let mut union = FileSet::empty(self.index);
                for part in parts {
                    union.union_with(&*self.matching(part)?);
                }
                Some(Rc::new(union))
            }
        }
    }
}

/// Compute the candidate file set for `handle_line_regex_search` from the
/// word fragments that each regex pattern requires.
///
/// Returns `(Some(set), info)` when the prefilter narrowed the search and
/// `(None, info)` when callers must fall back to scanning every file.
/// Fallback triggers: the index has no files, every pattern is
/// unprefilterable, an OR-mode batch contains an unprefilterable pattern
/// (because OR with a missing constraint is unconstrained), the lookup would
/// cost more than it can save on `files_in_scope`, or the candidate ratio
/// exceeded [`LITERAL_PREFILTER_MAX_RATIO`].
///
/// Correctness: every file with a match satisfies the pattern's
/// [`FragmentQuery`], so the prefilter may overestimate the candidates but
/// never drops one. The per-line regex remains the final arbiter on every
/// surviving file, so extra candidates are harmless and case-sensitive
/// patterns stay correct.
fn compute_literal_prefilter(
    index: &ContentIndex,
    patterns: &[String],
    mode_and: bool,
    files_in_scope: usize,
) -> (Option<HashSet<u32>>, LiteralPrefilterInfo) {
    let total_files = index.files.len();
    let mut info = LiteralPrefilterInfo {
        total_files,
        ..LiteralPrefilterInfo::default()
    };

    if patterns.is_empty() || total_files == 0 {
        info.reason = Some("empty pattern list or empty index".into());
        return (None, info);
    }

    let queries: Vec<FragmentQuery> = patterns
        .iter()
        .map(|pattern| grep_literal_extract::required_fragments(pattern))
        .collect();

    let all_unprefilterable = queries.iter().all(|query| *query == FragmentQuery::Any);
    // AND mode ignores patterns without a constraint: the remaining ones still
    // cover every file that can match all patterns. In OR mode one such pattern
    // leaves the whole batch unconstrained.
    let batch = if mode_and { FragmentQuery::and(queries) } else { FragmentQuery::or(queries) };

    let mut fragments = BTreeSet::new();
    batch.collect_fragments(&mut fragments);
    info.extracted_fragments = fragments.into_iter().collect();
    // `(?i)` adds rare non-ASCII case variants (`cla\u{17F}s`). The summary
    // shows only the first few fragments, so list the plain ones first.
    info.extracted_fragments.sort_by_key(|text| !text.is_ascii());

    let Some(candidate_set) = FragmentFiles::new(index, files_in_scope).matching(&batch) else {
        info.reason = Some(if all_unprefilterable {
            "no pattern has extractable literals".into()
        } else if batch == FragmentQuery::Any {
            "OR mode contains an unprefilterable pattern".into()
        } else {
            format!(
                "required words are too common to look up for {files_in_scope} files in scope")
        });
        return (None, info);
    };

    let candidate_count = candidate_set.len();
    info.candidate_files = candidate_count;

    // Short-circuit: if the prefilter does not eliminate at least half the
    // index, the per-file regex pre-check is cheaper than maintaining the
    // candidate hashset.
    let ratio = candidate_count as f64 / total_files as f64;
    if ratio > LITERAL_PREFILTER_MAX_RATIO {
        info.short_circuited = true;
        info.reason = Some(format!(
            "candidate set covers {}/{} files (>{:.0}% threshold)",
            candidate_count,
            total_files,
            LITERAL_PREFILTER_MAX_RATIO * 100.0
        ));
        return (None, info);
    }

    info.used = true;
    debug!(
        "[lineRegex-prefilter] extracted {} fragment(s), candidates {}/{} ({:.1}%)",
        info.extracted_fragments.len(),
        candidate_count,
        total_files,
        ratio * 100.0
    );
    (Some(candidate_set.iter().collect()), info)
}

fn line_regex_perf_hint(
    search_mode: &str,
    search_elapsed_ms: u64,
    index_files: usize,
    prefilter_used: bool,
    telemetry: Option<&LineRegexScanTelemetry>,
    prefilter_reason: Option<&str>,
) -> Option<String> {
    if !search_mode.starts_with("lineRegex") {
        return None;
    }
    if search_elapsed_ms < LINE_REGEX_SLOW_MS {
        return None;
    }
    if index_files < LINE_REGEX_LARGE_INDEX_FILES {
        return None;
    }
    if let Some(telemetry) = telemetry {
        return Some(line_regex_phase_hint(
            telemetry,
            search_elapsed_ms,
            index_files,
            prefilter_used,
            prefilter_reason,
        ));
    }
    if prefilter_used {
        return Some(format!(
            "lineRegex took {}ms over an index of {} files even with the literal-trigram prefilter applied. \
             Inspect `summary.lineRegexScan` for the measured phase breakdown, then narrow scope with dir=/file=/ext= \
             or simplify the regex. See `xray_help tool=\"xray_grep\"` for full guidance.",
            search_elapsed_ms, index_files
        ));
    }
    Some(format!(
        "lineRegex took {}ms over an index of {} files (literal-trigram prefilter could not narrow the search). \
         Inspect `summary.lineRegexScan` for readMs/wholeFilePrecheckMs/lineEvalMs and related phase timings before choosing a mitigation. \
         If the pattern reduces to a fixed substring, drop lineRegex and use terms=[\"...\"] (~1000x faster). \
         To stay in regex: narrow scope with dir=/file=/ext=, require a distinctive word of 3+ characters anywhere in the pattern (in every alternative), \
         or split into a substring prefilter plus a regex client-side filter. See `xray_help tool=\"xray_grep\"` for full guidance.",
        search_elapsed_ms, index_files
    ))
}

/// Cap on `extracted_fragments` entries in the serialised summary. Keeps
/// `summary.literalPrefilter` compact for clients while debug logs retain
/// the full list. Five is empirically enough to diagnose typical mismatches
/// ("why didn't fragment X reach the trigram lookup?").
const LITERAL_PREFILTER_FRAGMENT_PREVIEW: usize = 5;

/// Inject `summary.literalPrefilter` describing how the AC-4 prefilter
/// behaved for this `lineRegex` request. When the prefilter ran AND
/// `search_elapsed_ms` is still slow, also REPLACES `summary.perfHint`
/// with a prefilter-aware variant (the default hint emitted by
/// [`build_grep_base_summary`] assumes no prefilter ran and tells users
/// to do things the prefilter already did, which would mislead).
fn apply_literal_prefilter_summary(
    summary: &mut Value,
    info: &LiteralPrefilterInfo,
    telemetry: &LineRegexScanTelemetry,
    search_elapsed_ms: u64,
    search_mode: &str,
) {
    let Some(obj) = summary.as_object_mut() else {
        return;
    };

    // Cap fragment list for serialisation; record overflow as a separate
    // counter so clients know when the preview was truncated without us
    // changing the array shape.
    let fragments_total = info.extracted_fragments.len();
    let fragments_preview: Vec<&String> = info
        .extracted_fragments
        .iter()
        .take(LITERAL_PREFILTER_FRAGMENT_PREVIEW)
        .collect();

    let mut prefilter = json!({
        "used": info.used,
        "candidateFiles": info.candidate_files,
        "totalFiles": info.total_files,
        "extractedFragments": fragments_preview,
    });
    if fragments_total > LITERAL_PREFILTER_FRAGMENT_PREVIEW {
        prefilter["extractedFragmentsTruncated"] =
            json!(fragments_total - LITERAL_PREFILTER_FRAGMENT_PREVIEW);
    }
    if info.short_circuited {
        prefilter["shortCircuited"] = json!(true);
    }
    if let Some(ref reason) = info.reason {
        prefilter["reason"] = json!(reason);
    }
    if let Some(t) = info.total_files_after_scope {
        prefilter["totalFilesAfterScope"] = json!(t);
    }
    if let Some(c) = info.candidate_files_after_scope {
        prefilter["candidateFilesAfterScope"] = json!(c);
    }
    obj.insert("literalPrefilter".into(), prefilter);

    // Override the perfHint installed by `build_grep_base_summary` when the
    // prefilter ran — the default copy says "no prefilter" and is
    // wrong here. We only override on slow runs (the helper itself returns
    // None for fast runs, so there's nothing to overwrite). Three perfHint
    // states are distinguished:
    //   1. `info.used == true`            → prefilter-applied copy.
    //   2. `info.used == false` AND we have a `reason`  → attempted-but-
    //      discarded copy that points the user at `summary.literalPrefilter`
    //      so they understand why narrowing failed (short-circuit, OR-bail,
    //      words too common). Without this override, the default copy
    //      installed by `build_grep_base_summary` would falsely claim the
    //      regex requires no word that could narrow the search.
    //   3. `info.used == false` AND no `reason`  → by construction the
    //      prefilter wasn't even attempted (non-lineRegex caller); leave
    //      the default copy untouched.
    let slow_enough = search_elapsed_ms >= LINE_REGEX_SLOW_MS
        && info.total_files >= LINE_REGEX_LARGE_INDEX_FILES
        && search_mode.starts_with("lineRegex");
    let perf_hint = if info.used || (slow_enough && info.reason.is_some()) {
        line_regex_perf_hint(
            search_mode,
            search_elapsed_ms,
            info.total_files,
            info.used,
            Some(telemetry),
            info.reason.as_deref(),
        )
    } else {
        None
    };
    if let Some(hint) = perf_hint {
        obj.insert("perfHint".into(), json!(hint));
    }
}

/// Attach the `dirAutoConverted` hint to summary when dir= was a file path.
/// Called from every response builder so the note reaches the LLM regardless of search mode.
fn apply_dir_auto_converted_note(summary: &mut Value, params: &GrepSearchParams) {
    if let Some(ref note) = params.dir_auto_converted_note {
        summary["dirAutoConverted"] = json!(note);
    }
}

/// Finalize grep results: filter by AND mode, sort/dedup lines, sort by TF-IDF descending.
/// Returns (sorted_results, total_files_before_truncation, total_occurrences).
fn finalize_grep_results(
    file_scores: HashMap<u32, FileScoreEntry>,
    mode_and: bool,
    term_count: usize,
) -> (Vec<FileScoreEntry>, usize, usize) {
    let mut results: Vec<FileScoreEntry> = file_scores
        .into_values()
        .filter(|fs| !mode_and || fs.terms_matched >= term_count)
        .collect();

    // Sort/dedup lines
    for result in &mut results {
        result.lines.sort();
        result.lines.dedup();
    }

    // Sort by TF-IDF descending, then path for deterministic ties.
    results.sort_by(|a, b| {
        b.tf_idf
            .total_cmp(&a.tf_idf)
            .then_with(|| a.file_path.cmp(&b.file_path))
    });

    let total_files = results.len();
    let total_occurrences: usize = results.iter().map(|r| r.occurrences).sum();

    (results, total_files, total_occurrences)
}

/// Ensure the trigram index is up-to-date. Called before substring search.
/// If `trigram_dirty` is set, rebuilds the trigram index with minimal write-lock time.
#[derive(Debug, Clone, Copy, Default)]
struct TrigramEnsureOutcome {
    wait_ms: f64,
    build_ms: f64,
}

fn ensure_trigram_index(ctx: &HandlerContext) -> TrigramEnsureOutcome {
    rebuild_trigram_index_singleflight(
        &ctx.index,
        &ctx.trigram_build_gate,
        true,
        utils::TrigramBuildTrigger::Query,
    )
}

fn attach_trigram_query_timing(
    result: &mut ToolCallResult,
    query_elapsed: std::time::Duration,
    timing: Option<TrigramEnsureOutcome>,
    include_metrics: bool,
) {
    if !include_metrics {
        return;
    }
    let Some(timing) = timing else { return; };
    if result.is_error { return; }
    let Some(content) = result.content.first_mut() else { return; };
    let Ok(mut output) = serde_json::from_str::<Value>(&content.text) else { return; };
    let Some(summary) = output.get_mut("summary").and_then(Value::as_object_mut) else {
        return;
    };
    summary.insert("queryMs".to_string(), json!(query_elapsed.as_secs_f64() * 1000.0));
    summary.insert("waitForTrigramMs".to_string(), json!(timing.wait_ms));
    summary.insert("trigramBuildMs".to_string(), json!(timing.build_ms));
    content.text = json_to_string(&output);
}


#[derive(Default)]
pub(super) struct TrigramWorker {
    pending: Option<(Instant, Instant, utils::TrigramBuildTrigger)>,
    handle: Option<std::thread::JoinHandle<()>>,
    warmup: Option<std::thread::JoinHandle<()>>,
    running: bool,
    closed: bool,
    generation: u64,
}

impl utils::TrigramRebuildGate {
    pub(crate) fn trigram_deadline(&self, first: Instant, last: Instant) -> Instant {
        // A forced batch is not a quiet period. New notifications can only push
        // the quiet deadline out, so recheck on wake rather than waking per event.
        let event = *self.last_content_event.lock().unwrap_or_else(|e| e.into_inner());
        let quiet = last.max(event.unwrap_or(last)) + Duration::from_secs(1);
        quiet.min(first + Duration::from_secs(30))
    }

    pub(crate) fn stop_worker(&self, shutdown: bool) {
        let mut worker = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        worker.closed |= shutdown;
        worker.pending = None;
        worker.generation += 1;
        worker.running = false;
        let handles = [worker.handle.take(), worker.warmup.take()];
        self.wake.notify_all();
        drop(worker);
        for handle in handles.into_iter().flatten() {
            if handle.join().is_err() {
                warn!("trigram worker panicked; dirty index will be rebuilt on demand");
            }
        }
    }
}

pub(crate) fn schedule_watcher_trigram(
    index: &Arc<RwLock<ContentIndex>>,
    gate: &Arc<utils::TrigramRebuildGate>,
) {
    if !index.read().unwrap_or_else(|e| e.into_inner()).trigram_dirty { return; }
    gate.mark_dirty(utils::TrigramDirtyTrigger::Watcher);
    schedule_trigram(index, gate, utils::TrigramBuildTrigger::Watcher);
}

pub(crate) fn schedule_trigram_rebuild_after_edit(ctx: &HandlerContext) {
    if !ctx.index.read().unwrap_or_else(|e| e.into_inner()).trigram_dirty { return; }
    ctx.trigram_build_gate.mark_dirty(utils::TrigramDirtyTrigger::Edit);
    schedule_trigram(&ctx.index, &ctx.trigram_build_gate, utils::TrigramBuildTrigger::Edit);
}

fn schedule_trigram(
    index: &Arc<RwLock<ContentIndex>>,
    gate: &Arc<utils::TrigramRebuildGate>,
    trigger: utils::TrigramBuildTrigger,
) {
    let mut worker = gate.worker.lock().unwrap_or_else(|e| e.into_inner());
    if worker.closed { return; }
    let now = Instant::now();
    let first = worker.pending.map_or(now, |p| p.0);
    worker.pending = Some((first, now, trigger));
    if worker.running {
        gate.wake.notify_one();
        return;
    }
    let generation = worker.generation;
    let index = Arc::clone(index);
    let bg_gate = Arc::clone(gate);
    match std::thread::Builder::new().name("xray-trigram-rebuild".into())
        .spawn(move || run_trigram_worker(index, bg_gate, generation))
    {
        Ok(handle) => {
            worker.handle = Some(handle);
            worker.running = true;
        }
        Err(error) => {
            worker.pending = None;
            warn!(%error, "failed to start trigram worker; falling back to query rebuild");
        }
    }
}

fn run_trigram_worker(
    index: Arc<RwLock<ContentIndex>>,
    gate: Arc<utils::TrigramRebuildGate>,
    generation: u64,
) {
    let mut worker = gate.worker.lock().unwrap_or_else(|e| e.into_inner());
    while worker.generation == generation {
        let Some((first, last, trigger)) = worker.pending else {
            worker.running = false;
            return;
        };
        let deadline = gate.trigram_deadline(first, last);
        if let Some(delay) = deadline.checked_duration_since(Instant::now()) {
            worker = gate.wake.wait_timeout(worker, delay).unwrap_or_else(|e| e.into_inner()).0;
            continue;
        }
        worker.pending = None;
        drop(worker);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rebuild_trigram_index_singleflight(&index, &gate, false, trigger);
            index.read().unwrap_or_else(|e| e.into_inner()).trigram_dirty
        }));
        if result.is_err() {
            warn!("trigram rebuild panicked; retaining dirty index for query fallback");
        }
        worker = gate.worker.lock().unwrap_or_else(|e| e.into_inner());
        // A query or startup build may have owned the gate at the deadline.
        if worker.generation == generation && worker.pending.is_none() && matches!(result, Ok(true)) {
            let now = Instant::now();
            worker.pending = Some((now, now, trigger));
        }
    }
}

/// Startup trigram warm-up that also clears `trigram_dirty` if needed.
///
/// Plain `ContentIndex::warm_up()` only faults pages in via `black_box`; if
/// the persisted index was saved with `trigram_dirty=true` (a previous
/// session ended with pending edits before a wide grep ran), warm-up leaves
/// the dirty flag set, and the first wide `xray_grep` after startup ends up
/// paying the full ~3 s rebuild + transient peak RSS spike (~+800 MB on
/// Shared). This helper does the rebuild ahead of time, gated by the same
/// single-flight `TrigramRebuildGate` that the edit/grep handlers share, so
/// a watcher edit landing during warm-up cannot race the rebuild.
///
/// Returns `(trigram_count, token_count)` — the same shape as `warm_up`
/// so the caller can preserve the `trigramWarmupReady` log fields.
pub(crate) fn warm_trigram_index(
    index: &Arc<RwLock<ContentIndex>>,
    gate: &Arc<utils::TrigramRebuildGate>,
) -> (usize, usize) {
    // The gate owner rechecks under the snapshot read lock.
    let needs_rebuild = match index.read() {
        Ok(idx) => idx.trigram_dirty,
        Err(poisoned) => poisoned.into_inner().trigram_dirty,
    };
    if needs_rebuild {
        gate.mark_dirty(utils::TrigramDirtyTrigger::Startup);
        rebuild_trigram_index_singleflight(
            index,
            gate,
            false,
            utils::TrigramBuildTrigger::Startup,
        );
    }
    // Always page-in: after a fresh rebuild the new trigram pages are hot,
    // but the surrounding inverted-index keys / postings still benefit from
    // the explicit fault-in pass that `warm_up()` performs.
    let idx = index.read().unwrap_or_else(|e| e.into_inner());
    idx.warm_up()
}

/// Eager-startup variant of [`warm_trigram_index`] that performs phase-1
/// (snapshot tokens, retaining dirty) **synchronously on the caller thread**,
/// then spawns a background thread for the offline build + swap + page-in.
///
/// Why split: on a cache-load startup, `cmd_serve` spawns this warm-up
/// alongside `schedule_rebuild_file_tokens`. The latter holds the
/// `ContentIndex` write lock for ~3 s on a 76K-file workspace. Snapshotting
/// under a read lock before starting that writer lets the offline trigram
/// build run in parallel with the file_tokens rebuild.
///
/// The guard is created before spawning so spawn failure releases waiters too.
pub(crate) fn start_warm_trigram_index(
    index: &Arc<RwLock<ContentIndex>>,
    gate: &Arc<utils::TrigramRebuildGate>,
) {
    let mut worker = gate.worker.lock().unwrap_or_else(|e| e.into_inner());
    if worker.closed { return; }
    let mut building = gate.building.lock().unwrap_or_else(|e| e.into_inner());
    if *building { return; }
    *building = true;
    drop(building);
    let guard = TrigramBuildGuard { gate: Arc::clone(gate), completed: None };
    let snapshot = trigram_snapshot(index);
    if snapshot.is_some() {
        gate.mark_dirty(utils::TrigramDirtyTrigger::Startup);
    }
    let index = Arc::clone(index);
    let start = Instant::now();
    match std::thread::Builder::new().name("xray-trigram-warmup".into()).spawn(move || {
        crate::index::log_phase("trigramWarmupStarted", &[]);
        if let Some(snapshot) = snapshot {
            build_and_publish_trigram(&index, guard, snapshot, utils::TrigramBuildTrigger::Startup);
        } else {
            drop(guard);
        }
        let (trigrams, tokens) = index.read().unwrap_or_else(|e| e.into_inner()).warm_up();
        crate::index::log_phase("trigramWarmupReady", &[
            ("trigramWarmupMs", crate::index::format_duration_ms(start.elapsed())),
            ("trigrams", trigrams.to_string()),
            ("tokens", tokens.to_string()),
        ]);
        crate::index::log_memory("serve: trigram warm-up done");
    }) {
        Ok(handle) => worker.warmup = Some(handle),
        Err(error) => warn!(%error, "failed to spawn trigram warm-up; query fallback available"),
    }
}

fn trigram_snapshot(index: &RwLock<ContentIndex>) -> Option<(u64, Vec<String>)> {
    let idx = index.read().unwrap_or_else(|e| e.into_inner());
    idx.trigram_dirty.then(|| (idx.trigram_generation, idx.index.keys().cloned().collect()))
}

fn rebuild_trigram_index_singleflight(
    index: &Arc<RwLock<ContentIndex>>,
    gate: &Arc<utils::TrigramRebuildGate>,
    wait_for_inflight: bool,
    trigger: utils::TrigramBuildTrigger,
) -> TrigramEnsureOutcome {
    let mut building = gate.building.lock().unwrap_or_else(|e| e.into_inner());
    if *building {
        if !wait_for_inflight { return TrigramEnsureOutcome::default(); }
        let start = Instant::now();
        // After one attempt the caller rechecks freshness under its search lock.
        drop(gate.done.wait(building).unwrap_or_else(|e| e.into_inner()));
        return TrigramEnsureOutcome { wait_ms: start.elapsed().as_secs_f64() * 1000.0, build_ms: 0.0 };
    }
    *building = true;
    drop(building);
    let guard = TrigramBuildGuard { gate: Arc::clone(gate), completed: None };
    let Some(snapshot) = trigram_snapshot(index) else { return TrigramEnsureOutcome::default(); };
    let build_ms = build_and_publish_trigram(index, guard, snapshot, trigger);
    TrigramEnsureOutcome { wait_ms: 0.0, build_ms }
}

fn build_and_publish_trigram(
    index: &RwLock<ContentIndex>,
    mut guard: TrigramBuildGuard,
    (generation, tokens): (u64, Vec<String>),
    trigger: utils::TrigramBuildTrigger,
) -> f64 {
    #[cfg(test)]
    {
        guard.gate.attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let hook = guard.gate.after_snapshot.lock().unwrap().take();
        if let Some(hook) = hook { hook(); }
    }
    let start = Instant::now();
    let trigram = build_trigram_index_from_tokens(tokens, 0);
    let build_ms = start.elapsed().as_secs_f64() * 1000.0;
    let mut idx = index.write().unwrap_or_else(|e| e.into_inner());
    let published = idx.trigram_dirty && idx.trigram_generation == generation;
    if published {
        let previous = std::mem::replace(&mut idx.trigram, trigram);
        idx.trigram_dirty = false;
        drop(idx);
        guard.complete(trigger, build_ms);
        drop(previous);
    } else {
        drop(idx);
    }
    info!(?trigger, build_ms, published, "[grep-trace] trigram rebuild finished");
    build_ms
}

struct TrigramBuildGuard {
    gate: Arc<utils::TrigramRebuildGate>,
    completed: Option<(utils::TrigramBuildTrigger, f64)>,
}

impl TrigramBuildGuard {
    fn complete(&mut self, trigger: utils::TrigramBuildTrigger, build_ms: f64) {
        self.completed = Some((trigger, build_ms));
    }
}

impl Drop for TrigramBuildGuard {
    fn drop(&mut self) {
        let mut building = self.gate.building.lock().unwrap_or_else(|e| e.into_inner());
        // Publish completion before releasing waiters.
        if let Some((trigger, build_ms)) = self.completed.take() {
            self.gate.record_build_completed(trigger, build_ms);
        }
        *building = false;
        self.gate.done.notify_all();
    }
}

/// Check if a file passes all grep filters (dir, ext, excludeDir, exclude).
/// Returns true if the file should be included in results.
fn passes_common_file_filters(file_path: &str, params: &GrepSearchParams) -> bool {
    if !params.ext_filter.is_empty() {
        let joined = params.ext_filter.join(",");
        if !matches_ext_filter(file_path, &joined) { return false; }
    }

    let needs_lower = !params.exclude_patterns.is_empty() || !params.exclude_lower.is_empty();
    let path_lower = if needs_lower {
        utils::normalize_path_sep(file_path).to_lowercase()
    } else {
        String::new()
    };
    if !params.exclude_patterns.is_empty()
        && params.exclude_patterns.matches(&path_lower) { return false; }
    if params.exclude_lower.iter().any(|exclude| path_lower.contains(exclude.as_str())) {
        return false;
    }
    true
}


fn passes_file_filters(file_path: &str, params: &GrepSearchParams) -> bool {
    debug_assert!(params.exact_file_path.is_none());

    if let Some(prefix) = params.dir_filter
        && !is_under_dir(file_path, prefix) { return false; }

    // File name/path filter (substring OR over the user-supplied array):
    // each entry in `file_filter` is one substring; the file passes if any
    // entry hits either the full path or the basename (case-insensitive).
    // Empty Vec means "no filter".
    if !params.file_filter.is_empty() {
        let basename_lower = std::path::Path::new(file_path)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();
        let fp_lower = utils::normalize_path_sep(file_path).to_lowercase();
        let any_match = params.file_filter.iter()
            .map(|t| utils::normalize_path_sep(t).to_lowercase())
            .any(|needle| {
                fp_lower.contains(&needle) || basename_lower.contains(&needle)
            });
        if !any_match { return false; }
    }

    passes_common_file_filters(file_path, params)
}

fn passes_file_filters_for_coverage(file_path: &str, params: &GrepSearchParams) -> bool {
    if let Some(target) = params.exact_file_path {
        let path_key = grep_scope_path_key(file_path);
        let logical_key = grep_scope_path_key(target);
        let canonical_match = params.exact_file_path_canonical
            .as_ref()
            .is_some_and(|canonical| path_key == grep_scope_path_key(canonical));
        if path_key != logical_key && !canonical_match {
            return false;
        }
        return passes_common_file_filters(file_path, params);
    }
    passes_file_filters(file_path, params)
}

/// Returns true when any scoping filter (`dir`/`file`/`exact_file_path`/`ext`/
/// `excludeDir`/`exclude`) is non-default, i.e. `passes_file_filters` may
/// reject some indexed files. Used by the `lineRegex` flow to decide whether
/// to emit `summary.literalPrefilter.{candidate,total}FilesAfterScope` — the
/// counters are only informative when scope actually narrows the corpus.
fn params_have_scope_filter(params: &GrepSearchParams) -> bool {
    params.dir_filter.is_some()
        || params.exact_file_path.is_some()
        || !params.file_filter.is_empty()
        || !params.ext_filter.is_empty()
        || !params.exclude_patterns.is_empty()
        || !params.exclude_lower.is_empty()
}

fn resolve_grep_file_scope(
    index: &ContentIndex,
    params: &GrepSearchParams,
) -> ResolvedFileScope {
    let exact_file_id = params.exact_file_path.as_ref().and_then(|logical_path| {
        let path_to_id = index.path_to_id.as_ref()?;
        let logical_key = crate::path_identity_key(std::path::Path::new(logical_path));
        path_to_id.get(&logical_key).copied().or_else(|| {
            params.exact_file_path_canonical.as_ref().and_then(|canonical_path| {
                let canonical_key = crate::path_identity_key(std::path::Path::new(canonical_path));
                path_to_id.get(&canonical_key).copied()
            })
        })
    });

    ResolvedFileScope::resolve(
        &index.files,
        params_have_scope_filter(params),
        exact_file_id,
        |path| passes_file_filters_for_coverage(path, params),
    )
}

/// Parsed arguments for the grep handler. Extracts all parameter parsing
/// from the main handler to reduce its cognitive complexity.
#[derive(Debug)]
struct ParsedGrepArgs {
    /// Search terms, post-validation. Each entry is one term taken verbatim
    /// from the `terms` array (trimmed; empty entries dropped). Empty Vec
    /// means no terms supplied — only valid when `lineRegex=true` (which
    /// drives off this same array).
    terms: Vec<String>,
    dir_filter: Option<String>,
    /// File extension filter. Empty = no filter; otherwise each entry is one
    /// extension (no leading dot).
    ext_filter: Vec<String>,
    /// File path/basename substring filter (case-insensitive OR). Empty = no
    /// filter. Each entry is one substring; literal `,` inside an entry is
    /// preserved verbatim.
    file_filter: Vec<String>,
    /// When `Some(path)`, the request was `dir=<file>` (auto-converted) and
    /// only that exact file (full normalized LOGICAL path) should match.
    /// Closes the nested-basename leak (`<parent>/sub/Service.cs` was previously
    /// accepted) without losing symlink-path semantics.
    exact_file_path: Option<String>,
    /// Narrow fallback for Windows short/long path aliases when the canonical
    /// file still lives inside the workspace. Not used for symlink targets
    /// outside the workspace.
    exact_file_path_canonical: Option<String>,
    mode_and: bool,
    use_regex: bool,
    use_phrase: bool,
    use_substring: bool,
    /// Line-based regex mode. When true, applies the user-supplied regex
    /// pattern to each line of candidate files (slower than token-based
    /// regex, but supports line anchors `^`/`$`, whitespace, and arbitrary
    /// non-token characters). Mutually exclusive with `phrase`. Implies
    /// `regex=true` (validated in `parse_grep_args`). Auto-disables `substring`.
    use_line_regex: bool,
    context_lines: usize,
    show_lines: bool,
    max_results: usize,
    count_only: bool,
    exclude_dir: Vec<String>,
    exclude: Vec<String>,
    /// Set when user passed a file path in `dir=` — we auto-convert it to
    /// parent dir + file filter and surface this note in the response summary.
    dir_auto_converted_note: Option<String>,
    /// Auto-balance multi-term substring-OR results so a dominant common
    /// term cannot starve rare-term matches. Default `true`.
    auto_balance: bool,
    /// Optional explicit per-term file cap for the dominant-only group when
    /// auto-balance triggers. `None` = derived from `2 * second_max`.
    max_occurrences_per_term: Option<usize>,
    /// Strip per-file payload to `{path, occurrences}` in the final response.
    /// Set by `filesOnly=true` OR implicitly by `invert=true`.
    files_only: bool,
    /// List in-scope files that DID NOT match (`grep -L`). Implies `files_only`.
    /// Validated against scope-required rule in `parse_grep_args`.
    invert: bool,
    /// Saved user-requested `max_results` when `invert=true`, applied to the
    /// FINAL complement by `apply_invert`. `0` if invert is off.
    invert_cap: usize,
}

/// Parse and validate all grep parameters from JSON args.
/// Returns `Ok(ParsedGrepArgs)` on success, `Err(ToolCallResult)` on validation error.
fn parse_grep_args(args: &Value, server_dir: &str) -> Result<ParsedGrepArgs, ToolCallResult> {
    // GREP-015: reject empty/whitespace-only `terms` here instead of letting
    // it propagate into per-mode handlers, where it produces inconsistent
    // failure modes (regex compiles `""` into a match-everything pattern,
    // substring path returns silently empty results, etc.). LLM clients
    // interpret "empty result" as "this code does not exist" — a misleading
    // signal for what is really a malformed query.
    //
    // `terms` is required unless `lineRegex=true` is also set; the line-regex
    // mode can drive entirely off non-token patterns where any element of
    // the array is a valid regex (and an empty array is rejected below in the
    // `lineRegex` branch).
    let mut terms: Vec<String> = match utils::read_string_array(args, "terms") {
        Ok(v) => v,
        Err(e) => return Err(ToolCallResult::error(e)),
    };
    let use_line_regex_peek = args.get("lineRegex").and_then(|v| v.as_bool()).unwrap_or(false);
    if terms.is_empty() && !use_line_regex_peek {
        return Err(ToolCallResult::error(
            "Parameter 'terms' must contain at least one entry. Pass [\"a\",\"b\"] for multi-term search.".to_string(),
        ));
    }

    // Explicit `file` filter (user-provided). Takes precedence over dir-autoconvert filename.
    let file_filter: Vec<String> = match utils::read_string_array(args, "file") {
        Ok(v) => v,
        Err(e) => return Err(ToolCallResult::error(e)),
    };
    // Set ONLY when the `dir=<file>` auto-convert path fires. Carries the FULL
    // resolved path of the targeted file so `passes_file_filters` can do exact
    // path equality (basename-only would let `<parent>/sub/<name>` leak).
    let mut exact_file_path: Option<String> = None;
    let mut exact_file_path_canonical: Option<String> = None;

    let mut dir_auto_converted_note: Option<String> = None;

    let dir_filter: Option<String> = if let Some(dir) = args.get("dir").and_then(|v| v.as_str()) {
        match validate_search_dir(dir, server_dir) {
            Ok(filter) => {
                // Detect file paths passed as dir= and auto-convert to parent-dir + exact-file scope.
                // Historically this returned an error; now we accept it, surface a note in summary,
                // and teach the LLM the correct pattern for next time.
                if let Some(ref resolved) = filter {
                    let path = std::path::Path::new(resolved);
                    if path.is_file() || super::utils::looks_like_file_path(resolved) {
                        let parent = path.parent()
                            .map(|p| p.to_string_lossy().to_string())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| server_dir.to_string());
                        let filename = path.file_name()
                            .map(|f| f.to_string_lossy().to_string())
                            .unwrap_or_default();
                        // Pin to the exact resolved path so siblings AND nested
                        // duplicates of the same basename (`<parent>/sub/<name>`)
                        // can't sneak in via the recursive prefix `dir_filter`.
                        // Explicit user `file=` (substring-OR) is left untouched —
                        // we only set `exact_file_path` when explicitly auto-converted.
                        if !filename.is_empty() {
                            // Keep the LOGICAL path as the primary exact-file
                            // filter so symlinked workspace paths continue to
                            // match the logical paths recorded by the indexer.
                            exact_file_path = Some(resolved.clone());

                            // Narrow fallback for Windows 8.3 short/long path
                            // aliases: if the canonicalized file still lives
                            // inside the workspace boundary, keep that form too
                            // so `passes_file_filters` can recover when the
                            // logical path differs only in root representation
                            // (`RUNNER~1` vs `runneradmin`). We intentionally do
                            // NOT keep canonical paths that point outside the
                            // workspace (symlink/junction targets), because that
                            // would break the logical-path contract.
                            if let Ok(canonical) = std::fs::canonicalize(path) {
                                let canonical = crate::clean_path(&canonical.to_string_lossy());
                                if canonical != resolved.as_str()
                                    && code_xray::is_path_within(&canonical, server_dir)
                                {
                                    exact_file_path_canonical = Some(canonical);
                                }
                            }
                        }
                        dir_auto_converted_note = Some(format!(
                            "dir='{}' looked like a file path — auto-converted to scope=exactly that one file ({}). \
                             To search the WHOLE folder instead, pass dir='{}'. \
                             Note: explicit file='<substring>' uses substring + comma-OR semantics — \
                             it would also match siblings like 'My{}', 'Old{}'.",
                            dir, resolved, parent, filename, filename
                        ));
                        // Re-validate the parent dir against server_dir scope (kept as a
                        // cheap pre-filter; the exact-path check is the real gate).
                        validate_search_dir(&parent, server_dir).unwrap_or_default()
                    } else {
                        filter
                    }
                } else {
                    filter
                }
            },
            Err(msg) => return Err(ToolCallResult::error(msg)),
        }
    } else {
        None
    };

    let ext_filter: Vec<String> = match utils::read_string_array(args, "ext") {
        Ok(v) => v,
        Err(e) => return Err(ToolCallResult::error(e)),
    };
    let mode_and = match read_enum_string_with_default(args, "mode", ALL_GREP_MODES, "or") {
        Ok(m) => m == "and",
        Err(e) => return Err(ToolCallResult::error(e)),
    };
    let mut use_regex = args.get("regex").and_then(|v| v.as_bool()).unwrap_or(false);
    let use_phrase = args.get("phrase").and_then(|v| v.as_bool()).unwrap_or(false);
    let use_line_regex = args.get("lineRegex").and_then(|v| v.as_bool()).unwrap_or(false);

    // Explicit regex + phrase combination is meaningless: regex matches token
    // names in the inverted index, phrase matches a literal multi-char string
    // in raw file content. Pre-fix the conflict was silently resolved by
    // letting phrase win and dropping regex on the floor — the caller would
    // get phrase-mode results without any warning. Reject explicitly,
    // symmetric with the existing `lineRegex + phrase` mutex below.
    if use_regex && use_phrase {
        return Err(ToolCallResult::error(
            "regex=true and phrase=true are mutually exclusive. \
             Choose one: regex matches token names in the inverted index, \
             phrase matches a literal multi-character string in raw file content.".to_string(),
        ));
    }

    // Validate lineRegex compatibility:
    // - lineRegex implies regex=true (auto-promoted with a note: explicit error
    //   would be hostile to LLMs that forget the implication).
    // - lineRegex is mutually exclusive with phrase=true (different semantics).
    if use_line_regex {
        if use_phrase {
            return Err(ToolCallResult::error(
                "lineRegex is mutually exclusive with phrase. Use one or the other.".to_string(),
            ));
        }
        // Auto-enable regex when lineRegex is requested.
        use_regex = true;
    }

    // Default to substring=true so compound C# identifiers are always found.
    // Auto-disable when regex/phrase/lineRegex is used.
    let use_substring = if use_regex || use_phrase || use_line_regex {
        if args.get("substring").and_then(|v| v.as_bool()) == Some(true) {
            return Err(ToolCallResult::error(
                "substring is mutually exclusive with regex, phrase, and lineRegex".to_string(),
            ));
        }
        false
    } else {
        args.get("substring").and_then(|v| v.as_bool()).unwrap_or(true)
    };

    if terms.len() > 1 {
        let case_insensitive_terms = !use_regex;
        let mut seen_terms = HashSet::with_capacity(terms.len());
        terms.retain(|term| {
            let key = if case_insensitive_terms {
                term.to_lowercase()
            } else {
                term.clone()
            };
            seen_terms.insert(key)
        });
    }

    // GREP-007: bound user-supplied integers instead of `as usize` truncation.
    // Without these caps a hostile/buggy client can request `maxResults=10_000_000`
    // (response builder OOMs while serializing JSON) or `contextLines=1_000_000`
    // (every matched file's IO + memory blows up by 1 MLOC).
    fn parse_bounded_usize(args: &Value, key: &str, default: usize, max: usize) -> Result<usize, String> {
        match args.get(key).and_then(|v| v.as_u64()) {
            Some(v) => {
                let v_usize = usize::try_from(v)
                    .map_err(|_| format!("{key} must be 0..={} (got {v})", max))?;
                if v_usize > max {
                    return Err(format!("{key} must be 0..={} (got {v})", max));
                }
                Ok(v_usize)
            }
            None => Ok(default),
        }
    }
    let context_lines = match parse_bounded_usize(args, "contextLines", 0, 50) {
        Ok(n) => n,
        Err(e) => return Err(ToolCallResult::error(e)),
    };
    // Auto-enable showLines when contextLines > 0
    let show_lines = args.get("showLines").and_then(|v| v.as_bool()).unwrap_or(false)
        || context_lines > 0;
    let max_results = match parse_bounded_usize(args, "maxResults", 50, 10_000) {
        Ok(n) => n,
        Err(e) => return Err(ToolCallResult::error(e)),
    };
    let count_only = args.get("countOnly").and_then(|v| v.as_bool()).unwrap_or(false);
    let exclude_dir: Vec<String> = args.get("excludeDir")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    let exclude: Vec<String> = args.get("exclude")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();

    // Auto-balance is opt-out: defaults to true. Only fires for multi-term
    // substring-OR queries (see apply_auto_balance for full preconditions).
    let auto_balance = args.get("autoBalance").and_then(|v| v.as_bool()).unwrap_or(true);
    // When provided, overrides the derived `2 * second_max` cap. Bounded to
    // avoid OOM via the same pattern as maxResults / contextLines.
    let max_occurrences_per_term = match parse_bounded_usize(args, "maxOccurrencesPerTerm", 0, 10_000) {
        Ok(0) => None,
        Ok(n) => Some(n),
        Err(e) => return Err(ToolCallResult::error(e)),
    };

    // `filesOnly`/`invert` shape the OUTPUT, not the search. Read both up-front
    // so the scope-required check below sees the final `invert` value.
    // `invert=true` always implies `files_only=true` (the inverted listing has
    // no per-file line data to show); record the implication explicitly.
    let invert = args.get("invert").and_then(|v| v.as_bool()).unwrap_or(false);
    let files_only = args.get("filesOnly").and_then(|v| v.as_bool()).unwrap_or(false) || invert;

    // Strict scope-required for `invert=true`. Without an explicit scope
    // (`file=`, `dir=`, `ext=`, or auto-converted `exact_file_path`) the
    // inverted set is `index.files \ matched` — i.e. nearly the entire repo
    // for any narrow term, which is rarely the user's intent. Aligned with
    // the strictness of `parse_bounded_usize` and the regex/phrase mutex.
    if invert {
        let has_scope = !file_filter.is_empty()
            || dir_filter.is_some()
            || !ext_filter.is_empty()
            || exact_file_path.is_some();
        if !has_scope {
            return Err(ToolCallResult::error(
                "invert=true requires an explicit scope to avoid inverting against \
                 the entire indexed corpus. Add one of: file=[\"<substring>\"], \
                 dir=\"<path>\", or ext=[\"<extension>\"]. Example: \
                 invert=true terms=[\"TODO\"] ext=[\"rs\"] returns all .rs files \
                 without TODO.".to_string(),
            ));
        }
        // `invert=true` + `countOnly=true` is incoherent: count-only deliberately
        // omits the `files` array, so `apply_invert` would compute the complement
        // against an empty matched set and silently return the whole scoped
        // universe as "did not match". Reject up-front instead of producing
        // misleading output.
        if count_only {
            return Err(ToolCallResult::error(
                "invert=true and countOnly=true are mutually exclusive: countOnly \
                 omits the matched file list that invert needs to compute the \
                 complement. Drop one of them.".to_string(),
            ));
        }
    }

    // When `invert=true`, the inner forward search MUST run uncapped — every
    // built-in dispatcher truncates `results` to `max_results` BEFORE the
    // response is serialized, and `apply_invert` derives the matched set from
    // that already-truncated `files` array. With the default `maxResults=50`,
    // a scoped query producing >50 matches would have the hidden matches
    // mis-classified as non-matches and erroneously included in the inverted
    // listing. Save the user's intended cap into `invert_cap` and apply it to
    // the FINAL complement inside `apply_invert`; the inner pipeline sees
    // `max_results=0` (treated as unlimited by every builder).
    let invert_cap = if invert { max_results } else { 0 };
    let max_results = if invert { 0 } else { max_results };

    Ok(ParsedGrepArgs {
        terms,
        dir_filter,
        ext_filter,
        file_filter,
        exact_file_path,
        exact_file_path_canonical,
        mode_and,
        use_regex,
        use_phrase,
        use_substring,
        use_line_regex,
        context_lines,
        show_lines,
        max_results,
        count_only,
        exclude_dir,
        exclude,
        dir_auto_converted_note,
        auto_balance,
        max_occurrences_per_term,
        files_only,
        invert,
        invert_cap,
    })
}

/// Score files for normal (non-substring, non-phrase) token search.
/// Iterates over terms, looks up postings, computes TF-IDF, accumulates file scores.
fn score_normal_token_search(
    terms: &[String],
    index: &ContentIndex,
    params: &GrepSearchParams,
    scope: &ResolvedFileScope,
) -> (HashMap<u32, FileScoreEntry>, TokenSearchTelemetry) {
    let total_docs = index.files.len() as f64;
    let average_file_len = index.total_tokens as f64 / total_docs.max(1.0);
    let scoring_model = active_lexical_scoring_model();
    let mut file_scores: HashMap<u32, FileScoreEntry> = HashMap::new();
    let mut telemetry = TokenSearchTelemetry::default();
    let normalized_file_stem_term = (params.requested_mode == "token" && terms.len() == 1)
        .then(|| normalize_identifier_for_file_stem(&terms[0]));

    for term in terms {
        if let Some(postings) = index.index.get(term.as_str()) {
            telemetry.posting_lists_visited = telemetry.posting_lists_visited.saturating_add(1);
            let doc_freq = postings.len() as f64;
            if doc_freq == 0.0 { continue; }
            let tfidf_idf = (total_docs / doc_freq).ln();

            for posting in postings {
                telemetry.postings_checked = telemetry.postings_checked.saturating_add(1);
                if !scope.contains(posting.file_id) {
                    continue;
                }
                telemetry.postings_in_scope = telemetry.postings_in_scope.saturating_add(1);
                let file_path = match index.files.get(posting.file_id as usize) {
                    Some(p) => p,
                    None => continue,
                };

                let occurrences = posting.lines.len();
                let file_total = if (posting.file_id as usize) < index.file_token_counts.len() {
                    let count = index.file_token_counts[posting.file_id as usize] as f64;
                    if count == 0.0 { 1.0 } else { count }
                } else {
                    1.0
                };
                let tf_idf = score_lexical_term(
                    scoring_model,
                    occurrences,
                    total_docs,
                    doc_freq,
                    tfidf_idf,
                    file_total,
                    average_file_len,
                    file_path,
                    normalized_file_stem_term.as_deref(),
                );

                let entry = file_scores.entry(posting.file_id).or_insert(FileScoreEntry {
                    file_path: file_path.clone(),
                    lines: Vec::new(),
                    tf_idf: 0.0,
                    occurrences: 0,
                    terms_matched: 0,
                    per_term_occurrences: Vec::new(),
                });
                entry.tf_idf += tf_idf;
                entry.occurrences += occurrences;
                entry.lines.extend_from_slice(&posting.lines);
                entry.terms_matched += 1;
            }
        }
    }

    (file_scores, telemetry)
}

/// Build the final JSON response for grep results (normal and substring modes).
#[allow(clippy::too_many_arguments)]
fn build_grep_response(
    results: &[FileScoreEntry],
    execution_terms: &[String],
    reported_terms: &[String],
    regex_expansion: Option<&RegexExpansion>,
    total_files: usize,
    total_occurrences: usize,
    search_mode: &str,
    index: &ContentIndex,
    ctx: &HandlerContext,
    params: &GrepSearchParams,
) -> ToolCallResult {
    let search_elapsed = params.search_start.elapsed();

    if params.count_only {
        let terms_value = json!(reported_terms);
        let mut summary = build_grep_base_summary(
            total_files, total_occurrences, &terms_value, search_mode,
            index, search_elapsed, ctx, true, params.lock_wait_ms,
        );
        apply_dir_auto_converted_note(&mut summary, params);
        if let Some(expansion) = regex_expansion {
            summary["regexExpansion"] = expansion.to_json(true);
        }
        let result_status = build_grep_result_status(0, 0, total_files, total_occurrences, true);
        let execution = build_grep_execution(params, search_mode, None, false, Some(total_files), None);
        let output = finalize_grep_output(
            json!({ "summary": summary }),
            result_status,
            execution,
            &terms_value,
            params,
        );
        return ToolCallResult::success(json_to_string(&output));
    }

    let terms_lower: Vec<String> = execution_terms.iter()
        .map(|term| term.to_lowercase())
        .collect();
    let mut stale_line_files = 0usize;
    let files_json: Vec<Value> = results.iter().map(|r| {
        // The denominator is intentionally the strategy's execution universe. For
        // scopedFileTokens, recovering the global denominator would require the
        // global regex scan this strategy exists to avoid. Interpret it together
        // with regexExpansion.accountingScope; result and ranking semantics do not
        // depend on this accounting-only denominator.
        let mut file_obj = if params.files_only {
            json!({
                "path": r.file_path,
                "occurrences": r.occurrences,
            })
        } else {
            json!({
                "path": r.file_path,
                "score": (r.tf_idf * 10000.0).round() / 10000.0,
                "occurrences": r.occurrences,
                "termsMatched": format!("{}/{}", r.terms_matched, execution_terms.len()),
                "lines": r.lines,
            })
        };

        if params.show_lines && !params.files_only
            && let Ok((content, _lossy)) = read_file_lossy(std::path::Path::new(&r.file_path)) {
                // Index-staleness guard: verify posting lines against the
                // freshly-read content and drop any the file no longer
                // corroborates, so lineContent never shows a stale,
                // non-matching line.
                let (verified, stale) = partition_verified_lines(&content, &r.lines, &terms_lower);
                file_obj["lineContent"] = build_line_content_from_matches(&content, &verified, params.context_lines);
                // Keep the machine-readable `lines` consistent with the verified
                // lineContent so a consumer never acts on a stale line number.
                file_obj["lines"] = json!(verified);
                if stale > 0 {
                    file_obj["staleLineNumbers"] = json!(stale);
                    stale_line_files += 1;
                }
            }

        file_obj
    }).collect();

    let terms_value = json!(reported_terms);
    let mut summary = build_grep_base_summary(
        total_files, total_occurrences, &terms_value, search_mode,
        index, search_elapsed, ctx, true, params.lock_wait_ms,
    );
    apply_dir_auto_converted_note(&mut summary, params);
    if let Some(expansion) = regex_expansion {
        summary["regexExpansion"] = expansion.to_json(false);
    }
    if stale_line_files > 0 {
        summary["warnings"] = json!([stale_lines_warning(stale_line_files)]);
    }

    // XML structural context hint: if results contain XML files, suggest containsLine
    #[cfg(feature = "lang-xml")]
    {
        use crate::definitions::parser_xml::is_xml_extension;
        let has_xml = results.iter().any(|r| {
            std::path::Path::new(&r.file_path)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(is_xml_extension)
        });
        if has_xml {
            summary["xmlHint"] = json!(
                "XML matches found. Use xray_definitions file='<path>' containsLine=<N> includeBody=true for structural context (returns enclosing XML block with siblings)."
            );
        }
    }

    let returned_occurrences = results.iter().map(|result| result.occurrences).sum();
    let result_status = build_grep_result_status(
        results.len(),
        returned_occurrences,
        total_files,
        total_occurrences,
        false,
    );
    let execution = build_grep_execution(params, search_mode, None, false, Some(total_files), None);
    let output = finalize_grep_output(
        json!({
            "files": files_json,
            "summary": summary
        }),
        result_status,
        execution,
        &terms_value,
        params,
    );

    ToolCallResult::success(json_to_string(&output))
}

/// When grep returns 0 results and `ext` filter targets a non-indexed extension,
/// inject a hint explaining why no results were found.
/// Only fires when ext filter is explicitly set — avoids noise on generic searches.
///
/// Two independent hints can fire from this function (each into its own summary field):
///   1. `summary.hint` — generic non-indexed-extension explanation, suggests `read_file`.
///      Fires when ANY ext in the filter is not in `ctx.server_ext`.
///   2. `summary.xmlOnDemandHint` (cfg `lang-xml`) — XML-on-demand redirect, suggests
///      `xray_definitions file=[…] name=[…]`. Fires when ANY ext in the filter is in
///      the XML on-demand whitelist (`is_xml_extension`), regardless of whether the
///      extension is also content-indexed. Independent of hint #1: XML on-demand parses
///      one file at runtime via tree-sitter and does NOT depend on `--ext` at all (see
///      `parser_xml::is_xml_extension`). Without this hint, agents that hit `0 matches
///      with ext=["xml"]` typically fall back to PowerShell `Get-ChildItem + [xml]`
///      instead of `xray_definitions` on-demand.
#[derive(Debug)]
struct GrepScopeCoverage {
    matched_files: usize,
    indexed_files: usize,
    unindexed_files: usize,
    extensions: Vec<String>,
    extension_not_indexed: bool,
}

impl GrepScopeCoverage {
    fn primary_reason(&self) -> &'static str {
        if self.matched_files == 0 {
            "scope_not_found"
        } else if self.extension_not_indexed {
            "extension_not_indexed"
        } else {
            "file_not_indexed"
        }
    }
}

fn grep_has_explicit_scope(parsed: &ParsedGrepArgs) -> bool {
    !parsed.file_filter.is_empty()
        || parsed.exact_file_path.is_some()
        || !parsed.ext_filter.is_empty()
        || parsed.dir_filter.is_some()
}

fn grep_scope_path_key(path: &str) -> String {
    crate::path_identity_key(std::path::Path::new(path))
        .to_string_lossy()
        .into_owned()
}

fn read_grep_file_index(ctx: &HandlerContext) -> Result<std::sync::RwLockReadGuard<'_, Option<crate::FileIndex>>, String> {
    ctx.file_index.read()
        .map_err(|error| format!("Failed to read file index: {}", error))
}

fn collect_grep_scope_coverage(
    file_index: &crate::FileIndex,
    server_ext: &str,
    index: &ContentIndex,
    params: &GrepSearchParams,
    scope: &ResolvedFileScope,
) -> GrepScopeCoverage {
    let mut matched_paths = std::collections::BTreeMap::new();
    for entry in file_index.entries.iter().filter(|entry| !entry.is_dir) {
        if passes_file_filters_for_coverage(&entry.path, params) {
            matched_paths.insert(grep_scope_path_key(&entry.path), entry.path.clone());
        }
    }

    let mut indexed_paths = std::collections::BTreeSet::new();
    for file_id in scope.iter_ids() {
        let path = &index.files[file_id as usize];
        let key = grep_scope_path_key(path);
        indexed_paths.insert(key.clone());
        matched_paths.entry(key).or_insert_with(|| path.clone());
    }

    let unindexed_paths: Vec<&String> = matched_paths.iter()
        .filter_map(|(key, path)| (!indexed_paths.contains(key)).then_some(path))
        .collect();
    let extensions: std::collections::BTreeSet<String> = unindexed_paths.iter()
        .filter_map(|path| std::path::Path::new(path.as_str()).extension())
        .filter_map(|extension| extension.to_str())
        .map(|extension| extension.to_lowercase())
        .collect();
    let active_extensions: std::collections::BTreeSet<String> = server_ext
        .split(|character: char| character == ',' || character.is_whitespace())
        .filter(|extension| !extension.is_empty())
        .map(|extension| extension.to_lowercase())
        .collect();
    let extension_not_indexed = !extensions.is_empty()
        && extensions.iter().all(|extension| !active_extensions.contains(extension));

    GrepScopeCoverage {
        matched_files: matched_paths.len(),
        indexed_files: indexed_paths.len(),
        unindexed_files: unindexed_paths.len(),
        extensions: extensions.into_iter().collect(),
        extension_not_indexed,
    }
}

// Keep one scope, rather than one bitmap for every extension or filter combination.
const GREP_EXTENSION_SCOPE_MAX_BYTES: usize = 1024 * 1024;

pub(crate) struct ExtensionScope {
    content_generation: u64,
    file_index_generation: u64,
    extensions: Vec<String>,
    scope: ResolvedFileScope,
    coverage: GrepScopeCoverage,
}

fn can_reuse_extension_scope(params: &GrepSearchParams, explicit_dir: bool) -> bool {
    params.requested_mode == "token"
        && !explicit_dir
        && params.exact_file_path.is_none()
        && params.file_filter.is_empty()
        && params.exclude_patterns.is_empty()
        && params.exclude_lower.is_empty()
        && (1..=8).contains(&params.ext_filter.len())
        && params.ext_filter.iter().all(|ext| {
            !ext.is_empty() && ext.len() <= 32 && ext.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

fn resolve_extension_scope(
    ctx: &HandlerContext,
    index: &ContentIndex,
    params: &GrepSearchParams,
) -> Result<(Arc<ExtensionScope>, Option<Duration>), String> {
    let started = Instant::now();
    let file_index = read_grep_file_index(ctx)?;
    let files = file_index.as_ref()
        .ok_or_else(|| "File index not available after build".to_string())?;
    let file_index_generation = ctx.file_index_generation.load(Ordering::Relaxed);
    let content_generation = index.publication_generation;

    {
        let cached = ctx.grep_extension_scope.lock()
            .map_err(|error| format!("Failed to read grep extension scope cache: {}", error))?;
        if let Some(entry) = cached.as_ref()
            && entry.content_generation == content_generation
            && entry.file_index_generation == file_index_generation
            && entry.extensions == params.ext_filter
        {
            return Ok((Arc::clone(entry), Some(started.elapsed())));
        }
    }

    let scope = resolve_grep_file_scope(index, params);
    let coverage = collect_grep_scope_coverage(files, &ctx.server_ext, index, params, &scope);
    let entry = Arc::new(ExtensionScope {
        content_generation,
        file_index_generation,
        extensions: params.ext_filter.to_vec(),
        scope,
        coverage,
    });
    // Both index guards are still held, so another publication cannot overtake this fill.
    let mut cached = ctx.grep_extension_scope.lock()
        .map_err(|error| format!("Failed to write grep extension scope cache: {}", error))?;
    *cached = (entry.scope.allocated_bytes() <= GREP_EXTENSION_SCOPE_MAX_BYTES)
        .then(|| Arc::clone(&entry));
    Ok((entry, None))
}

fn apply_grep_scope_telemetry(
    result: &mut ToolCallResult,
    scope: &ResolvedFileScope,
    include_metrics: bool,
    cache_lookup_duration: Option<Duration>,
) {
    let Some(text) = result.content.first_mut().map(|content| &mut content.text) else {
        return;
    };
    let Ok(mut output) = serde_json::from_str::<Value>(text) else {
        return;
    };

    let line_regex_compat = output.get("summary")
        .and_then(|summary| summary.get("lineRegexScan"))
        .map(|scan| {
            (
                scan.get("filesConsidered").cloned(),
                scan.get("scheduledFiles").cloned(),
            )
        });

    if let Some(summary) = output.get_mut("summary").and_then(Value::as_object_mut) {
        let mut scope_summary = json!({
            "requested": !scope.is_all(),
            "strategy": scope.strategy().as_str(),
            "indexFiles": scope.total_files(),
            "matchedFiles": scope.len(),
        });
        if include_metrics {
            let duration = cache_lookup_duration.unwrap_or_else(|| scope.resolution_duration());
            scope_summary["resolutionMs"] = json!(duration.as_secs_f64() * 1000.0);
            if cache_lookup_duration.is_some() {
                scope_summary["cacheHit"] = json!(true);
            }
        }
        summary.insert("scope".to_string(), scope_summary);
    }
    if !include_metrics {
        strip_grep_metrics(&mut output);
    }

    if let Some((Some(files_considered), Some(scheduled_files))) = line_regex_compat
        && let Some(execution) = output.get_mut("execution").and_then(Value::as_object_mut)
    {
        execution.insert("filesScanned".to_string(), scheduled_files);
        execution.insert("filesConsidered".to_string(), files_considered);
    }

    *text = json_to_string(&output);
}

fn apply_grep_scope_coverage(
    result: &mut ToolCallResult,
    coverage: Option<&GrepScopeCoverage>,
) {
    let Some(coverage) = coverage else { return; };
    if result.is_error { return; }
    let Some(content) = result.content.first_mut() else { return; };
    let Ok(mut output) = serde_json::from_str::<Value>(&content.text) else { return; };

    output["coverage"] = json!({
        "matchedFiles": coverage.matched_files,
        "indexedFiles": coverage.indexed_files,
        "unindexedFiles": coverage.unindexed_files,
        "extensions": coverage.extensions,
    });

    if coverage.matched_files > 0 && coverage.unindexed_files == 0 {
        content.text = json_to_string(&output);
        return;
    }

    let primary_reason = coverage.primary_reason();
    let (status_name, warning) = if coverage.matched_files == 0 {
        ("scope_not_found", "No workspace file matched the explicit grep scope.".to_string())
    } else if coverage.indexed_files == 0 {
        ("unindexed_scope", format!(
            "The file-list reports {} scoped file(s) outside the content index.",
            coverage.unindexed_files,
        ))
    } else {
        ("partial", format!(
            "Searched {} indexed file(s); the file-list reports {} additional matching file(s) outside the content index.",
            coverage.indexed_files,
            coverage.unindexed_files,
        ))
    };

    if let Some(status) = output.get_mut("resultStatus").and_then(Value::as_object_mut) {
        status.insert("status".to_string(), json!(status_name));
        status.insert("complete".to_string(), json!(false));
        status.insert("safeForExactSemantics".to_string(), json!(false));
        status.insert("safeForExhaustiveClaims".to_string(), json!(false));
        status.insert("totalKnown".to_string(), json!(false));
        if coverage.unindexed_files > 0 {
            status.insert("accountingScope".to_string(), json!("indexed_only"));
            status.insert("unknownFiles".to_string(), json!(coverage.unindexed_files));
        }
        let mut reasons: Vec<String> = if status_name == "partial" {
            status.get("reasons").and_then(Value::as_array)
                .into_iter().flatten()
                .filter_map(Value::as_str)
                .filter(|reason| *reason != "no_matches")
                .map(str::to_string)
                .collect()
        } else {
            Vec::new()
        };
        if status_name == "partial" && !reasons.iter().any(|reason| reason == "partial_index_coverage") {
            reasons.push("partial_index_coverage".to_string());
        }
        if !reasons.iter().any(|reason| reason == primary_reason) {
            reasons.push(primary_reason.to_string());
        }
        status.insert("reasons".to_string(), json!(reasons));
    }

    output["coverageWarning"] = json!({
        "reason": primary_reason,
        "message": warning,
    });
    if let Some(summary) = output.get_mut("summary").and_then(Value::as_object_mut) {
        let xml_hint = summary.remove("xmlOnDemandHint").and_then(|value| value.as_str().map(str::to_string));
        summary.remove("hint");
        let next_step = xml_hint.unwrap_or_else(|| {
            if coverage.matched_files == 0 {
                "Use xray_fast to verify the requested path or file filter.".to_string()
            } else if coverage.matched_files == 1 {
                "Use read_file for the requested file because it is outside the content index.".to_string()
            } else if coverage.extension_not_indexed {
                format!(
                    "Restart Xray with '{}' included in --ext to search the omitted files.",
                    coverage.extensions.join(","),
                )
            } else {
                "Use read_file for the omitted files because they are outside the content index.".to_string()
            }
        });
        summary.insert("nextStepHint".to_string(), json!(next_step));
    }
    content.text = json_to_string(&output);
}


fn inject_grep_ext_hint(
    result: &mut ToolCallResult,
    ext_filter: &[String],
    ctx: &HandlerContext,
) {
    // Only hint when ext filter is explicitly set
    if ext_filter.is_empty() {
        return;
    }

    let text = match result.content.first() {
        Some(c) => &c.text,
        None => return,
    };

    let mut output: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return,
    };

    // Check if totalFiles == 0
    let total_files = output.pointer("/summary/totalFiles")
        .and_then(|v| v.as_u64()).unwrap_or(1); // default to 1 = no hint
    if total_files > 0 { return; }

    // Parse server extensions
    let server_exts: Vec<&str> = ctx.server_ext
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .collect();

    // Find non-indexed extensions in the filter
    let non_indexed: Vec<&str> = ext_filter.iter()
        .map(|s| s.as_str())
        .filter(|e| !e.is_empty() && !server_exts.iter().any(|s| s.eq_ignore_ascii_case(e)))
        .collect();

    let mut summary_changed = false;

    // Hint #1: generic non-indexed-extension explanation
    if !non_indexed.is_empty() {
        let hint = format!(
            "Extension(s) '{}' not in content index (indexed: {}). \
             Use read_file for these file types.",
            non_indexed.join(", "),
            ctx.server_ext,
        );
        if let Some(summary) = output.get_mut("summary").and_then(|v| v.as_object_mut()) {
            summary.insert("hint".to_string(), json!(hint));
            summary_changed = true;
        }
    }

    // Hint #2: XML on-demand redirect (independent of hint #1).
    // Fires when any filter ext is XML-shaped — the on-demand path parses one file
    // at runtime and does NOT depend on `--ext`, so the redirect is valid even when
    // the extension is genuinely missing from the content index.
    #[cfg(feature = "lang-xml")]
    {
        use crate::definitions::parser_xml::is_xml_extension;
        let xml_shaped: Vec<&str> = ext_filter.iter()
            .map(|s| s.as_str())
            .filter(|e| !e.is_empty() && is_xml_extension(e))
            .collect();
        if !xml_shaped.is_empty()
            && let Some(summary) = output.get_mut("summary").and_then(|v| v.as_object_mut()) {
            let xml_hint = format!(
                "0 matches with ext=[{}] in content index. XML on-demand parsing works for \
                 .xml/.config/.csproj/.vbproj/.fsproj/.vcxproj/.props/.targets/.nuspec/\
                 .vsixmanifest/.manifestxml/.appxmanifest/.resx regardless of --ext. \
                 For XML element values, prefer xray_definitions file=[\"<path>\"] \
                 name=[\"<element>\"] includeBody=true — discover paths via \
                 xray_fast pattern=[\"*.<ext>\"]. Note: xray_grep ext=[\"xml\"] does NOT \
                 match .manifestxml/.csproj/.props (different ext tokens) — list each \
                 ext explicitly OR use xray_definitions on-demand.",
                xml_shaped.iter()
                    .map(|e| format!("\"{}\"", e))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            summary.insert("xmlOnDemandHint".to_string(), json!(xml_hint));
            summary_changed = true;
        }
    }

    if summary_changed {
        result.content[0].text = json_to_string(&output);
    }
}


#[cfg(test)]
fn token_regex_strategy_override(args: &Value) -> TokenRegexStrategyOverride {
    match args.get("__testTokenRegexStrategy").and_then(Value::as_str) {
        Some("global") => TokenRegexStrategyOverride::ForceGlobal,
        Some("scoped") => TokenRegexStrategyOverride::ForceScoped,
        _ => TokenRegexStrategyOverride::Auto,
    }
}

#[cfg(not(test))]
fn token_regex_strategy_override(args: &Value) -> TokenRegexStrategyOverride {
    let _ = args;
    TokenRegexStrategyOverride::Auto
}


pub(crate) fn handle_xray_grep(ctx: &HandlerContext, args: &Value) -> ToolCallResult {
    let mut result = search_grep(ctx, args);
    if !result.is_error && super::arg_validation::check_unknown_args("xray_grep", args).is_none()
        && let Some(content) = result.content.first_mut()
        && let Ok(mut output) = serde_json::from_str::<Value>(&content.text)
    {
        add_grep_next_queries(&mut output, args);
        content.text = json_to_string(&output);
    }
    result
}

fn should_bypass_trigram_for_scope(scope: &ResolvedFileScope, terms: &[String]) -> bool {
    // A fallback scans the global dictionary once per substring term. Favor it
    // only for highly selective requests with few scans; keep wide and heavily
    // batched requests on the path that amortizes the rebuild across queries.
    let substring_terms = terms.iter().filter(|term| !has_non_token_chars(term)).count();
    scope.is_empty() || (scope.len() <= scope.total_files() / 16 && substring_terms <= 4)
}

fn search_grep(ctx: &HandlerContext, args: &Value) -> ToolCallResult {
    let parsed = match parse_grep_args(args, &ctx.server_dir()) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let page_request = match super::utils::parse_page_request(ctx, "xray_grep", args) {
        Ok(request) => request,
        Err(error) => return ToolCallResult::error(error),
    };
    if parsed.count_only && page_request.requested {
        return ToolCallResult::error(
            "offset and continuationToken cannot be combined with countOnly".to_string(),
        );
    }

    let search_start = Instant::now();

    // Log entry for dispatch-level timing correlation
    info!(mode = if parsed.use_phrase { "phrase" } else if parsed.use_substring { "substring" }
        else if parsed.use_line_regex { "lineRegex" } else { "token" },
        terms_count = parsed.terms.len(),
        "[grep-trace] handle_xray_grep entered");

    // Skip trigram rebuild when ALL terms contain non-token chars (spaces,
    // punctuation) — substring search will return 0 results and auto-switch
    // to phrase, which doesn't use trigrams. Avoids a ~40s full trigram
    // rebuild on large repos after xray_edit sets trigram_dirty=true.
    let will_auto_switch_to_phrase = parsed.use_substring
        && parsed.terms.iter().all(|t| has_non_token_chars(t));
    // Also skip trigram rebuild when scope is already narrow (file= or
    // exact_file_path set) — the literal prefilter would just confirm what
    // the file filter already guarantees. Rebuilding 3.8M-token trigrams
    // for a 2-file scope is pure waste (~40-70s on large repos).
    let scope_already_narrow = !parsed.file_filter.is_empty()
        || parsed.exact_file_path.is_some();
    let coverage_requested = grep_has_explicit_scope(&parsed) || args.get("dir").is_some();
    if coverage_requested
        && let Err(error) = super::utils::ensure_workspace_file_index(ctx)
    {
        return ToolCallResult::error(error);
    }
    let trigram_skipped = will_auto_switch_to_phrase || scope_already_narrow;
    // For substring queries with extension/directory filters, the content
    // snapshot (not coverage from the file-list index) decides selectivity.
    let consider_scoped_bypass = parsed.use_substring
        && !trigram_skipped
        && (!parsed.ext_filter.is_empty() || parsed.dir_filter.is_some());
    let mut trigram_timing = if (parsed.use_substring || parsed.use_line_regex)
        && !trigram_skipped
        && !consider_scoped_bypass
    {
        // lineRegex shares the substring branch's trigram dependency: AC-4
        // adds a literal-trigram prefilter (`compute_literal_prefilter`) that
        // reads `index.trigram` while the caller already holds a read lock
        // below — so the trigram index must be made clean *before* that read
        // lock is acquired (rebuilding from inside the read lock would need a
        // write lock and deadlock).
        Some(ensure_trigram_index(ctx))
    } else {
        None
    };

    let exclude_patterns = super::utils::ExcludePatterns::from_dirs(&parsed.exclude_dir);
    let exclude_lower: Vec<String> = parsed.exclude.iter()
        .map(|s| utils::normalize_path_sep(s).to_lowercase())
        .collect();
    let requested_mode = grep_requested_mode(&parsed);

    let mut grep_params = GrepSearchParams {
        ext_filter: &parsed.ext_filter,
        show_lines: parsed.show_lines,
        context_lines: parsed.context_lines,
        max_results: parsed.max_results,
        page_request: page_request.clone(),
        mode_and: parsed.mode_and,
        count_only: parsed.count_only,
        search_start,
        dir_filter: &parsed.dir_filter,
        file_filter: &parsed.file_filter,
        exact_file_path: &parsed.exact_file_path,
        exact_file_path_canonical: &parsed.exact_file_path_canonical,
        exclude_patterns,
        exclude_lower,
        dir_auto_converted_note: parsed.dir_auto_converted_note.clone(),
        auto_balance: parsed.auto_balance,
        max_occurrences_per_term: parsed.max_occurrences_per_term,
        lock_wait_ms: 0.0,
        trigram_stale: false,
        requested_mode,
        files_only: parsed.files_only,
        invert_cap: parsed.invert_cap,
        invert: parsed.invert,
    };
    let acquire_snapshot = |lock_wait_ms: &mut f64| {
        let start = Instant::now();
        let result = ctx.index.read().map_err(|error| {
            ToolCallResult::error(format!("Failed to acquire index lock: {}", error))
        });
        *lock_wait_ms += start.elapsed().as_secs_f64() * 1000.0;
        result
    };
    let mut index = match acquire_snapshot(&mut grep_params.lock_wait_ms) {
        Ok(index) => index,
        Err(error) => return error,
    };
    let extension_scope = if can_reuse_extension_scope(&grep_params, args.get("dir").is_some()) {
        match resolve_extension_scope(ctx, &index, &grep_params) {
            Ok(entry) => Some(entry),
            Err(error) => return ToolCallResult::error(error),
        }
    } else {
        None
    };
    let mut uncached_scope;
    let file_scope = if let Some((entry, _)) = &extension_scope {
        &entry.scope
    } else {
        uncached_scope = resolve_grep_file_scope(&index, &grep_params);
        if consider_scoped_bypass {
            if !index.trigram_dirty && !ctx.trigram_build_gate.is_building() {
                // Preserve timing fields for trigram-backed requests.
                trigram_timing = Some(TrigramEnsureOutcome::default());
            } else if !should_bypass_trigram_for_scope(&uncached_scope, &parsed.terms) {
                // Never wait for the rebuild while holding its read lock.
                drop(index);
                trigram_timing = Some(ensure_trigram_index(ctx));
                index = match acquire_snapshot(&mut grep_params.lock_wait_ms) {
                    Ok(index) => index,
                    Err(error) => return error,
                };
                uncached_scope = resolve_grep_file_scope(&index, &grep_params);
            }
        }
        &uncached_scope
    };
    if grep_params.lock_wait_ms > 100.0 {
        info!(lock_wait_ms = format_args!("{:.1}", grep_params.lock_wait_ms),
            "[grep-trace] slow read-lock acquisition on content index");
    }
    // Mutations may race both the offline build and acquisition of this snapshot.
    grep_params.trigram_stale = index.trigram_dirty
        || ((trigram_skipped || consider_scoped_bypass) && ctx.trigram_build_gate.is_building());
    if grep_params.trigram_stale && !will_auto_switch_to_phrase {
        info!(
            scoped_files = file_scope.len(),
            "[grep-trace] using current token dictionary instead of stale trigrams"
        );
    }
    let uncached_coverage;
    let scope_coverage = if let Some((entry, _)) = &extension_scope {
        Some(&entry.coverage)
    } else if coverage_requested {
        let guard = match read_grep_file_index(ctx) {
            Ok(guard) => guard,
            Err(error) => return ToolCallResult::error(error),
        };
        let Some(files) = guard.as_ref() else {
            return ToolCallResult::error("File index not available after build".to_string());
        };
        uncached_coverage = collect_grep_scope_coverage(files, &ctx.server_ext, &index, &grep_params, file_scope);
        Some(&uncached_coverage)
    } else {
        None
    };

    // --- Substring search mode
    if parsed.use_substring {
        let mut result = handle_substring_search(
            ctx,
            &index,
            &parsed.terms,
            &grep_params,
            file_scope,
        );
        inject_grep_ext_hint(&mut result, &parsed.ext_filter, ctx);
        if parsed.invert {
            result = apply_invert(result, &index, &grep_params, file_scope);
        }
        apply_grep_scope_telemetry(&mut result, file_scope, ctx.metrics, None);
        apply_grep_scope_coverage(&mut result, scope_coverage);
        attach_trigram_query_timing(
            &mut result,
            search_start.elapsed(),
            trigram_timing,
            ctx.metrics,
        );
        return result;
    }

    // --- Phrase search mode
    if parsed.use_phrase {
        // Each `terms` entry is one phrase, taken verbatim (no comma-split).
        let phrases: Vec<String> = parsed.terms.clone();
        if phrases.is_empty() {
            return ToolCallResult::error("No search terms provided".to_string());
        }
        let mut result = handle_multi_phrase_search(
            ctx,
            &index,
            &phrases,
            &grep_params,
            file_scope,
        );
        inject_grep_ext_hint(&mut result, &parsed.ext_filter, ctx);
        if parsed.invert {
            result = apply_invert(result, &index, &grep_params, file_scope);
        }
        apply_grep_scope_telemetry(&mut result, file_scope, ctx.metrics, None);
        apply_grep_scope_coverage(&mut result, scope_coverage);
        return result;
    }

    // --- Line-based regex mode (supports `^`, `$`, whitespace, non-token chars)
    if parsed.use_line_regex {
        // Each `terms` entry is one regex pattern, taken verbatim. Literal
        // `,` inside an entry is preserved (e.g. CSV-shape regex
        // `^[^,]+,[^,]+$`, log prefix `^ERROR,WARN:`).
        let patterns: Vec<String> = parsed.terms.clone();
        let mut result = handle_line_regex_search(
            ctx,
            &index,
            patterns,
            &grep_params,
            file_scope,
        );
        inject_grep_ext_hint(&mut result, &parsed.ext_filter, ctx);
        if parsed.invert {
            result = apply_invert(result, &index, &grep_params, file_scope);
        }
        apply_grep_scope_telemetry(&mut result, file_scope, ctx.metrics, None);
        apply_grep_scope_coverage(&mut result, scope_coverage);
        attach_trigram_query_timing(
            &mut result,
            search_start.elapsed(),
            trigram_timing,
            ctx.metrics,
        );
        return result;
    }

    // --- Normal token search
    // Regex syntax is case-sensitive even when matching is case-insensitive.
    // Ordinary terms use the tokenizer's lowercase representation.
    let raw_terms: Vec<String> = parsed.terms.iter()
        .map(|s| if parsed.use_regex { s.clone() } else { s.to_lowercase() })
        .filter(|s| !s.is_empty())
        .collect();

    if raw_terms.is_empty() {
        return ToolCallResult::error("No search terms provided".to_string());
    }

    let mut regex_expansion = if parsed.use_regex {
        let compiled = match compile_token_regex_patterns(&raw_terms) {
            Ok(compiled) => compiled,
            Err(error) => return ToolCallResult::error(error.to_string()),
        };
        Some(expand_compiled_token_regex_for_scope(
            &compiled,
            &index,
            file_scope,
            token_regex_strategy_override(args),
        ))
    } else {
        None
    };
    let search_mode = if parsed.use_regex { "regex" } else if parsed.mode_and { "and" } else { "or" };
    let term_count_for_all = raw_terms.len();

    let execution_terms = regex_expansion.as_ref()
        .map(|expansion| expansion.expanded_tokens.as_slice())
        .unwrap_or(raw_terms.as_slice());
    let skip_token_scoring = regex_expansion.is_some() && file_scope.is_empty();
    let posting_score_started = Instant::now();
    let (file_scores, token_search_telemetry) = if skip_token_scoring {
        (HashMap::new(), TokenSearchTelemetry::default())
    } else {
        score_normal_token_search(execution_terms, &index, &grep_params, file_scope)
    };
    let posting_score_duration = if skip_token_scoring {
        Duration::ZERO
    } else {
        posting_score_started.elapsed()
    };
    if let Some(expansion) = regex_expansion.as_mut() {
        expansion.posting_telemetry = token_search_telemetry;
        expansion.set_posting_score_duration(posting_score_duration);
    }

    let (mut results, total_files, total_occurrences) =
        finalize_grep_results(file_scores, parsed.mode_and, term_count_for_all);

    let page = if parsed.count_only || parsed.invert {
        None
    } else {
        match paginate_grep_results(&mut results, &page_request, parsed.max_results) {
            Ok(page) => Some(page),
            Err(error) => return error,
        }
    };

    let execution_terms = regex_expansion.as_ref()
        .map(|expansion| expansion.expanded_tokens.as_slice())
        .unwrap_or(raw_terms.as_slice());
    let reported_terms = if parsed.use_regex {
        parsed.terms.as_slice()
    } else {
        raw_terms.as_slice()
    };
    let mut result = build_grep_response(
        &results,
        execution_terms,
        reported_terms,
        regex_expansion.as_ref(),
        total_files,
        total_occurrences,
        search_mode,
        &index,
        ctx,
        &grep_params,
    );
    if let Some(page) = page.as_ref() {
        result = attach_grep_page(result, page, &page_request);
    }

    // Explain regex constructs whose meaning differs between token and line search.
    // Token regex has no whitespace; anchors apply to each indexed token.
    let pattern_has_spaces = parsed.terms.iter().any(|t| t.contains(' '));
    let pattern_has_anchors = parsed.terms.iter().any(|t| t.contains('^') || t.contains('$'));
    if parsed.use_regex && (pattern_has_spaces || pattern_has_anchors)
        && let Some(text) = result.content.first_mut().map(|c| &mut c.text)
            && let Ok(mut output) = serde_json::from_str::<serde_json::Value>(text) {
                if let Some(summary) = output.get_mut("summary") {
                    let note = match (pattern_has_spaces, pattern_has_anchors) {
                        (true, true) => "Token regex matches individual alphanumeric+underscore tokens and cannot match whitespace between them. `^` and `$` apply to each indexed token, not source lines. Use lineRegex=true for source-line anchors and whitespace.",
                        (true, false) => "Token regex matches individual alphanumeric+underscore tokens and cannot match whitespace between them. Use lineRegex=true for source-line regex matching, or phrase=true for a literal multi-word search.",
                        (false, true) => "`^` and `$` apply to each indexed token, not source lines. Use lineRegex=true when anchors must refer to source-line boundaries.",
                        _ => unreachable!(),
                    };
                    summary["searchModeNote"] = serde_json::Value::String(note.to_string());
                }
                *text = json_to_string(&output);
            }

    inject_grep_ext_hint(&mut result, &parsed.ext_filter, ctx);

    if parsed.invert {
        result = apply_invert(result, &index, &grep_params, file_scope);
    }
    let cache_lookup_duration = extension_scope.as_ref().and_then(|(_, duration)| *duration);
    apply_grep_scope_telemetry(&mut result, file_scope, ctx.metrics, cache_lookup_duration);
    apply_grep_scope_coverage(&mut result, scope_coverage);
    result
}

/// Check if a search term contains characters that the tokenizer strips.
/// The tokenizer (`tokenize()`) splits on `!c.is_alphanumeric() && c != '_'`,
/// so any character that is not alphanumeric and not `_` is a separator.
/// If a term contains such characters (e.g., `#[cfg(test)]`, `<summary>`,
/// `@Attribute`), substring search will never find it because no indexed
/// token contains those characters.
fn has_non_token_chars(term: &str) -> bool {
    term.chars().any(|c| !c.is_alphanumeric() && c != '_')
}

/// Auto-switch to phrase mode when substring terms contain characters that
/// the tokenizer strips (spaces, punctuation, brackets, etc.).
///
/// Substring search operates on individual indexed tokens, which only contain
/// alphanumeric characters and underscores. Queries like `#[cfg(test)]` or
/// `CREATE PROCEDURE` would always return 0 results in substring mode because
/// no token contains `#`, `[`, `(`, `)`, `]`, or spaces.
///
/// Phrase search with punctuation does raw substring matching on file content,
/// which correctly handles these patterns.
///
/// Returns `Some(result)` if auto-switched, `None` if normal processing should continue.
fn auto_switch_to_phrase_if_needed(
    ctx: &HandlerContext,
    index: &ContentIndex,
    terms: &[String],
    raw_terms: &[String],
    params: &GrepSearchParams,
    scope: &ResolvedFileScope,
) -> Option<ToolCallResult> {
    let has_spaces = raw_terms.iter().any(|t| t.contains(' '));
    let has_punctuation = raw_terms.iter().any(|t| has_non_token_chars(t));

    if !has_spaces && !has_punctuation {
        return None;
    }

    let reason = if has_spaces && has_punctuation {
        "Terms contain spaces and non-token characters (punctuation/brackets)"
    } else if has_spaces {
        "Terms contain spaces"
    } else {
        "Terms contain non-token characters (punctuation/brackets) that the tokenizer strips"
    };

    debug!("[substring-trace] {} — auto-switching to phrase mode", reason);
    // Each `terms` entry is one phrase, taken verbatim (literal-comma-safe).
    let phrases: Vec<String> = terms.to_vec();
    let mut result = handle_multi_phrase_search(ctx, index, &phrases, params, scope);
    // Inject a note explaining the auto-switch
    if let Some(text) = result.content.first_mut().map(|c| &mut c.text)
        && let Ok(mut output) = serde_json::from_str::<serde_json::Value>(text) {
            if let Some(summary) = output.get_mut("summary") {
                let note = if has_punctuation {
                    // Surface the actual offending characters from raw_terms so
                    // the hint is context-specific instead of always pointing at
                    // .NET-namespace examples. Alphanumerics and underscores are
                    // kept by tokenize(); spaces are reported via the has_spaces
                    // channel, so we exclude both here. BTreeSet gives stable,
                    // deterministic ordering for tests and human readers.
                    let offenders: std::collections::BTreeSet<char> = raw_terms
                        .iter()
                        .flat_map(|t| t.chars())
                        .filter(|c| !c.is_alphanumeric() && *c != '_' && *c != ' ')
                        .collect();
                    let chars: String = offenders.iter().collect();
                    format!(
                        "{} ({}) — auto-switched to phrase search (~100x slower). \
                         Tip: drop the punctuation for a fast substring match, \
                         or pass lineRegex=true to match the literal pattern on raw lines.",
                        reason, chars
                    )
                } else {
                    format!("{} — auto-switched to phrase search \
                     (substring mode operates on individual tokens which only contain \
                     alphanumeric characters and underscores)", reason)
                };
                append_search_mode_note(summary, note);
            }
            *text = json_to_string(&output);
        }
    Some(result)
}

#[derive(Default)]
struct CountOnlyFileEntry {
    occurrences: usize,
    terms_matched: usize,
    last_term_idx: Option<usize>,
}

struct CountOnlyCounts<'a> {
    files: &'a mut HashMap<u32, CountOnlyFileEntry>,
    per_term_occurrences: &'a mut [usize],
}

// Keep filtering and token-recording semantics aligned with `score_token_postings`.
fn aggregate_count_only_postings(
    matched_tokens: &[&str],
    term_idx: usize,
    index: &ContentIndex,
    scope: &ResolvedFileScope,
    record_matched_tokens: bool,
    tokens_with_hits: &mut HashSet<String>,
    counts: CountOnlyCounts<'_>,
) -> usize {
    let mut postings_checked = 0usize;

    for &token in matched_tokens {
        if let Some(postings) = index.index.get(token) {
            let mut token_recorded = false;
            for posting in postings {
                postings_checked += 1;
                if !scope.contains(posting.file_id)
                    || index.files.get(posting.file_id as usize).is_none()
                {
                    continue;
                }
                if record_matched_tokens && !token_recorded {
                    tokens_with_hits.insert(token.to_string());
                    token_recorded = true;
                }

                let occurrences = posting.lines.len();
                if let Some(term_occurrences) =
                    counts.per_term_occurrences.get_mut(term_idx)
                {
                    *term_occurrences += occurrences;
                }
                let entry = counts.files.entry(posting.file_id).or_default();
                entry.occurrences += occurrences;
                if entry.last_term_idx != Some(term_idx) {
                    entry.terms_matched += 1;
                    entry.last_term_idx = Some(term_idx);
                }
            }
        }
    }

    postings_checked
}

fn count_only_auto_balance(
    file_counts: &HashMap<u32, CountOnlyFileEntry>,
    per_term_occurrences: &[usize],
    raw_terms: &[String],
    user_cap: Option<usize>,
) -> Option<AutoBalanceInfo> {
    let plan = plan_auto_balance(per_term_occurrences, raw_terms, user_cap)?;
    let dominant_only_files = file_counts
        .values()
        .filter(|entry| {
            entry.terms_matched == 1 && entry.last_term_idx == Some(plan.dominant_idx)
        })
        .count();
    let dropped = dominant_only_files.saturating_sub(plan.cap);
    if dropped == 0 {
        return None;
    }

    Some(plan.into_info(dropped))
}


/// Score matched tokens against the main inverted index for a single term.
/// Applies file filters, computes TF-IDF, and accumulates into shared structures.
#[allow(clippy::too_many_arguments)]
fn score_token_postings(
    matched_tokens: &[&str],
    term_idx: usize,
    index: &ContentIndex,
    scope: &ResolvedFileScope,
    total_docs: f64,
    record_matched_tokens: bool,
    tokens_with_hits: &mut HashSet<String>,
    file_scores: &mut HashMap<u32, FileScoreEntry>,
) -> usize {
    let lookup_start = Instant::now();
    let average_file_len = index.total_tokens as f64 / total_docs.max(1.0);
    let scoring_model = active_lexical_scoring_model();
    let mut term_postings_checked: usize = 0;
    let mut term_files_passed: usize = 0;

    for &token in matched_tokens {
        if let Some(postings) = index.index.get(token) {
            let doc_freq = postings.len() as f64;
            let tfidf_idf = (total_docs / doc_freq).ln();
            let mut token_recorded = false;

            for posting in postings {
                term_postings_checked += 1;
                if !scope.contains(posting.file_id) {
                    continue;
                }
                let file_path = match index.files.get(posting.file_id as usize) {
                    Some(p) => p,
                    None => continue,
                };

                term_files_passed += 1;
                if record_matched_tokens && !token_recorded {
                    tokens_with_hits.insert(token.to_string());
                    token_recorded = true;
                }

                let occurrences = posting.lines.len();
                let file_total = if (posting.file_id as usize) < index.file_token_counts.len() {
                    let count = index.file_token_counts[posting.file_id as usize] as f64;
                    if count == 0.0 { 1.0 } else { count }
                } else {
                    1.0
                };
                let tf_idf = score_lexical_term(
                    scoring_model,
                    occurrences,
                    total_docs,
                    doc_freq,
                    tfidf_idf,
                    file_total,
                    average_file_len,
                    file_path,
                    None,
                );

                let entry = file_scores.entry(posting.file_id).or_insert(FileScoreEntry {
                    file_path: file_path.clone(),
                    lines: Vec::new(),
                    tf_idf: 0.0,
                    occurrences: 0,
                    terms_matched: 0,
                    per_term_occurrences: Vec::new(),
                });
                entry.tf_idf += tf_idf;
                entry.occurrences += occurrences;
                entry.lines.extend_from_slice(&posting.lines);
                if entry.per_term_occurrences.len() <= term_idx {
                    entry.per_term_occurrences.resize(term_idx + 1, 0);
                    entry.terms_matched += 1;
                }
                entry.per_term_occurrences[term_idx] += occurrences;
            }
        }
    }

    debug!("[substring-trace] Main index lookup: {} tokens, {} postings checked, {} files passed in {:.3}ms",
        matched_tokens.len(), term_postings_checked, term_files_passed,
        lookup_start.elapsed().as_secs_f64() * 1000.0);
    term_postings_checked
}

fn inject_substring_observability(
    summary: &mut Value,
    diag: &SubstringSearchDiag,
    preview_read_ms: f64,
    preview_build_ms: f64,
    response_finalize_ms: f64,
) {
    summary["indexSearchMs"] = json!(diag.index_search_ms);
    summary["scoringMs"] = json!(diag.scoring_ms);
    summary["rankingMs"] = json!(diag.ranking_ms);
    summary["previewReadMs"] = json!(preview_read_ms);
    summary["previewBuildMs"] = json!(preview_build_ms);
    summary["responseFinalizeMs"] = json!(response_finalize_ms);
    summary["matchedTokenCount"] = json!(diag.matched_token_count);
    summary["postingEntriesChecked"] = json!(diag.posting_entries_checked);
    summary["uniqueMatchedFiles"] = json!(diag.unique_matched_files);
}

/// Build the final substring search response (JSON with files, summary, warnings, matchedTokens).
#[allow(clippy::too_many_arguments)]
fn build_substring_response(
    results: &[FileScoreEntry],
    raw_terms: &[String],
    all_matched_tokens: &[String],
    warnings: &[String],
    total_files: usize,
    total_occurrences: usize,
    search_mode: &str,
    index: &ContentIndex,
    ctx: &HandlerContext,
    params: &GrepSearchParams,
    auto_balance_info: Option<&AutoBalanceInfo>,
    diag: &SubstringSearchDiag,
    phrase_diag: Option<&PhraseSearchDiag>,
) -> ToolCallResult {
    let search_start = params.search_start;
    let search_mode_label = if search_mode.starts_with("mixed") {
        search_mode.to_string()
    } else {
        format!("substring-{}", search_mode)
    };
    let terms_value = json!(raw_terms);

    if params.count_only {
        let mut summary = build_grep_base_summary(
            total_files, total_occurrences, &terms_value,
            &search_mode_label, index, search_start.elapsed(), ctx, false, params.lock_wait_ms,
        );
        // Don't include matchedTokens in countOnly mode — the caller only needs
        // totalFiles/totalOccurrences. Including tokens wastes bytes and can trigger
        // false truncation ("capped matchedTokens to 20") that confuses LLMs.
        if !warnings.is_empty() {
            summary["warnings"] = json!(warnings);
        }
        if let Some(ab) = auto_balance_info {
            inject_auto_balance(&mut summary, ab);
        }
        if let Some(phrase_diag) = phrase_diag {
            summary["phraseDetail"] = phrase_diag.to_json();
            inject_phrase_diagnostic_note(&mut summary, phrase_diag);
            inject_phrase_verification_warnings(&mut summary, phrase_diag);
        }
        apply_dir_auto_converted_note(&mut summary, params);
        let mut result_status = build_grep_result_status(0, 0, total_files, total_occurrences, true);
        if let Some(phrase_diag) = phrase_diag {
            mark_phrase_incomplete_result_status(&mut result_status, phrase_diag);
        }
        let execution = build_substring_execution(params, &search_mode_label, raw_terms, total_files);
        let response_finalize_start = ctx.metrics.then(Instant::now);
        let mut output = finalize_grep_output(
            json!({ "summary": summary }),
            result_status,
            execution,
            &terms_value,
            params,
        );
        let response_finalize_ms = response_finalize_start
            .map_or(0.0, |start| start.elapsed().as_secs_f64() * 1000.0);
        if ctx.metrics {
            inject_substring_observability(
                &mut output["summary"], diag, 0.0, 0.0, response_finalize_ms,
            );
        }
        debug!("[substring-trace] Total: {:.3}ms (count_only)", search_start.elapsed().as_secs_f64() * 1000.0);
        return ToolCallResult::success(json_to_string(&output));
    }

    let json_start = Instant::now();
    let mut stale_line_files = 0usize;
    let mut preview_read_ms = 0.0;
    let mut preview_build_ms = 0.0;
    let files_json: Vec<Value> = results.iter().map(|r| {
        let mut file_obj = if params.files_only {
            json!({
                "path": r.file_path,
                "occurrences": r.occurrences,
            })
        } else {
            json!({
                "path": r.file_path,
                "score": (r.tf_idf * 10000.0).round() / 10000.0,
                "occurrences": r.occurrences,
                "lines": r.lines,
            })
        };

        if params.show_lines && !params.files_only {
            let preview_read_start = ctx.metrics.then(Instant::now);
            let content_result = read_file_lossy(std::path::Path::new(&r.file_path));
            preview_read_ms += preview_read_start
                .map_or(0.0, |start| start.elapsed().as_secs_f64() * 1000.0);
            if let Ok((content, _lossy)) = content_result {
                let preview_build_start = ctx.metrics.then(Instant::now);
                // Index-staleness guard: verify posting lines against the
                // freshly-read content and drop any the file no longer
                // corroborates, so lineContent never shows a stale,
                // non-matching line. raw_terms are already lowercased.
                let (verified, stale) = partition_verified_lines(&content, &r.lines, raw_terms);
                file_obj["lineContent"] = build_line_content_from_matches(&content, &verified, params.context_lines);
                // Keep the machine-readable `lines` consistent with the verified
                // lineContent so a consumer never acts on a stale line number.
                file_obj["lines"] = json!(verified);
                if stale > 0 {
                    file_obj["staleLineNumbers"] = json!(stale);
                    stale_line_files += 1;
                }
                preview_build_ms += preview_build_start
                    .map_or(0.0, |start| start.elapsed().as_secs_f64() * 1000.0);
            }
        }

        file_obj
    }).collect();

    let mut summary = build_grep_base_summary(
        total_files, total_occurrences, &terms_value,
        &search_mode_label, index, search_start.elapsed(), ctx, false, params.lock_wait_ms,
    );
    summary["matchedTokens"] = json!(all_matched_tokens);
    // Combine caller warnings (e.g. short-query) with any staleness warning.
    let mut combined_warnings: Vec<String> = warnings.to_vec();
    if stale_line_files > 0 {
        combined_warnings.push(stale_lines_warning(stale_line_files));
    }
    if !combined_warnings.is_empty() {
        summary["warnings"] = json!(combined_warnings);
    }
    if let Some(ab) = auto_balance_info {
        inject_auto_balance(&mut summary, ab);
    }
    if let Some(phrase_diag) = phrase_diag {
        summary["phraseDetail"] = phrase_diag.to_json();
        inject_phrase_diagnostic_note(&mut summary, phrase_diag);
        inject_phrase_verification_warnings(&mut summary, phrase_diag);
    }
    apply_dir_auto_converted_note(&mut summary, params);
    let returned_occurrences = results.iter().map(|result| result.occurrences).sum();
    let mut result_status = build_grep_result_status(
        results.len(),
        returned_occurrences,
        total_files,
        total_occurrences,
        false,
    );
    if let Some(phrase_diag) = phrase_diag {
        mark_phrase_incomplete_result_status(&mut result_status, phrase_diag);
    }
    let execution = build_substring_execution(params, &search_mode_label, raw_terms, total_files);
    let response_finalize_start = ctx.metrics.then(Instant::now);
    let mut output = finalize_grep_output(
        json!({
            "files": files_json,
            "summary": summary
        }),
        result_status,
        execution,
        &terms_value,
        params,
    );
    let response_finalize_ms = response_finalize_start
        .map_or(0.0, |start| start.elapsed().as_secs_f64() * 1000.0);
    if ctx.metrics {
        inject_substring_observability(
            &mut output["summary"], diag, preview_read_ms, preview_build_ms,
            response_finalize_ms,
        );
    }
    debug!("[substring-trace] Response JSON: {:.3}ms", json_start.elapsed().as_secs_f64() * 1000.0);
    debug!("[substring-trace] Total: {:.3}ms ({} files, {} tokens matched)",
        search_start.elapsed().as_secs_f64() * 1000.0, total_files, all_matched_tokens.len());

    ToolCallResult::success(json_to_string(&output))
}

fn has_short_substring_term(terms: &[String]) -> bool {
    terms.iter().any(|term| term.chars().count() < 4)
}

/// Substring search using the trigram index.
fn handle_substring_search(
    ctx: &HandlerContext,
    index: &ContentIndex,
    terms: &[String],
    params: &GrepSearchParams,
    scope: &ResolvedFileScope,
) -> ToolCallResult {
    // Stage 1: Terms parsing — lowercase the user-supplied entries (already
    // trimmed and de-empty'd by `read_string_array`). Substring search runs
    // against the trigram index whose tokens are lowercased, so we mirror.
    let stage1 = Instant::now();
    let raw_terms: Vec<String> = terms.iter()
        .map(|s| s.to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    debug!("[substring-trace] Terms parsed: {:?} in {:.3}ms", raw_terms, stage1.elapsed().as_secs_f64() * 1000.0);

    if raw_terms.is_empty() {
        return ToolCallResult::error("No search terms provided".to_string());
    }

    let phrase_term_count = raw_terms
        .iter()
        .filter(|term| has_non_token_chars(term))
        .count();
    let mixed_terms = phrase_term_count > 0 && phrase_term_count < raw_terms.len();

    if !mixed_terms
        && let Some(result) =
            auto_switch_to_phrase_if_needed(ctx, index, terms, &raw_terms, params, scope)
    {
        return result;
    }

    let trigram_idx = &index.trigram;
    let total_docs = index.files.len() as f64;
    let search_mode = match (mixed_terms, params.mode_and) {
        (true, true) => "mixed-and",
        (true, false) => "mixed-or",
        (false, true) => "and",
        (false, false) => "or",
    };
    if params.trigram_stale {
        debug!(
            terms_count = raw_terms.len(),
            indexed_tokens = index.index.len(),
            "[substring-trace] using direct token scan because trigram index is stale"
        );
    }

    let mut warnings: Vec<String> = Vec::new();
    if has_short_substring_term(&raw_terms) {
        warnings.push("Short substring query (<4 chars) may return broad results".to_string());
    }

    debug!("[substring-trace] Trigram index: {} tokens, {} trigrams",
        trigram_idx.tokens.len(), trigram_idx.trigram_map.len());

    let mut tokens_with_hits: HashSet<String> = HashSet::new();
    let mut file_scores: HashMap<u32, FileScoreEntry> = HashMap::new();
    let mut count_only_files: HashMap<u32, CountOnlyFileEntry> = HashMap::new();
    let term_count = raw_terms.len();
    let mut count_only_term_occurrences = vec![0usize; term_count];
    let lightweight_count_only = params.count_only && !mixed_terms;
    let mut diag = SubstringSearchDiag::default();
    let mut phrase_diag = PhraseSearchDiag::default();
    let file_ids_by_path = (mixed_terms && index.path_to_id.is_none()).then(|| {
        index.files.iter().enumerate()
            .map(|(file_id, path)| (path.as_str(), file_id as u32))
            .collect::<HashMap<_, _>>()
    });

    for (term_idx, term) in raw_terms.iter().enumerate() {
        if has_non_token_chars(term) {
            let (phrase_matches, term_phrase_diag) =
                match collect_phrase_matches(index, &terms[term_idx], params, scope) {
                    Ok(result) => result,
                    Err(error) => return ToolCallResult::error(error),
                };
            phrase_diag.merge_from(term_phrase_diag);
            let phrase_idf = (total_docs / phrase_matches.len().max(1) as f64).ln().max(1.0);
            for phrase_match in phrase_matches {
                let Some(file_id) = index.path_to_id.as_ref()
                    .and_then(|paths| paths.get(&crate::path_identity_key(
                        std::path::Path::new(&phrase_match.file_path),
                    )))
                    .or_else(|| file_ids_by_path.as_ref()
                        .and_then(|paths| paths.get(phrase_match.file_path.as_str())))
                    .copied()
                else {
                    continue;
                };
                let occurrences = phrase_match.lines.len();
                let entry = file_scores.entry(file_id).or_insert(FileScoreEntry {
                    file_path: phrase_match.file_path,
                    lines: Vec::new(),
                    tf_idf: 0.0,
                    occurrences: 0,
                    terms_matched: 0,
                    per_term_occurrences: Vec::new(),
                });
                entry.tf_idf += phrase_idf * occurrences as f64;
                entry.occurrences += occurrences;
                entry.lines.extend(phrase_match.lines);
                if entry.per_term_occurrences.len() <= term_idx {
                    entry.per_term_occurrences.resize(term_idx + 1, 0);
                    entry.terms_matched += 1;
                }
                entry.per_term_occurrences[term_idx] += occurrences;
            }
            continue;
        }

        let index_search_start = ctx.metrics.then(Instant::now);
        // When trigram is stale (rebuild skipped for narrow scope), fall back
        // to brute-force token matching to avoid false negatives from missing
        // trigram entries for newly-added tokens.
        let matched_tokens: Vec<&str> = if params.trigram_stale {
            let mut tokens: Vec<&str> = index.index.keys()
                .filter(|k| k.contains(term.as_str()))
                .map(String::as_str)
                .collect();
            // Match the trigram path's token order for consistent score sums.
            tokens.sort_unstable();
            tokens
        } else {
            find_matching_tokens_for_term(term, trigram_idx)
        };
        diag.index_search_ms += index_search_start
            .map_or(0.0, |start| start.elapsed().as_secs_f64() * 1000.0);

        let scoring_start = ctx.metrics.then(Instant::now);
        diag.posting_entries_checked += if lightweight_count_only {
            aggregate_count_only_postings(
                &matched_tokens,
                term_idx,
                index,
                scope,
                ctx.metrics,
                &mut tokens_with_hits,
                CountOnlyCounts {
                    files: &mut count_only_files,
                    per_term_occurrences: &mut count_only_term_occurrences,
                },
            )
        } else {
            score_token_postings(
                &matched_tokens, term_idx, index, scope, total_docs,
                !params.count_only || ctx.metrics, &mut tokens_with_hits, &mut file_scores,
            )
        };
        diag.scoring_ms += scoring_start
            .map_or(0.0, |start| start.elapsed().as_secs_f64() * 1000.0);
    }

    diag.matched_token_count = tokens_with_hits.len();
    let all_matched_tokens = if params.count_only {
        Vec::new()
    } else {
        let mut tokens: Vec<String> = tokens_with_hits.into_iter().collect();
        tokens.sort_unstable();
        tokens
    };
    if lightweight_count_only {
        diag.unique_matched_files = count_only_files.len();
        let ranking_start = ctx.metrics.then(Instant::now);
        let mut total_files = 0usize;
        let mut total_occurrences = 0usize;
        for entry in count_only_files.values() {
            if !params.mode_and || entry.terms_matched >= term_count {
                total_files += 1;
                total_occurrences += entry.occurrences;
            }
        }
        let auto_balance_info = if params.auto_balance && !params.mode_and && term_count >= 2 {
            count_only_auto_balance(
                &count_only_files, &count_only_term_occurrences, &raw_terms,
                params.max_occurrences_per_term,
            )
        } else {
            None
        };
        diag.ranking_ms = ranking_start
            .map_or(0.0, |start| start.elapsed().as_secs_f64() * 1000.0);
        return build_substring_response(
            &[], &raw_terms, &all_matched_tokens, &warnings,
            total_files, total_occurrences, search_mode, index, ctx, params,
            auto_balance_info.as_ref(), &diag, mixed_terms.then_some(&phrase_diag),
        );
    }

    diag.unique_matched_files = file_scores.len();
    let ranking_start = ctx.metrics.then(Instant::now);
    let (mut results, total_files, total_occurrences) =
        finalize_grep_results(file_scores, params.mode_and, term_count);

    // Trim a single dominant common term so it cannot starve rare-term matches
    // off the response. Only fires for multi-term substring-OR; AND mode is
    // skipped because it already requires every term to match per file. Runs
    // BEFORE max_results truncation so the cap operates on the full result
    // set, not the already-truncated head.
    let auto_balance_info = if params.auto_balance && !params.mode_and && term_count >= 2 {
        apply_auto_balance(&mut results, term_count, &raw_terms, params.max_occurrences_per_term)
    } else {
        None
    };

    let page = if params.count_only || params.invert {
        None
    } else {
        match paginate_grep_results(&mut results, &params.page_request, params.max_results) {
            Ok(page) => Some(page),
            Err(error) => return error,
        }
    };

    diag.ranking_ms = ranking_start
        .map_or(0.0, |start| start.elapsed().as_secs_f64() * 1000.0);

    let result = build_substring_response(
        &results, &raw_terms, &all_matched_tokens, &warnings,
        total_files, total_occurrences, search_mode, index, ctx, params,
        auto_balance_info.as_ref(), &diag, mixed_terms.then_some(&phrase_diag),
    );
    finish_grep_page(result, page.as_ref(), &params.page_request)
}


fn handle_phrase_search(
    ctx: &HandlerContext,
    index: &ContentIndex,
    phrase: &str,
    params: &GrepSearchParams,
    scope: &ResolvedFileScope,
) -> ToolCallResult {
    let show_lines = params.show_lines;
    let context_lines = params.context_lines;
    let max_results = params.max_results;
    let count_only = params.count_only;
    let search_start = params.search_start;

    // C1 refactor: Delegate tokenization, candidate search, and phrase verification
    // to collect_phrase_matches() — eliminating ~85 lines of duplicated logic.
    let (mut results, diag) = match collect_phrase_matches(index, phrase, params, scope) {
        Ok(r) => r,
        Err(e) => return ToolCallResult::error(e),
    };

    let total_files = results.len();
    let total_occurrences: usize = results.iter().map(|r| r.lines.len()).sum();

    // Sort by number of occurrences descending (most matches first).
    // Tie-break by file path ascending so that, when occurrences are equal,
    // the truncated `max_results` slice is deterministic across runs (the
    // tier-A parallel candidate verification means worker-thread completion
    // order is non-deterministic, so without a secondary key the tail of the
    // result set could shuffle between identical queries).
    results.sort_by(|a, b| {
        b.lines.len()
            .cmp(&a.lines.len())
            .then_with(|| a.file_path.cmp(&b.file_path))
    });

    let page = if count_only || params.invert {
        None
    } else {
        match paginate_grep_results(&mut results, &params.page_request, max_results) {
            Ok(page) => Some(page),
            Err(error) => return error,
        }
    };

    let search_elapsed = search_start.elapsed();
    let search_mode = "phrase";
    let terms_value = json!([phrase]);

    if count_only {
        let mut summary = build_grep_base_summary(
            total_files, total_occurrences, &terms_value, search_mode,
            index, search_elapsed, ctx, true, params.lock_wait_ms,
        );
        apply_dir_auto_converted_note(&mut summary, params);
        summary["phraseDetail"] = diag.to_json();
        let mut result_status = build_grep_result_status(0, 0, total_files, total_occurrences, true);
        mark_phrase_incomplete_result_status(&mut result_status, &diag);
        let execution = build_grep_execution(params, search_mode, None, false, Some(total_files), None);
        inject_phrase_diagnostic_note(&mut summary, &diag);
        inject_stale_phrase_warning(&mut summary, diag.stale_candidate_files);
        inject_phrase_verification_warnings(&mut summary, &diag);
        let output = finalize_grep_output(
            json!({ "summary": summary }),
            result_status,
            execution,
            &terms_value,
            params,
        );
        return ToolCallResult::success(json_to_string(&output));
    }

    let files_json: Vec<Value> = results.iter().map(|r| {
        let mut file_obj = if params.files_only {
            json!({
                "path": r.file_path,
                "occurrences": r.lines.len(),
            })
        } else {
            json!({
                "path": r.file_path,
                "occurrences": r.lines.len(),
                "lines": r.lines,
            })
        };

        if show_lines && !params.files_only {
            // Use cached content from phrase verification (no second read)
            if let Some(ref content) = r.content {
                file_obj["lineContent"] = build_line_content_from_matches(content, &r.lines, context_lines);
            }
        }

        file_obj
    }).collect();

    let mut summary = build_grep_base_summary(
        total_files, total_occurrences, &terms_value, search_mode,
        index, search_elapsed, ctx, true, params.lock_wait_ms,
    );
    apply_dir_auto_converted_note(&mut summary, params);
    summary["phraseDetail"] = diag.to_json();
    let returned_occurrences = results.iter().map(|result| result.lines.len()).sum();
    let mut result_status = build_grep_result_status(
        results.len(),
        returned_occurrences,
        total_files,
        total_occurrences,
        false,
    );
    mark_phrase_incomplete_result_status(&mut result_status, &diag);
    let execution = build_grep_execution(params, search_mode, None, false, Some(total_files), None);
    inject_phrase_diagnostic_note(&mut summary, &diag);
    inject_stale_phrase_warning(&mut summary, diag.stale_candidate_files);
    inject_phrase_verification_warnings(&mut summary, &diag);
    let output = finalize_grep_output(
        json!({
            "files": files_json,
            "summary": summary
        }),
        result_status,
        execution,
        &terms_value,
        params,
    );

    finish_grep_page(
        ToolCallResult::success(json_to_string(&output)),
        page.as_ref(),
        &params.page_request,
    )
}

/// Diagnostic counters for phrase search sub-timings.
const PHRASE_WARNINGS_MAX: usize = 20;
const PHRASE_WARNING_MISSING_TOKENS_MAX: usize = 3;

#[derive(Debug, Default, Clone)]
pub(crate) struct PhraseSearchDiag {
    pub token_count: usize,
    pub per_token: Vec<(String, usize, usize, f64)>,
    pub missing_tokens: Vec<String>,
    pub posting_scan_ms: f64,
    pub intersection_ms: f64,
    pub candidates_after_intersection: usize,
    pub file_verify_ms: f64,
    pub files_read: usize,
    pub result_count: usize,
    pub stale_candidate_files: usize,
    pub recovered_stale_files: usize,
    pub unresolved_stale_files: usize,
    pub read_error_files: usize,
    pub worker_panics: usize,
    stale_candidate_paths: std::collections::BTreeSet<String>,
    recovered_stale_paths: std::collections::BTreeSet<String>,
    unresolved_stale_paths: std::collections::BTreeSet<String>,
    read_error_paths: std::collections::BTreeSet<String>,
}

impl PhraseSearchDiag {
    fn to_json(&self) -> Value {
        let mut value = json!({
            "tokenCount": self.token_count,
            "postingScanMs": format!("{:.1}", self.posting_scan_ms),
            "intersectionMs": format!("{:.1}", self.intersection_ms),
            "candidatesAfterIntersection": self.candidates_after_intersection,
            "fileVerifyMs": format!("{:.1}", self.file_verify_ms),
            "filesRead": self.files_read,
            "perToken": self.per_token.iter().map(|(t, postings, passed, ms)| json!({
                "token": t, "postings": postings, "passed": passed, "ms": format!("{:.1}", ms)
            })).collect::<Vec<_>>(),
        });
        if !self.missing_tokens.is_empty() {
            value["missingTokens"] = json!(self.missing_tokens);
        }
        if self.stale_candidate_files > 0 {
            value["staleCandidateFiles"] = json!(self.stale_candidate_files);
            value["recoveredStaleFiles"] = json!(self.recovered_stale_files);
            value["unresolvedStaleFiles"] = json!(self.unresolved_stale_files);
        }
        if self.read_error_files > 0 {
            value["readErrorFiles"] = json!(self.read_error_files);
        }
        if self.worker_panics > 0 {
            value["workerPanics"] = json!(self.worker_panics);
        }
        value
    }

    fn sync_file_counts(&mut self) {
        self.stale_candidate_paths.extend(self.recovered_stale_paths.iter().cloned());
        self.stale_candidate_paths.extend(self.unresolved_stale_paths.iter().cloned());
        self.stale_candidate_files = self.stale_candidate_paths.len();
        self.unresolved_stale_files = self.unresolved_stale_paths.len();
        self.recovered_stale_files = self.recovered_stale_paths
            .difference(&self.unresolved_stale_paths)
            .count();
        self.read_error_files = self.read_error_paths.len();
    }

    fn merge_from(&mut self, mut other: Self) {
        self.token_count += other.token_count;
        self.per_token.append(&mut other.per_token);
        self.missing_tokens.append(&mut other.missing_tokens);
        self.missing_tokens.sort();
        self.missing_tokens.dedup();
        self.posting_scan_ms += other.posting_scan_ms;
        self.intersection_ms += other.intersection_ms;
        self.candidates_after_intersection += other.candidates_after_intersection;
        self.file_verify_ms += other.file_verify_ms;
        self.files_read += other.files_read;
        self.result_count += other.result_count;
        self.worker_panics += other.worker_panics;
        self.stale_candidate_paths.append(&mut other.stale_candidate_paths);
        self.recovered_stale_paths.append(&mut other.recovered_stale_paths);
        self.unresolved_stale_paths.append(&mut other.unresolved_stale_paths);
        self.read_error_paths.append(&mut other.read_error_paths);
        self.sync_file_counts();
    }

    fn incomplete_reasons(&self) -> Vec<&'static str> {
        let mut reasons = Vec::new();
        if self.stale_candidate_files > 0 {
            reasons.push("stale_index");
        }
        if self.read_error_files > 0 {
            reasons.push("file_read_error");
        }
        if self.worker_panics > 0 {
            reasons.push("worker_panic");
        }
        reasons
    }

    fn has_missing_tokens(&self) -> bool {
        !self.missing_tokens.is_empty()
    }

    fn missing_tokens_note(&self) -> Option<String> {
        if self.missing_tokens.is_empty() {
            return None;
        }
        let mut preview = self.missing_tokens.iter()
            .take(PHRASE_WARNING_MISSING_TOKENS_MAX)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if self.missing_tokens.len() > PHRASE_WARNING_MISSING_TOKENS_MAX {
            preview.push_str(&format!(
                " ... (+{} more)",
                self.missing_tokens.len() - PHRASE_WARNING_MISSING_TOKENS_MAX,
            ));
        }
        Some(format!(
            "Phrase search stopped before reading files because {} token(s) had no postings in the index: {}. Try substring=true for token-substring search, or lineRegex=true for raw literal matching.",
            self.missing_tokens.len(), preview
        ))
    }
}

fn append_search_mode_note(summary: &mut Value, note: String) {
    let next = match summary.get("searchModeNote").and_then(Value::as_str) {
        Some(existing) if existing == note => return,
        Some(existing) if !existing.is_empty() => format!("{} {}", existing, note),
        _ => note,
    };
    summary["searchModeNote"] = Value::String(next);
}

fn inject_phrase_diagnostic_note(summary: &mut Value, diag: &PhraseSearchDiag) {
    if let Some(note) = diag.missing_tokens_note() {
        append_search_mode_note(summary, note);
    }
}

/// Surface an index-staleness warning for phrase search: candidate lines the
/// index pointed at no longer contain the phrase tokens, so matches may be
/// missed. Appends to `summary["warnings"]` (consistent with token/substring).
fn push_phrase_warning(summary: &mut Value, warning: String) {
    match summary.get_mut("warnings").and_then(Value::as_array_mut) {
        Some(warnings) => warnings.push(Value::String(warning)),
        None => summary["warnings"] = json!([warning]),
    }
}

fn inject_stale_phrase_warning(summary: &mut Value, stale_files: usize) {
    if stale_files > 0 {
        push_phrase_warning(summary, stale_phrase_warning(stale_files));
    }
}

fn inject_phrase_verification_warnings(summary: &mut Value, diag: &PhraseSearchDiag) {
    if diag.read_error_files > 0 {
        push_phrase_warning(summary, format!(
            "{} phrase candidate file(s) could not be read; results are incomplete.",
            diag.read_error_files,
        ));
    }
    if diag.worker_panics > 0 {
        push_phrase_warning(summary, format!(
            "{} phrase verification worker(s) failed; results are incomplete.",
            diag.worker_panics,
        ));
    }
}

fn mark_phrase_incomplete_result_status(result_status: &mut Value, diag: &PhraseSearchDiag) {
    let incomplete_reasons = diag.incomplete_reasons();
    if incomplete_reasons.is_empty() {
        return;
    }
    result_status["status"] = json!("partial");
    result_status["complete"] = json!(false);
    result_status["safeForExactSemantics"] = json!(false);
    result_status["safeForExhaustiveClaims"] = json!(false);
    result_status["totalKnown"] = json!(false);
    if let Some(reasons) = result_status.get_mut("reasons").and_then(Value::as_array_mut) {
        reasons.retain(|reason| reason.as_str() != Some("no_matches"));
        for reason in incomplete_reasons {
            if !reasons.iter().any(|existing| existing.as_str() == Some(reason)) {
                reasons.push(json!(reason));
            }
        }
    } else {
        result_status["reasons"] = json!(incomplete_reasons);
    }
}

fn phrase_warning_json(phrase: &str, diag: &PhraseSearchDiag) -> Value {
    let missing_tokens = diag.missing_tokens
        .iter()
        .take(PHRASE_WARNING_MISSING_TOKENS_MAX)
        .cloned()
        .collect::<Vec<_>>();
    let mut warning = json!({
        "phrase": phrase,
        "tokenCount": diag.token_count,
        "missingTokenCount": diag.missing_tokens.len(),
        "missingTokens": missing_tokens,
    });
    if diag.missing_tokens.len() > PHRASE_WARNING_MISSING_TOKENS_MAX {
        warning["missingTokensOmitted"] = json!(diag.missing_tokens.len() - PHRASE_WARNING_MISSING_TOKENS_MAX);
    }
    warning
}

fn inject_multi_phrase_warnings(summary: &mut Value, phrase_warnings: &[Value], omitted: usize) {
    if phrase_warnings.is_empty() && omitted == 0 {
        return;
    }
    if !phrase_warnings.is_empty() {
        summary["phraseWarnings"] = json!(phrase_warnings);
    }
    if omitted > 0 {
        summary["phraseWarningsOmitted"] = json!(omitted);
    }
    append_search_mode_note(
        summary,
        "One or more phrase terms stopped before reading files because an index token had no postings; see summary.phraseWarnings. Try substring=true for token-substring search, or lineRegex=true for raw literal matching.".to_string(),
    );
}

/// Core phrase-matching logic: finds files containing the given phrase.
/// Extracted to allow reuse by both single-phrase and multi-phrase search.
#[derive(Default)]
struct PhraseWorkerOutput {
    matches: Vec<PhraseFileMatch>,
    stale_paths: std::collections::BTreeSet<String>,
    recovered_paths: std::collections::BTreeSet<String>,
    unresolved_paths: std::collections::BTreeSet<String>,
    read_error_paths: std::collections::BTreeSet<String>,
    files_read: usize,
    worker_panics: usize,
}

fn merge_phrase_worker_results<I>(results: I) -> PhraseWorkerOutput
where
    I: IntoIterator<Item = std::thread::Result<PhraseWorkerOutput>>,
{
    let mut merged = PhraseWorkerOutput::default();
    for result in results {
        match result {
            Ok(mut output) => {
                merged.matches.append(&mut output.matches);
                merged.stale_paths.append(&mut output.stale_paths);
                merged.recovered_paths.append(&mut output.recovered_paths);
                merged.unresolved_paths.append(&mut output.unresolved_paths);
                merged.read_error_paths.append(&mut output.read_error_paths);
                merged.files_read += output.files_read;
                merged.worker_panics += output.worker_panics;
            }
            Err(_) => merged.worker_panics += 1,
        }
    }
    merged
}


fn collect_phrase_matches(
    index: &ContentIndex,
    phrase: &str,
    params: &GrepSearchParams,
    scope: &ResolvedFileScope,
) -> Result<(Vec<PhraseFileMatch>, PhraseSearchDiag), String> {
    let show_lines = params.show_lines;
    let mut diag = PhraseSearchDiag::default();

    let phrase_lower = phrase.to_lowercase();
    let phrase_tokens = tokenize(&phrase_lower, 2);

    if phrase_tokens.is_empty() {
        return Err(format!(
            "Phrase '{}' has no indexable tokens (min length 2). \
             To search for punctuation/operators, use lineRegex=true \
             \u{2014} it bypasses the token index and matches raw line content. \
             Example: terms=[\"{}\"], lineRegex=true.",
            phrase, regex::escape(phrase)
        ));
    }

    let candidate_scan = collect_phrase_line_candidates(index, &phrase_tokens, |file_id| {
        scope.contains(file_id) && index.files.get(file_id as usize).is_some()
    });
    diag.token_count = phrase_tokens.len();
    diag.per_token = candidate_scan.per_token;
    diag.missing_tokens = candidate_scan.missing_tokens;
    diag.posting_scan_ms = candidate_scan.posting_scan_ms;
    diag.intersection_ms = candidate_scan.intersection_ms;
    diag.candidates_after_intersection = candidate_scan.candidates.len();
    let candidates = candidate_scan.candidates;

    // PERF (tier-A): parallelize file I/O + per-file scan across the
    // surviving (post-line-intersection) candidates. Even after tier-B's
    // file-skip, the remaining candidates each require one disk read +
    // one full content.lines() walk; spreading the work across worker
    // threads via std::thread::scope (no new deps) keeps the wall-clock
    // bounded by the slowest read on multi-core boxes.
    let num_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let chunk_size = candidates.len().div_ceil(num_threads).max(1);
    let file_verify_start = Instant::now();

    let phrase_tokens_ref: &[String] = &phrase_tokens;
    let worker_output = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in candidates.chunks(chunk_size) {
            let phrase_lower_ref = phrase_lower.as_str();
            let index_ref = index;
            let chunk_owned: Vec<(u32, Vec<u32>)> = chunk.to_vec();
            let handle = scope.spawn(move || {
                let mut local: Vec<PhraseFileMatch> = Vec::with_capacity(chunk_owned.len());
                let mut local_stale = std::collections::BTreeSet::new();
                let mut local_recovered = std::collections::BTreeSet::new();
                let mut local_unresolved = std::collections::BTreeSet::new();
                let mut local_read_errors = std::collections::BTreeSet::new();
                let mut local_files_read = 0usize;
                for (file_id, candidate_lines) in chunk_owned {
                    let file_path = &index_ref.files[file_id as usize];
                    let (content, _lossy) = match read_file_lossy(std::path::Path::new(file_path)) {
                        Ok(c) => c,
                        Err(_) => {
                            local_read_errors.insert(file_path.clone());
                            continue;
                        }
                    };
                    local_files_read += 1;
                    let candidate_set: HashSet<u32> = candidate_lines.into_iter().collect();
                    let matches_phrase = |_line: &str, line_lower: &str| {
                        line_lower.contains(phrase_lower_ref)
                    };
                    let mut matching_lines = Vec::new();
                    let mut had_stale_candidate = false;
                    let mut had_unmatched_candidate = false;
                    let mut current_line_count = 0u32;
                    for (line_num, line) in content.lines().enumerate() {
                        let line_no = (line_num + 1) as u32;
                        current_line_count = line_no;
                        if !candidate_set.contains(&line_no) {
                            continue;
                        }
                        let line_lower = line.to_lowercase();
                        if matches_phrase(line, &line_lower) {
                            matching_lines.push(line_no);
                        } else {
                            had_unmatched_candidate = true;
                            if !phrase_tokens_ref.iter().all(|t| line_lower.contains(t.as_str())) {
                                had_stale_candidate = true;
                            }
                        }
                    }
                    had_stale_candidate |= candidate_set.iter().any(|line| *line > current_line_count);
                    if had_stale_candidate || had_unmatched_candidate {
                        let rescanned_lines: Vec<u32> = content.lines().enumerate()
                            .filter_map(|(line_num, line)| {
                                let line_lower = line.to_lowercase();
                                matches_phrase(line, &line_lower).then_some((line_num + 1) as u32)
                            })
                            .collect();
                        if had_stale_candidate || rescanned_lines != matching_lines {
                            had_stale_candidate = true;
                            matching_lines = rescanned_lines;
                        }
                    }
                    if had_stale_candidate {
                        local_stale.insert(file_path.clone());
                        if matching_lines.is_empty() {
                            local_unresolved.insert(file_path.clone());
                        } else {
                            local_recovered.insert(file_path.clone());
                        }
                    }
                    if !matching_lines.is_empty() {
                        local.push(PhraseFileMatch {
                            file_path: file_path.clone(),
                            lines: matching_lines,
                            content: if show_lines { Some(content) } else { None },
                        });
                    }
                }
                PhraseWorkerOutput {
                    matches: local,
                    stale_paths: local_stale,
                    recovered_paths: local_recovered,
                    unresolved_paths: local_unresolved,
                    read_error_paths: local_read_errors,
                    files_read: local_files_read,
                    worker_panics: 0,
                }
            });
            handles.push(handle);
        }
        merge_phrase_worker_results(handles.into_iter().map(|handle| handle.join()))
    });

    if worker_output.worker_panics > 0 {
        tracing::warn!(
            worker_panics = worker_output.worker_panics,
            "phrase verification worker(s) panicked; result set may be incomplete"
        );
    }
    let PhraseWorkerOutput {
        matches: results,
        stale_paths,
        recovered_paths,
        unresolved_paths,
        read_error_paths,
        files_read,
        worker_panics,
    } = worker_output;
    diag.file_verify_ms = file_verify_start.elapsed().as_secs_f64() * 1000.0;
    diag.files_read = files_read;
    diag.result_count = results.iter().map(|r| r.lines.len()).sum();
    diag.stale_candidate_paths = stale_paths;
    diag.recovered_stale_paths = recovered_paths;
    diag.unresolved_stale_paths = unresolved_paths;
    diag.read_error_paths = read_error_paths;
    diag.worker_panics = worker_panics;
    diag.sync_file_counts();

    info!(
        phrase = %phrase,
        tokens = diag.token_count,
        posting_scan_ms = format_args!("{:.1}", diag.posting_scan_ms),
        intersection_ms = format_args!("{:.1}", diag.intersection_ms),
        candidates = diag.candidates_after_intersection,
        file_verify_ms = format_args!("{:.1}", diag.file_verify_ms),
        files_read = diag.files_read,
        results = diag.result_count,
        "[phrase-trace] collect_phrase_matches complete"
    );
    for (token, postings, passed, ms) in &diag.per_token {
        info!(
            token = %token,
            postings = postings,
            passed = passed,
            ms = format_args!("{:.1}", ms),
            "[phrase-trace] per-token posting scan"
        );
    }

    Ok((results, diag))
}

/// Multi-phrase search: searches each phrase independently, merges with OR/AND semantics.
/// When only one phrase is provided, delegates to the existing single-phrase handler.
fn handle_multi_phrase_search(
    ctx: &HandlerContext,
    index: &ContentIndex,
    phrases: &[String],
    params: &GrepSearchParams,
    scope: &ResolvedFileScope,
) -> ToolCallResult {
    // Single phrase → delegate to existing handler
    if phrases.len() == 1 {
        return handle_phrase_search(ctx, index, &phrases[0], params, scope);
    }

    let max_results = params.max_results;
    let count_only = params.count_only;
    let search_start = params.search_start;
    let show_lines = params.show_lines;
    let context_lines = params.context_lines;
    let mode_and = params.mode_and;

    // Collect matches for each phrase independently
    let mut per_phrase_results: Vec<Vec<PhraseFileMatch>> = Vec::new();
    let mut searched_terms: Vec<&str> = Vec::new();
    let mut aggregate_diag = PhraseSearchDiag::default();
    let mut phrase_warnings: Vec<Value> = Vec::new();
    let mut phrase_warnings_omitted = 0usize;

    for phrase in phrases {
        match collect_phrase_matches(index, phrase, params, scope) {
            Ok((matches, diag)) => {
                if diag.has_missing_tokens() {
                    if phrase_warnings.len() < PHRASE_WARNINGS_MAX {
                        phrase_warnings.push(phrase_warning_json(phrase, &diag));
                    } else {
                        phrase_warnings_omitted += 1;
                    }
                }
                aggregate_diag.merge_from(diag);
                per_phrase_results.push(matches);
                searched_terms.push(phrase);
            }
            Err(e) => return ToolCallResult::error(e),
        }
    }

    // Merge results with OR or AND semantics
    let merged = if mode_and {
        merge_phrase_results_and(per_phrase_results)
    } else {
        merge_phrase_results_or(per_phrase_results)
    };

    let total_files = merged.len();
    let total_occurrences: usize = merged.iter().map(|r| r.lines.len()).sum();

    // Sort by occurrences descending, tie-break by file path ascending for
    // deterministic ordering after truncation (see collect_phrase_matches).
    let mut results = merged;
    results.sort_by(|a, b| {
        b.lines.len()
            .cmp(&a.lines.len())
            .then_with(|| a.file_path.cmp(&b.file_path))
    });

    let page = if count_only || params.invert {
        None
    } else {
        match paginate_grep_results(&mut results, &params.page_request, max_results) {
            Ok(page) => Some(page),
            Err(error) => return error,
        }
    };

    let search_elapsed = search_start.elapsed();
    let search_mode = if mode_and { "phrase-and" } else { "phrase-or" };
    let terms_value = json!(searched_terms);

    if count_only {
        let mut summary = build_grep_base_summary(
            total_files, total_occurrences, &terms_value, search_mode,
            index, search_elapsed, ctx, true, params.lock_wait_ms,
        );
        apply_dir_auto_converted_note(&mut summary, params);
        summary["phraseDetail"] = aggregate_diag.to_json();
        let mut result_status = build_grep_result_status(0, 0, total_files, total_occurrences, true);
        mark_phrase_incomplete_result_status(&mut result_status, &aggregate_diag);
        let execution = build_grep_execution(params, search_mode, None, false, Some(total_files), None);
        inject_multi_phrase_warnings(&mut summary, &phrase_warnings, phrase_warnings_omitted);
        inject_stale_phrase_warning(&mut summary, aggregate_diag.stale_candidate_files);
        inject_phrase_verification_warnings(&mut summary, &aggregate_diag);
        let output = finalize_grep_output(
            json!({ "summary": summary }),
            result_status,
            execution,
            &terms_value,
            params,
        );
        return ToolCallResult::success(json_to_string(&output));
    }

    let files_json: Vec<Value> = results.iter().map(|r| {
        let mut file_obj = if params.files_only {
            json!({
                "path": r.file_path,
                "occurrences": r.lines.len(),
            })
        } else {
            json!({
                "path": r.file_path,
                "occurrences": r.lines.len(),
                "lines": r.lines,
            })
        };
        if show_lines && !params.files_only
            && let Some(ref content) = r.content {
                file_obj["lineContent"] = build_line_content_from_matches(content, &r.lines, context_lines);
            }
        file_obj
    }).collect();

    let mut summary = build_grep_base_summary(
        total_files, total_occurrences, &terms_value, search_mode,
        index, search_elapsed, ctx, true, params.lock_wait_ms,
    );
    apply_dir_auto_converted_note(&mut summary, params);
    summary["phraseDetail"] = aggregate_diag.to_json();
    let returned_occurrences = results.iter().map(|result| result.lines.len()).sum();
    let mut result_status = build_grep_result_status(
        results.len(),
        returned_occurrences,
        total_files,
        total_occurrences,
        false,
    );
    mark_phrase_incomplete_result_status(&mut result_status, &aggregate_diag);
    let execution = build_grep_execution(params, search_mode, None, false, Some(total_files), None);
    inject_multi_phrase_warnings(&mut summary, &phrase_warnings, phrase_warnings_omitted);
    inject_stale_phrase_warning(&mut summary, aggregate_diag.stale_candidate_files);
    inject_phrase_verification_warnings(&mut summary, &aggregate_diag);
    let output = finalize_grep_output(
        json!({
            "files": files_json,
            "summary": summary
        }),
        result_status,
        execution,
        &terms_value,
        params,
    );

    finish_grep_page(
        ToolCallResult::success(json_to_string(&output)),
        page.as_ref(),
        &params.page_request,
    )
}

/// Line-based regex search: applies the user-supplied regex to each line of
/// candidate files. Supports line anchors `^`/`$`, whitespace, and arbitrary
/// non-token characters that token-based regex cannot match.
///
/// Performance: this mode is intentionally slower than token-based regex
/// (~10-100× depending on candidate file count and file sizes). Use file
/// scope filters (`ext`, `dir`, `file`) to keep the candidate set small.
/// Without filters, it scans every indexed file — still fast enough for
/// typical projects (<10K files), but pay attention to scope.
///
/// Multi-pattern support: comma-separated patterns are searched independently
/// with OR semantics (a file matches if ANY pattern hits at least one line).
/// `mode=and` switches to AND (file must contain at least one match for EVERY
/// pattern). Each pattern is compiled once and applied to every line of every
/// candidate file.
fn handle_line_regex_search(
    ctx: &HandlerContext,
    index: &ContentIndex,
    patterns: Vec<String>,
    params: &GrepSearchParams,
    scope: &ResolvedFileScope,
) -> ToolCallResult {
    // Differential tests can additionally disable the prefilter, never force
    // it on for a stale snapshot.
    let prefilter_enabled = !params.trigram_stale;
    #[cfg(test)]
    let prefilter_enabled = prefilter_enabled && !line_regex_prefilter_disabled_for_test();
    handle_line_regex_search_inner(ctx, index, patterns, params, scope, prefilter_enabled)
}

#[cfg(test)]
thread_local! {
    /// Per-thread switch read by [`handle_line_regex_search`] in test builds.
    /// Set via [`set_line_regex_prefilter_disabled_for_test`] for the
    /// duration of one differential-test scope. Defaults to `false` so
    /// untouched tests behave exactly like production.
    static LINE_REGEX_PREFILTER_DISABLED_FOR_TEST: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn line_regex_prefilter_disabled_for_test() -> bool {
    LINE_REGEX_PREFILTER_DISABLED_FOR_TEST.with(|c| c.get())
}

#[cfg(test)]
pub(crate) fn set_line_regex_prefilter_disabled_for_test(disabled: bool) {
    LINE_REGEX_PREFILTER_DISABLED_FOR_TEST.with(|c| c.set(disabled));
}

fn line_regex_scan_worker_threads(candidate_count: usize) -> usize {
    if candidate_count < LINE_REGEX_PARALLEL_SCAN_MIN_FILES {
        return 1;
    }
    let available_threads = std::thread::available_parallelism()
        .map(|threads| threads.get())
        .unwrap_or(1);
    available_threads.min(LINE_REGEX_PARALLEL_SCAN_MAX_THREADS)
}

fn scan_line_regex_file(
    file_path: &str,
    compiled: &[regex::Regex],
) -> LineRegexFileScanOutput {
    let mut output = LineRegexFileScanOutput::default();
    output.counters.files_visited = 1;

    let read_start = Instant::now();
    let content = match read_file_lossy(std::path::Path::new(file_path)) {
        Ok((content, _lossy)) => content,
        Err(_) => return output,
    };
    output.timings.read_duration = read_start.elapsed();
    output.counters.files_read = 1;
    output.counters.bytes_read = content.len();

    output.counters.whole_file_precheck_files = 1;
    let precheck_start = Instant::now();
    let any_pattern_matches = compiled.iter().any(|regex| regex.is_match(&content));
    output.timings.whole_file_precheck_duration = precheck_start.elapsed();
    if !any_pattern_matches {
        return output;
    }
    output.counters.whole_file_precheck_matched_files = 1;
    output.counters.line_eval_files = 1;

    for (pattern_index, regex) in compiled.iter().enumerate() {
        let line_eval_start = Instant::now();
        let mut matching_lines: Vec<u32> = Vec::new();
        for (line_number, line) in content.lines().enumerate() {
            output.counters.line_eval_lines = output.counters.line_eval_lines.saturating_add(1);
            if regex.is_match(line) {
                matching_lines.push((line_number + 1) as u32);
            }
        }
        output.timings.line_eval_duration += line_eval_start.elapsed();

        let match_bookkeeping_start = Instant::now();
        if !matching_lines.is_empty() {
            output.matched_lines_by_pattern.push((pattern_index, matching_lines));
        }
        output.timings.match_bookkeeping_duration += match_bookkeeping_start.elapsed();
    }

    if !output.matched_lines_by_pattern.is_empty() {
        output.path = Some(file_path.to_string());
    }

    output
}

#[derive(Debug)]
struct LineRegexScanPlan {
    scheduled_file_ids: Vec<u32>,
    scope_files: usize,
    prefilter_files_global: Option<usize>,
    prefilter_files_in_scope: Option<usize>,
}

impl LineRegexScanPlan {
    fn build(scope: &ResolvedFileScope, candidate_file_ids: Option<&HashSet<u32>>) -> Self {
        let scheduled_file_ids = if scope.is_empty() {
            Vec::new()
        } else {
            candidate_file_ids
                .map(|candidates| scope.intersect_candidate_ids(candidates))
                .unwrap_or_else(|| scope.iter_ids().collect())
        };
        Self {
            prefilter_files_global: candidate_file_ids.map(HashSet::len),
            prefilter_files_in_scope: candidate_file_ids.map(|_| scheduled_file_ids.len()),
            scheduled_file_ids,
            scope_files: scope.len(),
        }
    }
}

fn collect_line_regex_scan_outputs(
    index: &ContentIndex,
    plan: &LineRegexScanPlan,
    compiled: &[regex::Regex],
) -> Result<(Vec<LineRegexFileScanOutput>, bool, usize, Duration), String> {
    let worker_threads = line_regex_scan_worker_threads(plan.scheduled_file_ids.len());
    let parallel_scan = worker_threads > 1;
    let scan_start = Instant::now();

    if !parallel_scan {
        let outputs = plan.scheduled_file_ids.iter()
            .map(|&file_id| scan_line_regex_file(&index.files[file_id as usize], compiled))
            .collect();
        return Ok((outputs, false, 1, scan_start.elapsed()));
    }

    let chunk_size = plan.scheduled_file_ids.len().div_ceil(worker_threads);
    let mut outputs: Vec<LineRegexFileScanOutput> =
        Vec::with_capacity(plan.scheduled_file_ids.len());
    let mut worker_panicked = false;

    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for file_id_chunk in plan.scheduled_file_ids.chunks(chunk_size) {
            handles.push(scope.spawn(move || {
                file_id_chunk.iter()
                    .map(|&file_id| {
                        scan_line_regex_file(&index.files[file_id as usize], compiled)
                    })
                    .collect::<Vec<_>>()
            }));
        }

        for handle in handles {
            match handle.join() {
                Ok(mut chunk_outputs) => outputs.append(&mut chunk_outputs),
                Err(_) => worker_panicked = true,
            }
        }
    });

    if worker_panicked {
        return Err("lineRegex parallel scan worker panicked".to_string());
    }

    Ok((outputs, true, worker_threads, scan_start.elapsed()))
}

fn aggregate_line_regex_scan_outputs(
    scan_outputs: Vec<LineRegexFileScanOutput>,
    pattern_count: usize,
    telemetry: &mut LineRegexScanTelemetry,
) -> Vec<HashMap<String, Vec<u32>>> {
    let mut per_pattern_matches: Vec<HashMap<String, Vec<u32>>> = vec![HashMap::new(); pattern_count];
    for output in scan_outputs {
        telemetry.add_file_scan_output(&output);
        let Some(file_path) = output.path else {
            continue;
        };
        for (pattern_index, matching_lines) in output.matched_lines_by_pattern {
            per_pattern_matches[pattern_index].insert(file_path.clone(), matching_lines);
        }
    }
    per_pattern_matches
}

fn attach_line_regex_content_previews(results: &mut [PhraseFileMatch]) -> bool {
    let mut cache_bytes_used: usize = 0;
    let mut line_content_truncated = false;
    for result in results.iter_mut() {
        let content = match read_file_lossy(std::path::Path::new(&result.file_path)) {
            Ok((content, _lossy)) => content,
            Err(_) => continue,
        };
        if cache_bytes_used.saturating_add(content.len()) > LINE_REGEX_MAX_CONTENT_CACHE_BYTES {
            line_content_truncated = true;
            continue;
        }
        cache_bytes_used = cache_bytes_used.saturating_add(content.len());
        result.content = Some(content);
    }
    line_content_truncated
}

fn handle_line_regex_search_inner(
    ctx: &HandlerContext,
    index: &ContentIndex,
    patterns: Vec<String>,
    params: &GrepSearchParams,
    scope: &ResolvedFileScope,
    prefilter_enabled: bool,
) -> ToolCallResult {
    // `patterns` is supplied by the caller as one regex per array entry
    // (taken verbatim from the `terms` array — literal `,` inside an entry is
    // preserved). Unlike token regex, we do NOT lowercase — user-supplied
    // regex flags (e.g., `(?i)`) control case sensitivity. We also do NOT
    // trim each pattern, because whitespace inside a regex is significant
    // (e.g., `^## ` matches markdown level-2 headings only, NOT `^##` which would
    // also match `^### `).
    let patterns: Vec<String> = patterns
        .into_iter()
        .filter(|pattern| !pattern.is_empty())
        .collect();

    if patterns.is_empty() {
        return ToolCallResult::error("No search patterns provided".to_string());
    }

    // Compile all patterns up-front with multi_line=true so `^` and `$` anchor
    // to line boundaries (not input boundaries). Without this, `^foo` would only
    // match at the very start of the file content, breaking any anchor-based
    // search on multi-line files. user-supplied flags like `(?m)`/`(?s)` still
    // override our defaults.
    //
    // We ALSO enable `crlf(true)`. Without it, `$` in multi-line mode matches
    // only the position before `\n`, NOT before `\r\n` — so the whole-content
    // pre-check (`re.is_match(&content)`) silently rejects CRLF files whose
    // matches end with `}\r\n` and the per-line scan that would have matched
    // never runs. With `crlf(true)`, both `^` and `$` treat `\r\n` as a single
    // line terminator, matching how `str::lines()` splits content for the
    // per-line scan below. Regression test:
    // `tests_line_regex::line_regex_dollar_anchor_crlf_file_matches_closing_brace`.
    let mut scan_telemetry = LineRegexScanTelemetry::default();

    let compile_start = Instant::now();
    let mut compiled: Vec<regex::Regex> = Vec::with_capacity(patterns.len());
    for pattern in &patterns {
        match regex::RegexBuilder::new(pattern)
            .multi_line(true)
            .crlf(true)
            .build()
        {
            Ok(regex) => compiled.push(regex),
            Err(error) => return ToolCallResult::error(format!("Invalid regex '{}': {}", pattern, error)),
        }
    }
    scan_telemetry.compile_duration = compile_start.elapsed();

    // AC-4: literal-trigram prefilter. When enabled and every match needs some
    // word (e.g. `//\s*(TODO|FIXME)` -> `todo` or `fixme`), shrink
    // the file iteration to the trigram-derived candidate set. `None` means
    // "no prefilter" (extraction failed, OR-mode unprefilterable, or short-
    // circuit) — fall back to scanning every file. `_prefilter_info` is
    // captured here for the summary observability added in step 4.
    let literal_prefilter_start = Instant::now();
    let (candidate_file_ids, mut prefilter_info): (Option<HashSet<u32>>, LiteralPrefilterInfo) =
        if prefilter_enabled {
            compute_literal_prefilter(index, &patterns, params.mode_and, scope.len())
        } else {
            (
                None,
                LiteralPrefilterInfo {
                    total_files: index.files.len(),
                    reason: Some("prefilter disabled by caller".into()),
                    ..LiteralPrefilterInfo::default()
                },
            )
        };
    scan_telemetry.literal_prefilter_duration = literal_prefilter_start.elapsed();

    // Scope-aware counters: when any `dir`/`file`/`ext`/`exclude*` filter is
    // set, do a single pass over `index.files` and count (a) how many files
    // survive scope without the prefilter, and (b) how many candidate-set
    // files survive scope. Both numbers are emitted as
    // `summary.literalPrefilter.{total,candidate}FilesAfterScope` so callers
    // can distinguish "prefilter narrowed" from "scope narrowed". Without
    // this, scoped queries on a 60k-file index always reported the same
    // global counts, which is the cognitive trap that motivated the
    // alternation-split advisory revert.
    let scope_count_start = Instant::now();
    let scan_plan = LineRegexScanPlan::build(scope, candidate_file_ids.as_ref());
    if !scope.is_all() {
        prefilter_info.total_files_after_scope = Some(scan_plan.scope_files);
        prefilter_info.candidate_files_after_scope = scan_plan.prefilter_files_in_scope;
    }
    if let Some(prefilter_files_global) = scan_plan.prefilter_files_global {
        prefilter_info.candidate_files = prefilter_files_global;
    }
    scan_telemetry.scope_count_duration = scope_count_start.elapsed();
    scan_telemetry.files_considered = scope.total_files();
    scan_telemetry.scope_files = scan_plan.scope_files;
    scan_telemetry.scheduled_files = scan_plan.scheduled_file_ids.len();
    scan_telemetry.files_skipped_by_scope = scope.skipped_by_scope();
    scan_telemetry.files_skipped_by_prefilter = scan_plan
        .scope_files
        .saturating_sub(scan_plan.scheduled_file_ids.len());

    let (scan_outputs, parallel_scan, worker_threads, scan_duration) = match collect_line_regex_scan_outputs(
        index,
        &scan_plan,
        &compiled,
    ) {
        Ok(scan_result) => scan_result,
        Err(error) => return ToolCallResult::error(error),
    };
    scan_telemetry.parallel_scan = parallel_scan;
    scan_telemetry.worker_threads = worker_threads;
    scan_telemetry.scan_duration = scan_duration;

    let per_pattern_matches = aggregate_line_regex_scan_outputs(
        scan_outputs,
        patterns.len(),
        &mut scan_telemetry,
    );

    // Merge per-pattern matches with OR or AND semantics.
    let merge_start = Instant::now();
    let merged_files: HashMap<String, Vec<u32>> = if params.mode_and {
        // Files appearing in ALL pattern result sets.
        let mut common: Option<HashSet<String>> = None;
        for pattern_matches in &per_pattern_matches {
            let files: HashSet<String> = pattern_matches.keys().cloned().collect();
            common = Some(match common {
                None => files,
                Some(prev) => prev.intersection(&files).cloned().collect(),
            });
        }
        let common = common.unwrap_or_default();
        let mut merged: HashMap<String, Vec<u32>> = HashMap::new();
        for pattern_matches in &per_pattern_matches {
            for (path, lines) in pattern_matches {
                if common.contains(path) {
                    merged.entry(path.clone()).or_default().extend_from_slice(lines);
                }
            }
        }
        merged
    } else {
        // OR: union of all files.
        let mut merged: HashMap<String, Vec<u32>> = HashMap::new();
        for pattern_matches in &per_pattern_matches {
            for (path, lines) in pattern_matches {
                merged.entry(path.clone()).or_default().extend_from_slice(lines);
            }
        }
        merged
    };

    scan_telemetry.merge_duration = merge_start.elapsed();

    // Sort/dedup line numbers per file.
    let sort_dedup_start = Instant::now();
    let mut results: Vec<PhraseFileMatch> = merged_files.into_iter()
        .map(|(file_path, mut lines)| {
            lines.sort();
            lines.dedup();
            PhraseFileMatch { file_path, lines, content: None }
        })
        .collect();
    scan_telemetry.sort_dedup_duration = sort_dedup_start.elapsed();

    let rank_truncate_start = Instant::now();
    let total_files = results.len();
    scan_telemetry.matched_files = total_files;
    let total_occurrences: usize = results.iter().map(|result| result.lines.len()).sum();

    // Sort by occurrences descending (most matches first), like phrase search.
    // Tie-break by file path ascending for deterministic truncated output.
    results.sort_by(|left, right| {
        right.lines.len()
            .cmp(&left.lines.len())
            .then_with(|| left.file_path.cmp(&right.file_path))
    });

    let page = if params.count_only || params.invert {
        None
    } else {
        match paginate_grep_results(&mut results, &params.page_request, params.max_results) {
            Ok(page) => Some(page),
            Err(error) => return error,
        }
    };
    scan_telemetry.rank_truncate_duration = rank_truncate_start.elapsed();

    let search_elapsed = params.search_start.elapsed();
    let search_mode = if params.mode_and { "lineRegex-and" } else { "lineRegex" };

    let terms_value = json!(patterns);

    if params.count_only {
        let response_build_start = Instant::now();
        let mut summary = build_grep_base_summary(
            total_files, total_occurrences, &terms_value, search_mode,
            index, search_elapsed, ctx, true, params.lock_wait_ms,
        );
        apply_dir_auto_converted_note(&mut summary, params);
        scan_telemetry.response_build_duration = response_build_start.elapsed();
        let response_finalize_start = Instant::now();
        let total_elapsed_ms = params.search_start.elapsed().as_millis() as u64;
        let summary_json = finalize_line_regex_summary(
            &mut summary,
            &prefilter_info,
            &mut scan_telemetry,
            total_elapsed_ms,
            search_mode,
        );
        let summary_value = serde_json::from_str::<Value>(&summary_json).unwrap_or(summary);
        let result_status = build_grep_result_status(0, 0, total_files, total_occurrences, true);
        let candidate_files = prefilter_info
            .candidate_files_after_scope
            .or(if prefilter_info.used { Some(prefilter_info.candidate_files) } else { prefilter_info.total_files_after_scope });
        let execution = build_grep_execution(
            params,
            search_mode,
            prefilter_info.reason.as_deref(),
            prefilter_info.used,
            candidate_files,
            Some(scan_telemetry.files_visited),
        );
        let output = finalize_grep_output(
            json!({ "summary": summary_value }),
            result_status,
            execution,
            &terms_value,
            params,
        );
        scan_telemetry.response_finalize_duration = response_finalize_start.elapsed();
        let response = replace_response_finalize_placeholder(
            json_to_string(&output),
            scan_telemetry.response_finalize_ms(),
        );
        let total_elapsed_ms = params.search_start.elapsed().as_millis() as u64;
        let response = replace_perf_hint_placeholder(
            response,
            final_line_regex_perf_hint(
                search_mode,
                total_elapsed_ms,
                &prefilter_info,
                &scan_telemetry,
            ),
        );
        return ToolCallResult::success(response);
    }

    let response_build_start = Instant::now();
    let line_content_truncated = if params.show_lines && !params.files_only {
        attach_line_regex_content_previews(&mut results)
    } else {
        false
    };
    let files_json: Vec<Value> = results.iter().map(|result| {
        let mut file_obj = if params.files_only {
            json!({
                "path": result.file_path,
                "occurrences": result.lines.len(),
            })
        } else {
            json!({
                "path": result.file_path,
                "occurrences": result.lines.len(),
                "lines": result.lines,
            })
        };
        if params.show_lines && !params.files_only
            && let Some(ref content) = result.content {
                file_obj["lineContent"] = build_line_content_from_matches(content, &result.lines, params.context_lines);
            }
        file_obj
    }).collect();

    let mut summary = build_grep_base_summary(
        total_files, total_occurrences, &terms_value, search_mode,
        index, search_elapsed, ctx, true, params.lock_wait_ms,
    );
    apply_dir_auto_converted_note(&mut summary, params);
    if line_content_truncated {
        // MINOR-23: tell the client that lineContent previews are partial.
        // The matched line *numbers* are complete; only `lineContent` arrays
        // for some files are absent because the cache budget was exceeded.
        if let Some(obj) = summary.as_object_mut() {
            obj.insert(
                "lineContentTruncated".into(),
                json!(true),
            );
            obj.insert(
                "lineContentTruncationReason".into(),
                json!(format!(
                    "showLines content cache exceeded {} MiB cap; line numbers are complete but some files lack `lineContent` previews.",
                    LINE_REGEX_MAX_CONTENT_CACHE_BYTES / (1024 * 1024)
                )),
            );
        }
    }
    let returned_occurrences = results.iter().map(|result| result.lines.len()).sum();
    scan_telemetry.response_build_duration = response_build_start.elapsed();
    let response_finalize_start = Instant::now();
    let total_elapsed_ms = params.search_start.elapsed().as_millis() as u64;
    let summary_json = finalize_line_regex_summary(
        &mut summary,
        &prefilter_info,
        &mut scan_telemetry,
        total_elapsed_ms,
        search_mode,
    );
    let summary_value = serde_json::from_str::<Value>(&summary_json).unwrap_or(summary);
    let result_status = build_grep_result_status(
        results.len(),
        returned_occurrences,
        total_files,
        total_occurrences,
        false,
    );
    let candidate_files = prefilter_info
        .candidate_files_after_scope
        .or(if prefilter_info.used { Some(prefilter_info.candidate_files) } else { prefilter_info.total_files_after_scope });
    let execution = build_grep_execution(
        params,
        search_mode,
        prefilter_info.reason.as_deref(),
        prefilter_info.used,
        candidate_files,
        Some(scan_telemetry.files_visited),
    );
    let output = finalize_grep_output(
        json!({
            "files": files_json,
            "summary": summary_value,
        }),
        result_status,
        execution,
        &terms_value,
        params,
    );
    scan_telemetry.response_finalize_duration = response_finalize_start.elapsed();
    let response = replace_response_finalize_placeholder(
        json_to_string(&output),
        scan_telemetry.response_finalize_ms(),
    );
    let total_elapsed_ms = params.search_start.elapsed().as_millis() as u64;
    let response = replace_perf_hint_placeholder(
        response,
        final_line_regex_perf_hint(
            search_mode,
            total_elapsed_ms,
            &prefilter_info,
            &scan_telemetry,
        ),
    );

    finish_grep_page(
        ToolCallResult::success(response),
        page.as_ref(),
        &params.page_request,
    )
}

/// Merge phrase results with OR semantics: union of all files.
/// If the same file appears in multiple phrase results, lines are merged and deduplicated.
fn merge_phrase_results_or(per_phrase: Vec<Vec<PhraseFileMatch>>) -> Vec<PhraseFileMatch> {
    let mut file_map: HashMap<String, PhraseFileMatch> = HashMap::new();
    for results in per_phrase {
        for m in results {
            let entry = file_map.entry(m.file_path.clone()).or_insert(PhraseFileMatch {
                file_path: m.file_path.clone(),
                lines: Vec::new(),
                content: None,
            });
            entry.lines.extend_from_slice(&m.lines);
            // Keep content if available (for show_lines)
            if entry.content.is_none() && m.content.is_some() {
                entry.content = m.content;
            }
        }
    }
    for entry in file_map.values_mut() {
        entry.lines.sort();
        entry.lines.dedup();
    }
    file_map.into_values().collect()
}

/// Merge phrase results with AND semantics: only files appearing in ALL phrase results.
fn merge_phrase_results_and(per_phrase: Vec<Vec<PhraseFileMatch>>) -> Vec<PhraseFileMatch> {
    if per_phrase.is_empty() {
        return Vec::new();
    }
    // Intersect file paths across all phrase results
    let mut common_files: HashSet<String> = per_phrase[0].iter()
        .map(|m| m.file_path.clone())
        .collect();
    for results in &per_phrase[1..] {
        let phrase_files: HashSet<String> = results.iter()
            .map(|m| m.file_path.clone())
            .collect();
        common_files = common_files.intersection(&phrase_files).cloned().collect();
    }
    // Build merged results for common files only
    let mut file_map: HashMap<String, PhraseFileMatch> = HashMap::new();
    for results in per_phrase {
        for m in results {
            if common_files.contains(&m.file_path) {
                let entry = file_map.entry(m.file_path.clone()).or_insert(PhraseFileMatch {
                    file_path: m.file_path.clone(),
                    lines: Vec::new(),
                    content: None,
                });
                entry.lines.extend_from_slice(&m.lines);
                if entry.content.is_none() && m.content.is_some() {
                    entry.content = m.content;
                }
            }
        }
    }
    for entry in file_map.values_mut() {
        entry.lines.sort();
        entry.lines.dedup();
    }
    file_map.into_values().collect()
}

#[cfg(test)]
#[path = "grep_tests.rs"]
mod grep_extracted_tests;

#[cfg(test)]
#[path = "grep_tests_additional.rs"]
mod grep_additional_tests;
