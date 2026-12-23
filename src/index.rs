//! Index storage: save/load/build for FileIndex and ContentIndex.

use std::collections::HashMap;
use std::fs;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ignore::WalkBuilder;
use tracing::{info, warn};

use crate::error::SearchError;
use code_xray::{canonicalize_or_warn, clean_path, extract_semantic_prefix, generate_trigrams, path_eq, read_file_lossy, stable_hash, tokenize, ContentIndex, ContentIndexHead, FileEntry, FileIndex, Posting, TrigramIndex, CONTENT_INDEX_VERSION, FILE_INDEX_VERSION};

use crate::{ContentIndexArgs, IndexArgs};

// ─── Windows FFI bindings (shared by log_memory + get_process_memory_info) ───

#[cfg(target_os = "windows")]
mod win_ffi {
    /// Windows process memory counters, matching PROCESS_MEMORY_COUNTERS from psapi.h.
    #[repr(C)]
    #[allow(non_snake_case)]
    pub(super) struct ProcessMemoryCounters {
        pub cb: u32,
        pub PageFaultCount: u32,
        pub PeakWorkingSetSize: usize,
        pub WorkingSetSize: usize,
        pub QuotaPeakPagedPoolUsage: usize,
        pub QuotaPagedPoolUsage: usize,
        pub QuotaPeakNonPagedPoolUsage: usize,
        pub QuotaNonPagedPoolUsage: usize,
        pub PagefileUsage: usize,
        pub PeakPagefileUsage: usize,
    }

    unsafe extern "system" {
        pub(super) fn GetCurrentProcess() -> isize;
        pub(super) fn K32GetProcessMemoryInfo(
            process: isize,
            ppsmemCounters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }
}

// ─── Debug logging (memory diagnostics + MCP request/response traces) ────

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// Whether debug logging is enabled (fast check via AtomicBool).
static DEBUG_LOG_ENABLED: AtomicBool = AtomicBool::new(false);

/// Path to the .debug.log file (set once by `enable_debug_log`).
static DEBUG_LOG_PATH: OnceLock<PathBuf> = OnceLock::new();

/// Startup timestamp for relative timing in log entries.
static DEBUG_LOG_START: OnceLock<Instant> = OnceLock::new();

/// Compute the per-server debug log file path.
/// Uses the same semantic prefix + hash naming as index files.
pub fn debug_log_path_for(index_base: &std::path::Path, server_dir: &str) -> PathBuf {
    let canonical = canonicalize_or_warn(server_dir);
    let hash = stable_hash(&[canonical.to_string_lossy().as_bytes()]);
    let prefix = extract_semantic_prefix(&canonical);
    index_base.join(format!("{}_{:08x}.debug.log", prefix, hash as u32))
}

/// Error returned when the debug-log file cannot be initialized.
/// Carries the final target path so startup diagnostics can name the exact file.
#[derive(Debug)]
pub struct DebugLogInitError {
    path: PathBuf,
    source: std::io::Error,
}

impl DebugLogInitError {
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn source(&self) -> &std::io::Error {
        &self.source
    }
}

/// Create/truncate a per-server `.debug.log` and write its header.
/// This is the testable filesystem boundary and does not touch global debug state.
pub fn create_debug_log_file(index_base: &std::path::Path, server_dir: &str) -> Result<PathBuf, DebugLogInitError> {
    let log_path = debug_log_path_for(index_base, server_dir);
    fs::create_dir_all(index_base).map_err(|source| DebugLogInitError {
        path: log_path.clone(),
        source,
    })?;

    let mut f = fs::File::create(&log_path).map_err(|source| DebugLogInitError {
        path: log_path.clone(),
        source,
    })?;
    writeln!(f,
        "{:>8} | {:>8} | {:>8} | {:>8} | label",
        "elapsed", "WS_MB", "Peak_MB", "Commit_MB"
    ).map_err(|source| DebugLogInitError {
        path: log_path.clone(),
        source,
    })?;
    writeln!(f, "{}", "-".repeat(70)).map_err(|source| DebugLogInitError {
        path: log_path.clone(),
        source,
    })?;

    Ok(log_path)
}

/// Enable debug logging: creates/truncates the log file and sets the global enable flag.
///
/// The log filename uses the same semantic prefix as index files (e.g.,
/// `repos_<repo>_<hash>.debug.log`) so multiple servers don't overwrite
/// each other's logs.
///
/// Debug logging is best-effort for MCP startup: if the file cannot be created,
/// the server keeps running, emits a stderr diagnostic, and leaves logging disabled.
/// Repeated calls keep the first initialized log file because the global state is single-use.
/// Must be called once at startup before any `log_memory()` / `log_request()` / `log_response()` calls.
pub fn enable_debug_log(index_base: &std::path::Path, server_dir: &str) {
    if let Some(path) = DEBUG_LOG_PATH.get() {
        eprintln!("[debug-log] Already enabled, writing to {}", path.display());
        return;
    }

    let log_path = match create_debug_log_file(index_base, server_dir) {
        Ok(path) => path,
        Err(err) => {
            // Debug logging is optional; never fail MCP startup because diagnostics cannot be written.
            eprintln!("[debug-log] Disabled; failed to create {}: {}", err.path().display(), err.source());
            return;
        }
    };

    if DEBUG_LOG_PATH.set(log_path.clone()).is_err() {
        if let Some(path) = DEBUG_LOG_PATH.get() {
            eprintln!("[debug-log] Already enabled, writing to {}", path.display());
        }
        return;
    }
    let _ = DEBUG_LOG_START.set(Instant::now());
    DEBUG_LOG_ENABLED.store(true, Ordering::Release);

    eprintln!("[debug-log] Enabled, writing to {}", log_path.display());
}

/// Generate ISO 8601 UTC timestamp from SystemTime (no chrono dependency).
/// Format: "2026-02-24T09:28:20Z"
pub fn format_utc_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    // Howard Hinnant civil date algorithm
    let s = (secs % 86400) as u32;
    let z = (secs / 86400) as i64 + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y, m, d, s / 3600, (s % 3600) / 60, s % 60)
}

/// Append a line to the debug log file. Shared by log_memory, protocol trace, and tool REQ/RESP logs.
fn append_to_debug_log(line: &str) {
    if let Some(path) = DEBUG_LOG_PATH.get()
        && let Ok(mut f) = fs::OpenOptions::new().append(true).open(path) {
            let _ = writeln!(f, "{}", line);
        }
}

fn debug_elapsed_secs() -> f64 {
    DEBUG_LOG_START
        .get()
        .map(|s| s.elapsed().as_secs_f64())
        .unwrap_or(0.0)
}

pub fn debug_elapsed_ms() -> Option<f64> {
    DEBUG_LOG_START
        .get()
        .map(|s| s.elapsed().as_secs_f64() * 1000.0)
}

pub fn format_duration_ms(duration: Duration) -> String {
    format!("{:.1}", duration.as_secs_f64() * 1000.0)
}

pub fn format_debug_path(path: &std::path::Path) -> String {
    if let Some(debug_dir) = DEBUG_LOG_PATH.get().and_then(|path| path.parent())
        && let Ok(relative) = path.strip_prefix(debug_dir) {
            return clean_path(&relative.to_string_lossy());
        }

    path.file_name()
        .map(|name| clean_path(&name.to_string_lossy()))
        .unwrap_or_else(|| "<unknown>".to_string())
}

fn format_phase_fields(fields: &[(&str, String)]) -> String {
    fields
        .iter()
        .map(|(key, value)| {
            let value = value.replace('\r', "\\r").replace('\n', "\\n");
            format!("{}={}", key, value)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn debug_log_enabled() -> bool {
    DEBUG_LOG_ENABLED.load(Ordering::Acquire)
}

pub fn log_phase(label: &str, fields: &[(&str, String)]) {
    if !DEBUG_LOG_ENABLED.load(Ordering::Acquire) {
        return;
    }

    let details = format_phase_fields(fields);
    let line = if details.is_empty() {
        format!("{:8.2} | PHASE | {}", debug_elapsed_secs(), label)
    } else {
        format!("{:8.2} | PHASE | {} | {}", debug_elapsed_secs(), label, details)
    };
    eprintln!("[debug-log] {}", line);
    append_to_debug_log(&line);
}

fn format_protocol_event_line(event: &str, fields: &[(&str, String)]) -> String {
    let details = format_phase_fields(fields);
    if details.is_empty() {
        format!("{} | PROTO | {}", format_utc_timestamp(), event)
    } else {
        format!("{} | PROTO | {} | {}", format_utc_timestamp(), event, details)
    }
}

/// Log an MCP protocol lifecycle event to the debug log file.
/// No-op when `--debug-log` is not passed.
pub fn log_protocol_event(event: &str, fields: &[(&str, String)]) {
    if !DEBUG_LOG_ENABLED.load(Ordering::Acquire) {
        return;
    }

    let line = format_protocol_event_line(event, fields);
    eprintln!("[debug-log] {}", line);
    append_to_debug_log(&line);
}

/// Log an MCP tool request to the debug log file.
/// Format: "2026-02-24T09:28:20Z | REQ  | xray_grep | {"terms":"HttpClient","ext":"cs"}"
/// No-op when `--debug-log` is not passed (single AtomicBool check).
pub fn log_request(tool: &str, args: &str) {
    if !DEBUG_LOG_ENABLED.load(Ordering::Acquire) {
        return;
    }
    let line = format!("{} | REQ  | {} | {}", format_utc_timestamp(), tool, args);
    eprintln!("[debug-log] {}", line);
    append_to_debug_log(&line);
}

/// Log an MCP tool response to the debug log file.
/// Format: "2026-02-24T09:28:20Z | RESP | xray_grep | 12.3ms | 4.2KB | WS=350.1MB"
/// followed by the full response body on the next line.
/// No-op when `--debug-log` is not passed (single AtomicBool check).
pub fn log_response(tool: &str, elapsed_ms: f64, response_bytes: usize, response_body: &str) {
    if !DEBUG_LOG_ENABLED.load(Ordering::Acquire) {
        return;
    }
    let ws_mb = {
        let info = get_process_memory_info();
        info["workingSetMB"].as_f64().map(|v| format!("WS={:.1}MB", v)).unwrap_or_default()
    };
    let line = format!("{} | RESP | {} | {:.1}ms | {:.1}KB | {}",
        format_utc_timestamp(), tool, elapsed_ms,
        response_bytes as f64 / 1024.0, ws_mb);
    eprintln!("[debug-log] {}", line);
    append_to_debug_log(&line);
    // Log full response body
    append_to_debug_log(response_body);
}

/// Query Windows process memory counters via FFI.
///
/// Returns `None` if the FFI call fails. Shared by [`log_memory()`] and
/// [`get_process_memory_info()`] to avoid duplicating the 15-line init + call block.
#[cfg(target_os = "windows")]
fn get_pmc() -> Option<win_ffi::ProcessMemoryCounters> {
    let mut pmc = win_ffi::ProcessMemoryCounters {
        cb: std::mem::size_of::<win_ffi::ProcessMemoryCounters>() as u32,
        PageFaultCount: 0,
        PeakWorkingSetSize: 0,
        WorkingSetSize: 0,
        QuotaPeakPagedPoolUsage: 0,
        QuotaPagedPoolUsage: 0,
        QuotaPeakNonPagedPoolUsage: 0,
        QuotaNonPagedPoolUsage: 0,
        PagefileUsage: 0,
        PeakPagefileUsage: 0,
    };

    // SAFETY: GetCurrentProcess() returns a pseudo-handle (-1) that is always valid
    // and does not need to be closed. K32GetProcessMemoryInfo is safe to call with
    // a correctly-laid-out #[repr(C)] ProcessMemoryCounters struct initialized to zero,
    // with cb set to the struct size. The function only writes within the struct bounds.
    let ok = unsafe {
        win_ffi::K32GetProcessMemoryInfo(win_ffi::GetCurrentProcess(), &mut pmc, pmc.cb)
    };

    if ok == 0 { None } else { Some(pmc) }
}

/// Log current process memory metrics (Working Set, Peak WS, Commit) to the debug log file.
///
/// When `--debug-log` is not passed, this is a fast no-op (single AtomicBool check).
/// On non-Windows platforms, this is always a no-op.
#[cfg(target_os = "windows")]
pub fn log_memory(label: &str) {
    if !DEBUG_LOG_ENABLED.load(Ordering::Acquire) {
        return;
    }

    let Some(pmc) = get_pmc() else { return };

    let ws_mb = pmc.WorkingSetSize as f64 / 1_048_576.0;
    let peak_mb = pmc.PeakWorkingSetSize as f64 / 1_048_576.0;
    let commit_mb = pmc.PagefileUsage as f64 / 1_048_576.0;

    let elapsed = DEBUG_LOG_START
        .get()
        .map(|s| s.elapsed().as_secs_f64())
        .unwrap_or(0.0);

    let line = format!(
        "{:8.2} | {:8.1} | {:8.1} | {:8.1} | {}",
        elapsed, ws_mb, peak_mb, commit_mb, label
    );

    // Print to stderr
    eprintln!("[memory] {}", line);

    // Append to debug log file
    append_to_debug_log(&line);
}

/// Log current process memory metrics — no-op on non-Windows platforms.
#[cfg(not(target_os = "windows"))]
pub fn log_memory(_label: &str) {
    // No-op on non-Windows
}

/// Get current process memory info as a JSON object.
/// Returns Working Set, Peak WS, and Commit in MB.
/// On non-Windows, returns an empty object.
#[cfg(target_os = "windows")]
pub fn get_process_memory_info() -> serde_json::Value {
    let Some(pmc) = get_pmc() else {
        return serde_json::json!({});
    };

    let round1 = |v: f64| (v * 10.0).round() / 10.0;
    serde_json::json!({
        "workingSetMB": round1(pmc.WorkingSetSize as f64 / 1_048_576.0),
        "peakWorkingSetMB": round1(pmc.PeakWorkingSetSize as f64 / 1_048_576.0),
        "commitMB": round1(pmc.PagefileUsage as f64 / 1_048_576.0),
    })
}

/// Get current process memory info — returns empty object on non-Windows.
#[cfg(not(target_os = "windows"))]
pub fn get_process_memory_info() -> serde_json::Value {
    serde_json::json!({})
}

/// Force mimalloc to collect and decommit all freed segments.
/// This prevents abandoned thread heaps from inflating Working Set
/// after the build+drop+reload pattern.
pub fn force_mimalloc_collect() {
    unsafe extern "C" {
        fn mi_collect(force: bool);
    }
    // SAFETY: mi_collect(true) is an idempotent operation that triggers garbage collection
    // in the mimalloc allocator. It is safe to call at any time — mimalloc guarantees
    // thread-safety for mi_collect. Our global allocator is mimalloc (#[global_allocator]),
    // so the allocator is initialized before any code runs.
    unsafe { mi_collect(true); }
}

/// Estimate the in-memory size of a ContentIndex.
/// Returns a JSON object with per-component MB estimates.
pub fn estimate_content_index_memory(idx: &ContentIndex) -> serde_json::Value {
    let round1 = |v: f64| (v * 10.0).round() / 10.0;

    // Sample average key length from first 1000 tokens
    let sample_size = idx.index.len().min(1000);
    let avg_key_len = if sample_size > 0 {
        let total_key_bytes: usize = idx.index.keys().take(sample_size).map(|k| k.len()).sum();
        total_key_bytes as f64 / sample_size as f64
    } else {
        8.0
    };

    // Count total postings and estimate average lines per posting
    let mut total_postings: usize = 0;
    let mut total_lines: usize = 0;
    let posting_sample = idx.index.values().take(1000);
    for postings in posting_sample {
        for p in postings {
            total_postings += 1;
            total_lines += p.lines.len();
        }
    }
    let avg_lines = if total_postings > 0 {
        total_lines as f64 / total_postings as f64
    } else {
        1.0
    };

    // Single full pass: count total postings AND build a posting-length
    // histogram for SmallVec<[u32; N]> inline-capacity sizing (T3 of
    // user-stories/user-story_xray-content-index-ram-investigation_2026-05-02.md).
    // Buckets: 1, 2, 3..=4, 5..=8, 9.. — chosen to drive C1 inline capacity.
    let mut full_total_postings: usize = 0;
    let mut hist_1: u64 = 0;
    let mut hist_2: u64 = 0;
    let mut hist_3_4: u64 = 0;
    let mut hist_5_8: u64 = 0;
    let mut hist_9_plus: u64 = 0;
    for postings in idx.index.values() {
        full_total_postings += postings.len();
        for p in postings {
            match p.lines.len() {
                0 | 1 => hist_1 += 1,
                2 => hist_2 += 1,
                3..=4 => hist_3_4 += 1,
                5..=8 => hist_5_8 += 1,
                _ => hist_9_plus += 1,
            }
        }
    }

    // Inverted index estimate (realistic coefficients):
    // Each HashMap entry: ~120 bytes overhead (bucket + hash + metadata + alignment padding)
    // + key String (24 stack + avg_len heap + 32 allocator overhead)
    // + Vec<Posting> (24 stack + postings)
    // Each Posting: 4 (file_id) + 24 (Vec<u32> header) + lines * 4
    //   + 32 (allocator overhead for each Vec<u32> heap allocation)
    let per_entry = 120.0 + 24.0 + avg_key_len + 32.0 + 24.0;
    let per_posting = 28.0 + avg_lines * 4.0 + 32.0; // +32 for Vec<u32> allocator overhead
    let inverted_mb = (idx.index.len() as f64 * per_entry + full_total_postings as f64 * per_posting) / 1_048_576.0;

    // Trigram tokens estimate
    let tri_sample_size = idx.trigram.tokens.len().min(1000);
    let avg_token_len = if tri_sample_size > 0 {
        let total: usize = idx.trigram.tokens.iter().take(tri_sample_size).map(|t| t.len()).sum();
        total as f64 / tri_sample_size as f64
    } else {
        8.0
    };
    let trigram_tokens_mb = idx.trigram.tokens.len() as f64 * (24.0 + avg_token_len) / 1_048_576.0;

    // Trigram map estimate
    let total_tri_postings: usize = idx.trigram.trigram_map.values().map(|v| v.len()).sum();
    let trigram_map_mb = (idx.trigram.trigram_map.len() as f64 * 80.0 + total_tri_postings as f64 * 4.0) / 1_048_576.0;

    // Files estimate. `idx.files` is an append-only file_id allocator: removed
    // entries are tombstoned via `String::clear()` but the slot AND its String
    // capacity are retained for file_id stability. So the actual memory cost is
    // proportional to `files.len()` (allocator capacity), NOT `live_file_count()`.
    // Average length is sampled from live (non-empty) paths only — tombstoned
    // slots have len()==0 but their original capacity is unchanged, so we use
    // the live average as a reasonable proxy for the retained capacity.
    let live_files = idx.live_file_count();
    let avg_file_path_len = {
        let mut sum = 0usize;
        let mut taken = 0usize;
        for f in idx.files.iter().filter(|s| !s.is_empty()) {
            sum += f.len();
            taken += 1;
            if taken >= 1000 { break; }
        }
        if taken > 0 { sum as f64 / taken as f64 } else { 50.0 }
    };
    let files_mb = idx.files.len() as f64 * (24.0 + avg_file_path_len) / 1_048_576.0;

    // Allocator overhead: mimalloc/jemalloc typically adds 15-25% fragmentation
    let data_mb = inverted_mb + trigram_tokens_mb + trigram_map_mb + files_mb;
    let allocator_overhead_mb = data_mb * 0.20; // 20% estimate
    let total_mb = data_mb + allocator_overhead_mb;

    serde_json::json!({
        "invertedIndexMB": round1(inverted_mb),
        "trigramTokensMB": round1(trigram_tokens_mb),
        "trigramMapMB": round1(trigram_map_mb),
        "filesMB": round1(files_mb),
        "allocatorOverheadMB": round1(allocator_overhead_mb),
        "totalEstimateMB": round1(total_mb),
        "uniqueTokens": idx.index.len(),
        "totalPostings": full_total_postings,
        "trigramCount": idx.trigram.trigram_map.len(),
        "fileCount": live_files,
        // Posting-length distribution. Used to size SmallVec inline capacity
        // for the C1 candidate in the RAM investigation story. Sum equals
        // totalPostings; percentages are caller's job (keeps schema stable).
        "postingLengthHistogram": {
            "len1": hist_1,
            "len2": hist_2,
            "len3to4": hist_3_4,
            "len5to8": hist_5_8,
            "len9plus": hist_9_plus,
        },
    })
}

/// Estimate the in-memory size of a DefinitionIndex.
/// Returns a JSON object with per-component MB estimates.
pub fn estimate_definition_index_memory(idx: &crate::definitions::DefinitionIndex) -> serde_json::Value {
    let round1 = |v: f64| (v * 10.0).round() / 10.0;

    // Each definition: ~280 bytes (name String 24+avg_len+32 allocator, kind, attributes Vec,
    // base_types Vec, parent Option<String>, signature Option<String>, line range, modifiers Vec)
    // Use active count (excludes tombstones from incremental updates)
    let active_defs: usize = idx.file_index.values().map(|v| v.len()).sum();
    let defs_mb = active_defs as f64 * 280.0 / 1_048_576.0;

    // Call sites: ~100 bytes each (method_name String 24+avg+32, receiver Option<String> 24+avg+32,
    // line u32, receiver_is_generic bool, + struct padding)
    let total_calls: usize = idx.method_calls.values().map(|v| v.len()).sum();
    let calls_mb = total_calls as f64 * 100.0 / 1_048_576.0;

    // Files: ~74 bytes avg (24 String header + ~50 avg path length).
    // `idx.files` is an append-only allocator with tombstones (`String::clear()`
    // keeps capacity), so memory cost tracks `files.len()`, not `live_file_count()`.
    // We expose `fileCount: live_files` separately for user-visible stats.
    let live_files = idx.live_file_count();
    let files_mb = idx.files.len() as f64 * 74.0 / 1_048_576.0;

    // Indexes (name_index, kind_index, file_index, etc.):
    // ~120 bytes per HashMap entry + key overhead + Vec<u32> per value
    let index_entries = idx.name_index.len() + idx.kind_index.len() + idx.file_index.len()
        + idx.attribute_index.len() + idx.base_type_index.len() + idx.selector_index.len();
    let indexes_mb = index_entries as f64 * 140.0 / 1_048_576.0;

    // method_calls HashMap overhead (separate from call site data):
    // ~120 bytes per HashMap entry
    let method_calls_overhead_mb = idx.method_calls.len() as f64 * 120.0 / 1_048_576.0;

    // Code stats: ~64 bytes each + HashMap entry overhead
    let stats_mb = idx.code_stats.len() as f64 * (64.0 + 120.0) / 1_048_576.0;

    // Allocator overhead: 15-25% fragmentation
    let data_mb = defs_mb + calls_mb + files_mb + indexes_mb + method_calls_overhead_mb + stats_mb;
    let allocator_overhead_mb = data_mb * 0.20;
    let total_mb = data_mb + allocator_overhead_mb;

    serde_json::json!({
        "definitionsMB": round1(defs_mb),
        "callSitesMB": round1(calls_mb),
        "filesMB": round1(files_mb),
        "indexesMB": round1(indexes_mb),
        "methodCallsOverheadMB": round1(method_calls_overhead_mb),
        "codeStatsMB": round1(stats_mb),
        "allocatorOverheadMB": round1(allocator_overhead_mb),
        "totalEstimateMB": round1(total_mb),
        "definitionCount": active_defs,
        "callSiteCount": total_calls,
        "fileCount": live_files,
        "codeStatsCount": idx.code_stats.len(),
    })
}

/// Estimate the in-memory size of a GitHistoryCache.
/// Returns a JSON object with per-component MB estimates.
pub fn estimate_git_cache_memory(cache: &crate::git::cache::GitHistoryCache) -> serde_json::Value {
    let round1 = |v: f64| (v * 10.0).round() / 10.0;

    // Commits: ~120 bytes each (hash, timestamp, author_id, message interned)
    let commits_mb = cache.commits.len() as f64 * 120.0 / 1_048_576.0;

    // File commits: HashMap<String, Vec<u32>> — path string + vec of commit indices
    let files_mb = cache.file_commits.len() as f64 * 100.0 / 1_048_576.0;

    // Authors: Vec<String> — ~40 bytes each
    let authors_mb = cache.authors.len() as f64 * 40.0 / 1_048_576.0;

    let total_mb = commits_mb + files_mb + authors_mb;

    serde_json::json!({
        "commitsMB": round1(commits_mb),
        "filesMB": round1(files_mb),
        "authorsMB": round1(authors_mb),
        "totalEstimateMB": round1(total_mb),
        "commitCount": cache.commits.len(),
        "fileCount": cache.file_commits.len(),
        "authorCount": cache.authors.len(),
    })
}

// ─── Index metadata sidecar (.meta) ─────────────────────────────────

/// Lightweight metadata saved alongside each index file.
/// Allows `xray info` CLI to display index stats without
/// deserializing the full index (which can be 500+ MB in RAM).
///
/// Written as `<index_file>.meta` (e.g., `prefix_12345678.word-search.meta`).
/// Format: JSON, ~200 bytes per file.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct IndexMeta {
    /// Root directory of the index
    pub root: String,
    /// Timestamp when the index was created (seconds since epoch)
    pub created_at: u64,
    /// Max age in seconds before the index is considered stale (0 = no limit)
    #[serde(default)]
    pub max_age_secs: u64,
    /// Number of files in the index
    #[serde(default)]
    pub files: usize,
    /// File extensions indexed (content + definition only)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<String>,
    /// Type-specific metadata — discriminated by "type" field in JSON
    #[serde(flatten)]
    pub details: IndexDetails,
}

/// Type-specific index metadata, serialized with `"type"` as the JSON discriminator.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
#[serde(tag = "type")]
pub enum IndexDetails {
    /// Content (word-search) index metadata
    #[serde(rename = "content")]
    Content {
        unique_tokens: usize,
        total_tokens: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parse_errors: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lossy_file_count: Option<usize>,
    },
    /// Definition (code-structure) index metadata
    #[serde(rename = "definition")]
    Definition {
        definitions: usize,
        call_sites: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parse_errors: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lossy_file_count: Option<usize>,
    },
    /// File-list index metadata
    #[serde(rename = "file-list")]
    FileList {
        entries: usize,
    },
    /// Git history cache metadata
    #[serde(rename = "git-history")]
    GitHistory {
        commits: usize,
        authors: usize,
        branch: String,
        head_hash: String,
    },
}

/// Save an IndexMeta sidecar file alongside an index file.
/// The sidecar path is `<index_path>.meta`.
/// Errors are logged but do not propagate (sidecar is best-effort).
pub fn save_index_meta(index_path: &std::path::Path, meta: &IndexMeta) {
    let meta_path = meta_path_for(index_path);
    match serde_json::to_string_pretty(meta) {
        Ok(json) => {
            if let Err(e) = fs::write(&meta_path, json) {
                eprintln!("[meta] Warning: failed to write {}: {}", meta_path.display(), e);
            }
        }
        Err(e) => {
            eprintln!("[meta] Warning: failed to serialize meta: {}", e);
        }
    }
}

/// Load an IndexMeta sidecar file. Returns None if not found or invalid.
pub fn load_index_meta(index_path: &std::path::Path) -> Option<IndexMeta> {
    let meta_path = meta_path_for(index_path);
    let json = fs::read_to_string(&meta_path).ok()?;
    serde_json::from_str(&json).ok()
}

/// Compute the sidecar path for a given index file path.
fn meta_path_for(index_path: &std::path::Path) -> PathBuf {
    let mut meta = index_path.as_os_str().to_owned();
    meta.push(".meta");
    PathBuf::from(meta)
}

/// Build IndexMeta for a ContentIndex.
pub fn content_index_meta(idx: &crate::ContentIndex) -> IndexMeta {
    IndexMeta {
        root: idx.root.clone(),
        created_at: idx.created_at,
        max_age_secs: idx.max_age_secs,
        files: idx.live_file_count(),
        extensions: idx.extensions.clone(),
        details: IndexDetails::Content {
            unique_tokens: idx.index.len(),
            total_tokens: idx.total_tokens,
            parse_errors: if idx.read_errors > 0 { Some(idx.read_errors) } else { None },
            lossy_file_count: if idx.lossy_file_count > 0 { Some(idx.lossy_file_count) } else { None },
        },
    }
}

/// Build IndexMeta for a FileIndex.
pub fn file_index_meta(idx: &crate::FileIndex) -> IndexMeta {
    IndexMeta {
        root: idx.root.clone(),
        created_at: idx.created_at,
        max_age_secs: idx.max_age_secs,
        files: 0,
        extensions: Vec::new(),
        details: IndexDetails::FileList {
            entries: idx.entries.len(),
        },
    }
}

/// Build IndexMeta for a DefinitionIndex.
pub fn definition_index_meta(idx: &crate::definitions::DefinitionIndex) -> IndexMeta {
    let call_sites: usize = idx.method_calls.values().map(|v| v.len()).sum();
    let active_defs: usize = idx.file_index.values().map(|v| v.len()).sum();
    IndexMeta {
        root: idx.root.clone(),
        created_at: idx.created_at,
        max_age_secs: 0,
        files: idx.live_file_count(),
        extensions: idx.extensions.clone(),
        details: IndexDetails::Definition {
            definitions: active_defs,
            call_sites,
            parse_errors: if idx.parse_errors > 0 { Some(idx.parse_errors) } else { None },
            lossy_file_count: if idx.lossy_file_count > 0 { Some(idx.lossy_file_count) } else { None },
        },
    }
}

/// Build IndexMeta for a GitHistoryCache.
pub(crate) fn git_cache_meta(cache: &crate::git::cache::GitHistoryCache, root: String) -> IndexMeta {
    IndexMeta {
        root,
        created_at: cache.built_at,
        max_age_secs: 0,
        files: cache.file_commits.len(),
        extensions: Vec::new(),
        details: IndexDetails::GitHistory {
            commits: cache.commits.len(),
            authors: cache.authors.len(),
            branch: cache.branch.clone(),
            head_hash: cache.head_hash.clone(),
        },
    }
}

// ─── Index helpers ───────────────────────────────────────────────────

/// Recover data from a Mutex, handling poisoned state gracefully.
/// If the mutex was poisoned (a thread panicked while holding the lock),
/// logs a warning and recovers the data. This is consistent with the
/// `.lock().unwrap_or_else(|e| e.into_inner())` pattern used throughout.
pub(crate) fn recover_mutex<T>(mutex: std::sync::Mutex<T>, label: &str) -> T {
    match mutex.into_inner() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[WARN] {} mutex was poisoned (a worker thread panicked), recovering data", label);
            e.into_inner()
        }
    }
}

// ─── LZ4 compression helpers ────────────────────────────────────────

/// Magic bytes identifying LZ4-compressed index files.
pub const LZ4_MAGIC: &[u8; 4] = b"LZ4S";

struct TimedReader<R> {
    inner: R,
    read_elapsed: Duration,
    bytes_read: u64,
}

impl<R> TimedReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            read_elapsed: Duration::ZERO,
            bytes_read: 0,
        }
    }

    fn read_elapsed(&self) -> Duration {
        self.read_elapsed
    }

    fn bytes_read(&self) -> u64 {
        self.bytes_read
    }
}

impl<R: Read> Read for TimedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let start = Instant::now();
        let result = self.inner.read(buf);
        self.read_elapsed += start.elapsed();
        if let Ok(bytes_read) = result {
            self.bytes_read += bytes_read as u64;
        }
        result
    }
}


/// Save a serializable value to a file with LZ4 frame compression.
///
/// **Atomic, collision-resistant write:** writes to a per-call unique temp
/// sibling (pid + nanos + counter), then renames over the target. If the
/// process is killed mid-write, the original file remains intact and stale
/// staging files are eventually cleaned up by the OS / next save attempt.
///
/// DEF-S-001 / EDIT-005 / CACHE-008: a deterministic `<file>.tmp` collides
/// when two processes (or two threads) save the same index concurrently
/// (e.g. periodic refresher + manual rebuild, two MCP servers sharing
/// `%LOCALAPPDATA%\xray`). Both `File::create` succeed with O_TRUNC, both
/// write, both rename → silent lost write. Including pid + nanos + counter
/// makes practical collision impossible.
///
/// On Windows `fs::rename` is not strictly atomic (it can fail if the
/// target is held open by another process), but it is crash-safe: if
/// the process dies before rename completes, the old file survives.
pub fn save_compressed<T: serde::Serialize>(path: &std::path::Path, data: &T, label: &str) -> Result<(), SearchError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    let start = Instant::now();

    // Write to a per-call unique temporary file first (atomic-save pattern).
    // Filename pattern matches the one used in `mcp/handlers/edit.rs` and
    // `git/cache.rs`: `.{file}.xray_tmp.{pid}.{nanos}.{counter}`.
    let tmp_path = {
        let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
        let file_name = path.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "index".to_string());
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let counter = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        parent.join(format!(".{file_name}.xray_tmp.{pid}.{nanos}.{counter}"))
    };
    let file = std::fs::File::create(&tmp_path)?;
    let mut writer = BufWriter::new(file);
    writer.write_all(LZ4_MAGIC)?;
    let mut encoder = lz4_flex::frame::FrameEncoder::new(writer);
    bincode::serialize_into(&mut encoder, data)?;
    let mut writer = encoder.finish().map_err(std::io::Error::other)?;
    writer.flush()?;

    let compressed_size = std::fs::metadata(&tmp_path)?.len();

    // Rename over the target — if process dies before this, old file survives
    std::fs::rename(&tmp_path, path).inspect_err(|_e| {
        // Clean up tmp file on rename failure
        let _ = std::fs::remove_file(&tmp_path);
    })?;

    let elapsed = start.elapsed();
    log_phase("indexSave", &[
        ("indexLabel", label.to_string()),
        ("indexSaveMs", format_duration_ms(elapsed)),
        ("compressedBytes", compressed_size.to_string()),
        ("path", format_debug_path(path)),
    ]);

    eprintln!("[{}] Saved {:.1} MB (compressed) in {:.2}s to {}",
        label,
        compressed_size as f64 / 1_048_576.0,
        elapsed.as_secs_f64(),
        path.display());

    Ok(())
}

pub(crate) fn open_index_file(path: &std::path::Path) -> Result<std::fs::File, SearchError> {
    std::fs::File::open(path).map_err(|e| SearchError::IndexLoad {
        path: path.display().to_string(),
        message: format!("cannot open file: {}", e),
    })
}

/// Load a deserializable value from a file, supporting both LZ4-compressed
/// and legacy uncompressed formats (backward compatibility).
/// Returns `Err(SearchError::IndexLoad)` with a descriptive message on failure.
pub fn load_compressed<T: serde::de::DeserializeOwned>(path: &std::path::Path, label: &str) -> Result<T, SearchError> {
    let open_start = Instant::now();
    let file = open_index_file(path)?;
    load_compressed_from_file(file, path, label, open_start.elapsed())
}

pub(crate) fn load_compressed_from_file<T: serde::de::DeserializeOwned>(
    file: std::fs::File,
    path: &std::path::Path,
    label: &str,
    open_elapsed: Duration,
) -> Result<T, SearchError> {
    let path_str = path.display().to_string();
    let start = Instant::now();

    let metadata_start = Instant::now();
    let compressed_size = file.metadata()
        .map_err(|e| SearchError::IndexLoad {
            path: path_str.clone(),
            message: format!("file not found or inaccessible: {}", e),
        })?
        .len();
    let metadata_elapsed = metadata_start.elapsed();

    let mut reader = BufReader::new(file);

    let magic_start = Instant::now();
    let mut magic = [0u8; 4];
    reader.read_exact(&mut magic).map_err(|e| SearchError::IndexLoad {
        path: path_str.clone(),
        message: format!("read error (magic bytes): {}", e),
    })?;
    let magic_elapsed = magic_start.elapsed();

    // Cap deserialization at 2 GB to prevent OOM/abort from corrupted indexes.
    // When format_version changes shift the binary layout, garbled length fields
    // can cause bincode to attempt multi-TB allocations -> process abort.
    // Using fixint_encoding() + allow_trailing_bytes() matches the legacy
    // bincode::serialize()/deserialize() wire format.
    use bincode::Options;
    let bincode_opts = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .allow_trailing_bytes()
        .with_limit(2_000_000_000); // 2 GB

    let decode_start = Instant::now();
    let (result, storage_format, read_elapsed, bytes_read) = if &magic == LZ4_MAGIC {
        // Compressed format
        let mut timed_reader = TimedReader::new(reader);
        let decoder = lz4_flex::frame::FrameDecoder::new(&mut timed_reader);
        let result = bincode_opts.deserialize_from(decoder).map_err(|e| SearchError::IndexLoad {
            path: path_str.clone(),
            message: format!("LZ4 deserialization failed: {}", e),
        })?;
        (result, "lz4", timed_reader.read_elapsed(), timed_reader.bytes_read())
    } else {
        // Legacy uncompressed format
        reader.seek(SeekFrom::Start(0)).map_err(|e| SearchError::IndexLoad {
            path: path_str.clone(),
            message: format!("seek error: {}", e),
        })?;
        let read_start = Instant::now();
        let data = {
            let mut buf = Vec::new();
            reader.read_to_end(&mut buf).map_err(|e| SearchError::IndexLoad {
                path: path_str.clone(),
                message: format!("read error: {}", e),
            })?;
            buf
        };
        let read_elapsed = read_start.elapsed();
        let bytes_read = data.len() as u64;
        let result = bincode_opts.deserialize(&data).map_err(|e| SearchError::IndexLoad {
            path: path_str.clone(),
            message: format!("deserialization failed: {}", e),
        })?;
        (result, "legacy", read_elapsed, bytes_read)
    };
    let decode_elapsed = decode_start.elapsed();

    let elapsed = start.elapsed() + open_elapsed;
    log_phase("indexLoad", &[
        ("indexLabel", label.to_string()),
        ("indexLoadMs", format_duration_ms(elapsed)),
        ("indexStorage", storage_format.to_string()),
        ("indexMetadataMs", format_duration_ms(metadata_elapsed)),
        ("indexOpenMs", format_duration_ms(open_elapsed)),
        ("indexMagicMs", format_duration_ms(magic_elapsed)),
        ("indexReadMs", format_duration_ms(read_elapsed)),
        ("indexDecodeMs", format_duration_ms(decode_elapsed)),
        ("indexBytesRead", bytes_read.to_string()),
        ("compressedBytes", compressed_size.to_string()),
        ("path", format_debug_path(path)),
    ]);
    Ok(result)
}

// ─── Sharded LZ4 layout (parallel decode) ──────────────────────────

/// Magic bytes identifying the sharded LZ4 layout: a plain-bincode head
/// followed by N independent LZ4 frames whose byte offsets are recorded
/// up-front so the loader can decode shards in parallel without scanning.
///
/// Distinct from `LZ4_MAGIC` so legacy single-frame files and new sharded
/// files can coexist on disk during upgrades and so header readers can
/// dispatch by magic without parsing.
pub const SHARD_MAGIC: &[u8; 4] = b"XRYS";

/// Number of parallel shards used when saving sharded indexes.
/// Four shards is enough to bring decode wall time well below `decode_ms / 4`
/// on a typical dev machine (4-8 P-cores) while keeping the per-shard merge
/// cost low and the on-disk header tiny (4 + 8*4 = 36 bytes).
pub const SHARD_COUNT: usize = 4;

#[cfg(test)]
pub(crate) mod cache_load_test_hooks {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Stage { Version, Magic, Header }

    struct Hook {
        path: PathBuf,
        stage: Stage,
        action: Box<dyn FnOnce()>,
    }

    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    pub struct Guard;

    impl Drop for Guard {
        fn drop(&mut self) {
            HOOK.with(|slot| { slot.borrow_mut().take(); });
        }
    }

    pub fn on(path: &Path, stage: Stage, action: impl FnOnce() + 'static) -> Guard {
        HOOK.with(|slot| {
            assert!(slot.borrow().is_none(), "cache load hook already installed");
            *slot.borrow_mut() = Some(Hook { path: path.to_path_buf(), stage, action: Box::new(action) });
        });
        Guard
    }

    pub fn run(path: &Path, stage: Stage) {
        let hook = HOOK.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.as_ref().is_some_and(|hook| hook.path == path && hook.stage == stage) {
                slot.take()
            } else {
                None
            }
        });
        if let Some(hook) = hook {
            (hook.action)();
        }
    }

    pub fn replace(target: &Path, replacement: &Path) -> std::io::Result<()> {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            let target: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
            let replacement: Vec<u16> = replacement.as_os_str().encode_wide().chain(Some(0)).collect();
            // SAFETY: Both NUL-terminated path buffers outlive the call; optional pointers are null.
            let ok = unsafe {
                windows_sys::Win32::Storage::FileSystem::ReplaceFileW(
                    target.as_ptr(), replacement.as_ptr(), std::ptr::null(), 0,
                    std::ptr::null(), std::ptr::null(),
                )
            };
            if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
        }
        #[cfg(not(windows))]
        {
            std::fs::rename(replacement, target)
        }
    }

    pub fn corrupt_sharded(bytes: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
        let head_size = u64::from_le_bytes(bytes[4..12].try_into().unwrap()) as usize;
        let table = 12 + head_size;
        let count = u32::from_le_bytes(bytes[table..table + 4].try_into().unwrap()) as usize;
        let payload = table + 4 + 8 * count;
        let mut cases = Vec::new();
        for (name, end) in [
            ("short magic", 3), ("short head size", 10),
            ("short head", table - 1), ("short table", payload - 1),
            ("missing payload", payload),
        ] {
            cases.push((name, bytes[..end].to_vec()));
        }
        let mut change = |name, offset: usize, value: &[u8]| {
            let mut changed = bytes.to_vec();
            changed[offset..offset + value.len()].copy_from_slice(value);
            cases.push((name, changed));
        };
        change("bad magic", 0, b"NOPE");
        change("oversized head", 4, &2_000_000_001u64.to_le_bytes());
        change("oversized root", 12, &4097u64.to_le_bytes());
        change("zero shards", table, &0u32.to_le_bytes());
        change("too many shards", table, &1025u32.to_le_bytes());
        change("oversized shard", table + 4, &2_000_000_001u64.to_le_bytes());
        change("empty first shard", table + 4, &0u64.to_le_bytes());
        cases
    }
}

/// On-disk file layout written by `save_sharded`:
///
/// ```text
/// [4 bytes]                magic = SHARD_MAGIC ("XRYS")
/// [8 bytes le u64]         head_size — exact length of the head bincode payload
/// [head_size bytes]        bincode of `head` (PLAIN, not LZ4-compressed).
///                          MUST start with `root: String` then `format_version: u32`
///                          so `read_root_from_index_file` and
///                          `read_format_version_from_index_file` can extract
///                          those two fields without decoding the whole head.
/// [4 bytes le u32]         shard_count
/// [8*shard_count bytes]    le u64[] shard_compressed_sizes
/// [shard 0 bytes]          one independent LZ4 frame containing bincode `Vec<T>`
/// [shard 1 bytes]          one independent LZ4 frame containing bincode `Vec<T>`
/// ...
/// ```
///
/// `entries` is split into `SHARD_COUNT` sequential chunks (preserves the
/// caller-visible order for `Vec<T>` payloads such as `DefinitionIndex.definitions`).
/// Streams each shard directly to disk through `FrameEncoder<&mut BufWriter<File>>`,
/// avoiding intermediate compressed `Vec<u8>` buffers. Head size and per-shard
/// compressed sizes are written as placeholders, then patched by seeking back
/// after the actual sizes are known.
///
/// Atomic write semantics match `save_compressed`: writes to a per-call unique
/// temp sibling (`.{file}.xray_tmp.{pid}.{nanos}.{counter}`) then renames over
/// the target. If the process is killed mid-write, the original file survives.
pub fn save_sharded<H, T>(
    path: &std::path::Path,
    head: &H,
    entries: Vec<T>,
    label: &str,
) -> Result<(), SearchError>
where
    H: serde::Serialize,
    T: serde::Serialize,
{
    prepare_sharded(path, head, entries, label)?.publish()
}

struct PreparedShard {
    path: PathBuf,
    temporary: PathBuf,
    published: bool,
}

impl PreparedShard {
    fn publish(mut self) -> Result<(), SearchError> {
        fs::rename(&self.temporary, &self.path)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for PreparedShard {
    fn drop(&mut self) {
        if !self.published
            && let Err(error) = fs::remove_file(&self.temporary)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            warn!(path = %self.temporary.display(), %error, "Failed to remove unpublished index shard");
        }
    }
}

fn prepare_sharded<H, T>(
    path: &std::path::Path,
    head: &H,
    entries: Vec<T>,
    label: &str,
) -> Result<PreparedShard, SearchError>
where
    H: serde::Serialize,
    T: serde::Serialize,
{
    use bincode::Options;
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    let start = Instant::now();

    let bincode_opts = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .allow_trailing_bytes()
        .with_limit(2_000_000_000);

    // 1. Split entries into SHARD_COUNT sequential chunks.
    let shard_count = SHARD_COUNT.max(1);
    let total = entries.len();
    let entries_per_shard = total.div_ceil(shard_count).max(1);
    let mut shards: Vec<Vec<T>> = Vec::with_capacity(shard_count);
    let mut remaining = entries;
    while !remaining.is_empty() {
        let take = remaining.len().min(entries_per_shard);
        let rest = remaining.split_off(take);
        shards.push(remaining);
        remaining = rest;
        if shards.len() == shard_count { break; }
    }
    while shards.len() < shard_count {
        shards.push(Vec::new());
    }

    // 2. Atomic write to per-call unique temp file, then rename.
    let tmp_path = {
        let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
        let file_name = path.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "index".to_string());
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let counter = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        parent.join(format!(".{file_name}.xray_tmp.{pid}.{nanos}.{counter}"))
    };

    let prepared = PreparedShard { path: path.to_path_buf(), temporary: tmp_path, published: false };

    let serialize_start = Instant::now();
    let file = std::fs::File::create(&prepared.temporary)?;
    let mut writer = BufWriter::with_capacity(1 << 20, file);

    // 3. Write magic + head_size placeholder.
    writer.write_all(SHARD_MAGIC)?;
    let head_size_pos = writer.stream_position()?;
    writer.write_all(&0u64.to_le_bytes())?;

    // 4. Stream head directly into the file.
    let head_start = writer.stream_position()?;
    bincode_opts.serialize_into(&mut writer, head)
        .map_err(|e| SearchError::IndexLoad {
            path: path.display().to_string(),
            message: format!("head serialization failed: {}", e),
        })?;
    let head_end = writer.stream_position()?;
    let head_size = head_end - head_start;

    // 5. Write shard count + size table placeholders.
    writer.write_all(&(shard_count as u32).to_le_bytes())?;
    let shard_table_pos = writer.stream_position()?;
    for _ in 0..shard_count {
        writer.write_all(&0u64.to_le_bytes())?;
    }

    // 6. Stream each shard through FrameEncoder directly to the file.
    let mut shard_sizes: Vec<u64> = Vec::with_capacity(shard_count);
    let mut shard_timings: Vec<(usize, usize, f64, u64)> = Vec::with_capacity(shard_count);
    for (shard_idx, shard) in shards.drain(..).enumerate() {
        let shard_start_time = Instant::now();
        let shard_entries = shard.len();
        let shard_byte_start = writer.stream_position()?;
        {
            let mut encoder = lz4_flex::frame::FrameEncoder::new(&mut writer);
            bincode_opts.serialize_into(&mut encoder, &shard)
                .map_err(|e| SearchError::IndexLoad {
                    path: path.display().to_string(),
                    message: format!("shard {} serialization failed: {}", shard_idx, e),
                })?;
            encoder.finish()
                .map_err(|e| SearchError::IndexLoad {
                    path: path.display().to_string(),
                    message: format!("shard {} lz4 finish failed: {}", shard_idx, e),
                })?;
        }
        let shard_byte_end = writer.stream_position()?;
        let compressed = shard_byte_end - shard_byte_start;
        shard_sizes.push(compressed);
        shard_timings.push((
            shard_idx,
            shard_entries,
            shard_start_time.elapsed().as_secs_f64() * 1000.0,
            compressed,
        ));
    }
    let serialize_loop_ms = serialize_start.elapsed().as_secs_f64() * 1000.0;

    // 7. Patch head_size and shard size table placeholders.
    writer.seek(SeekFrom::Start(head_size_pos))?;
    writer.write_all(&head_size.to_le_bytes())?;
    writer.seek(SeekFrom::Start(shard_table_pos))?;
    for sz in &shard_sizes {
        writer.write_all(&sz.to_le_bytes())?;
    }
    writer.flush()?;

    let compressed_size = writer.get_ref().metadata()?.len();

    let elapsed = start.elapsed();

    for (shard_idx, entries_in_shard, shard_ms, compressed_bytes) in &shard_timings {
        tracing::debug!(
            target: "xray::index",
            index_label = label,
            shard_idx = *shard_idx,
            entries = *entries_in_shard,
            serialize_compress_ms = *shard_ms,
            compressed_bytes = *compressed_bytes,
            "indexSave shard breakdown"
        );
    }

    log_phase("indexSave", &[
        ("indexLabel", label.to_string()),
        ("indexSaveMs", format_duration_ms(elapsed)),
        ("serializeLoopMs", format!("{:.1}", serialize_loop_ms)),
        ("compressedBytes", compressed_size.to_string()),
        ("indexShardCount", shard_count.to_string()),
        ("indexEntries", total.to_string()),
        ("path", format_debug_path(path)),
    ]);

    eprintln!("[{}] Wrote {:.1} MB (compressed, {} shards) in {:.2}s for {} (serializeMs={:.2}s)",
        label,
        compressed_size as f64 / 1_048_576.0,
        shard_count,
        elapsed.as_secs_f64(),
        path.display(),
        serialize_loop_ms / 1000.0);

    Ok(prepared)
}

struct PositionedShardReader<'a> {
    file: &'a std::fs::File,
    offset: u64,
    remaining: u64,
}

impl Read for PositionedShardReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let len = self.remaining.min(buf.len() as u64) as usize;
        if len == 0 { return Ok(0); }
        #[cfg(unix)]
        let read = std::os::unix::fs::FileExt::read_at(self.file, &mut buf[..len], self.offset)?;
        #[cfg(windows)]
        let read = std::os::windows::fs::FileExt::seek_read(self.file, &mut buf[..len], self.offset)?;
        self.offset += read as u64;
        self.remaining -= read as u64;
        Ok(read)
    }
}

/// Load a value saved by `save_sharded` from one opened snapshot. Bounded
/// positioned reads decode shards in parallel, then merge in shard order.
/// Returns `(head, merged_entries)` for the caller to reconstruct its index.
/// Non-sharded magic is an explicit `SearchError::IndexLoad`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn load_sharded<H, T>(
    path: &std::path::Path,
    label: &str,
) -> Result<(H, Vec<T>), SearchError>
where
    H: serde::de::DeserializeOwned,
    T: serde::de::DeserializeOwned + Send,
{
    let file = open_index_file(path)?;
    load_sharded_from_file(file, path, label)
}

pub(crate) fn load_sharded_from_file<H, T>(
    mut file: std::fs::File,
    path: &std::path::Path,
    label: &str,
) -> Result<(H, Vec<T>), SearchError>
where
    H: serde::de::DeserializeOwned,
    T: serde::de::DeserializeOwned + Send,
{
    use bincode::Options;

    let path_str = path.display().to_string();
    let start = Instant::now();

    let bincode_opts = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .allow_trailing_bytes()
        .with_limit(2_000_000_000);

    let metadata_start = Instant::now();
    let compressed_size = file.metadata()
        .map_err(|e| SearchError::IndexLoad {
            path: path_str.clone(),
            message: format!("file not found or inaccessible: {}", e),
        })?
        .len();
    let metadata_elapsed = metadata_start.elapsed();

    let header_start = Instant::now();

    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).map_err(|e| SearchError::IndexLoad {
        path: path_str.clone(),
        message: format!("read error (magic): {}", e),
    })?;
    if &magic != SHARD_MAGIC {
        return Err(SearchError::IndexLoad {
            path: path_str.clone(),
            message: format!("sharded magic mismatch: expected {:?}, found {:?}",
                SHARD_MAGIC, magic),
        });
    }

    let mut size_buf = [0u8; 8];
    file.read_exact(&mut size_buf).map_err(|e| SearchError::IndexLoad {
        path: path_str.clone(),
        message: format!("read error (head size): {}", e),
    })?;
    let head_size = u64::from_le_bytes(size_buf);
    // Sanity bound matches `bincode_opts.with_limit(2 GB)` — anything beyond
    // that the deserializer would refuse anyway. The head can legitimately be
    // hundreds of MB on large repos because `ContentIndexHead` carries the
    // full `TrigramIndex` (HashMap<trigram, Vec<token_idx>> — grows with the
    // unique-token count). If we ever extract the trigram into its own shard
    // this bound can drop back to a few MB.
    if head_size > 2_000_000_000 {
        return Err(SearchError::IndexLoad {
            path: path_str.clone(),
            message: format!("head_size sanity check failed: {} bytes (limit 2 GB)", head_size),
        });
    }

    let head_read_start = Instant::now();
    let mut head_bytes = vec![0u8; head_size as usize];
    file.read_exact(&mut head_bytes).map_err(|e| SearchError::IndexLoad {
        path: path_str.clone(),
        message: format!("read error (head body): {}", e),
    })?;
    let head_read_elapsed = head_read_start.elapsed();
    let head_decode_start = Instant::now();
    let head: H = bincode_opts.deserialize(&head_bytes)
        .map_err(|e| SearchError::IndexLoad {
            path: path_str.clone(),
            message: format!("head deserialization failed: {}", e),
        })?;
    let head_decode_elapsed = head_decode_start.elapsed();
    drop(head_bytes); // Release the head buffer before reading shard table.

    #[cfg(test)]
    cache_load_test_hooks::run(path, cache_load_test_hooks::Stage::Header);

    let mut count_buf = [0u8; 4];
    file.read_exact(&mut count_buf).map_err(|e| SearchError::IndexLoad {
        path: path_str.clone(),
        message: format!("read error (shard count): {}", e),
    })?;
    let shard_count = u32::from_le_bytes(count_buf) as usize;
    if shard_count == 0 || shard_count > 1024 {
        return Err(SearchError::IndexLoad {
            path: path_str.clone(),
            message: format!("shard_count sanity check failed: {}", shard_count),
        });
    }

    let mut shard_sizes: Vec<u64> = Vec::with_capacity(shard_count);
    for _ in 0..shard_count {
        let mut sz_buf = [0u8; 8];
        file.read_exact(&mut sz_buf).map_err(|e| SearchError::IndexLoad {
            path: path_str.clone(),
            message: format!("read error (shard size): {}", e),
        })?;
        let sz = u64::from_le_bytes(sz_buf);
        if sz > 2_000_000_000 {
            return Err(SearchError::IndexLoad {
                path: path_str.clone(),
                message: format!("shard size sanity check failed: {} bytes", sz),
            });
        }
        shard_sizes.push(sz);
    }

    let shards_start = file.stream_position().map_err(|e| SearchError::IndexLoad {
        path: path_str.clone(),
        message: format!("stream_position error: {}", e),
    })?;
    let header_elapsed = header_start.elapsed();

    // Compute byte offset of each shard's LZ4 frame.
    let mut shard_offsets: Vec<u64> = Vec::with_capacity(shard_count);
    let mut cursor = shards_start;
    for sz in &shard_sizes {
        shard_offsets.push(cursor);
        cursor += *sz;
    }

    // Every worker retains the same opened snapshot and its own logical offset.
    // Windows seek_read changes the file cursor, so no cursor-based reads may
    // overlap this phase.
    let decode_start = Instant::now();
    let opts = bincode_opts; // Copy — DefaultOptions and its with_* wrappers are Copy.

    type ShardOk<T> = (usize, Vec<T>, Duration, u64);
    let shard_results: Vec<Result<ShardOk<T>, String>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..shard_count)
            .map(|i| {
                let file = &file;
                let off = shard_offsets[i];
                let sz = shard_sizes[i];
                s.spawn(move || -> Result<ShardOk<T>, String> {
                    let t0 = Instant::now();
                    // Bound the reader so a corrupted size cannot bleed into
                    // the next shard's bytes.
                    let bounded = PositionedShardReader { file, offset: off, remaining: sz };
                    let buf_reader = BufReader::new(bounded);
                    let decoder = lz4_flex::frame::FrameDecoder::new(buf_reader);
                    let entries: Vec<T> = opts.deserialize_from(decoder)
                        .map_err(|e| format!("shard {} deserialize failed: {}", i, e))?;
                    Ok((i, entries, t0.elapsed(), sz))
                })
            })
            .collect();
        handles.into_iter().map(|h| match h.join() {
            Ok(r) => r,
            Err(_) => Err("shard decode thread panicked".to_string()),
        }).collect()
    });
    let decode_elapsed = decode_start.elapsed();

    let mut shard_decoded: Vec<Option<Vec<T>>> = (0..shard_count).map(|_| None).collect();
    let mut shard_max_ms: f64 = 0.0;
    let mut bytes_read: u64 = 0;
    for r in shard_results {
        let (i, entries, dur, sz) = r.map_err(|msg| SearchError::IndexLoad {
            path: path_str.clone(),
            message: msg,
        })?;
        let ms = dur.as_secs_f64() * 1000.0;
        if ms > shard_max_ms { shard_max_ms = ms; }
        bytes_read += sz;
        shard_decoded[i] = Some(entries);
    }

    let merge_start = Instant::now();
    let total_entries: usize = shard_decoded.iter()
        .map(|s| s.as_ref().map(|v| v.len()).unwrap_or(0))
        .sum();
    let mut merged: Vec<T> = Vec::with_capacity(total_entries);
    for shard in shard_decoded.into_iter().flatten() {
        merged.extend(shard);
    }
    let merge_elapsed = merge_start.elapsed();

    let elapsed = start.elapsed();
    log_phase("indexLoad", &[
        ("indexLabel", label.to_string()),
        ("indexLoadMs", format_duration_ms(elapsed)),
        ("indexStorage", "lz4-sharded".to_string()),
        ("indexMetadataMs", format_duration_ms(metadata_elapsed)),
        ("indexHeaderMs", format_duration_ms(header_elapsed)),
        ("indexHeadReadMs", format_duration_ms(head_read_elapsed)),
        ("indexHeadDecodeMs", format_duration_ms(head_decode_elapsed)),
        ("indexHeadBytes", head_size.to_string()),
        ("indexDecodeMs", format_duration_ms(decode_elapsed)),
        ("indexShardCount", shard_count.to_string()),
        ("indexShardDecodeMaxMs", format!("{:.1}", shard_max_ms)),
        ("indexMergeMs", format_duration_ms(merge_elapsed)),
        ("indexEntries", total_entries.to_string()),
        ("indexBytesRead", bytes_read.to_string()),
        ("compressedBytes", compressed_size.to_string()),
        ("path", format_debug_path(path)),
    ]);

    Ok((head, merged))
}


// ─── Index storage ───────────────────────────────────────────────────

/// Default production index directory: `%LOCALAPPDATA%/xray`.
/// Tests should NOT use this — pass a test-local directory instead.
pub fn index_dir() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("xray")
}

pub fn index_path_for(dir: &str, index_base: &std::path::Path) -> PathBuf {
    let canonical = canonicalize_or_warn(dir);
    let hash = stable_hash(&[canonical.to_string_lossy().as_bytes()]);
    let prefix = extract_semantic_prefix(&canonical);
    index_base.join(format!("{}_{:08x}.file-list", prefix, hash as u32))
}

pub fn save_index(index: &FileIndex, index_base: &std::path::Path) -> Result<(), SearchError> {
    fs::create_dir_all(index_base)?;
    let path = index_path_for(&index.root, index_base);
    save_compressed(&path, index, "file-index")?;
    save_index_meta(&path, &file_index_meta(index));
    Ok(())
}

pub fn load_index(dir: &str, index_base: &std::path::Path) -> Result<FileIndex, SearchError> {
    let path = index_path_for(dir, index_base);

    // Fast version check BEFORE full deserialization — reads ~100 bytes via LZ4
    // streaming decompression. Prevents OOM/abort from old indexes whose
    // shifted binary layout would cause garbled Vec lengths.
    match read_format_version_from_index_file(&path) {
        Some(v) if v != FILE_INDEX_VERSION => {
            eprintln!(
                "[file-index] Format version mismatch (found {}, expected {}), index outdated",
                v, FILE_INDEX_VERSION
            );
            return Err(SearchError::IndexLoad {
                path: path.display().to_string(),
                message: format!("format version mismatch: found {}, expected {}", v, FILE_INDEX_VERSION),
            });
        }
        None => {
            warn!(target: "xray::index", path = %path.display(), "file-index: cannot read format version, treating as outdated");
            return Err(SearchError::IndexLoad {
                path: path.display().to_string(),
                message: "cannot read format version (legacy or corrupt index)".to_string(),
            });
        }
        Some(_) => {} // version matches, proceed to full load
    }

    load_compressed(&path, "file-index")
}

pub fn content_index_path_for(dir: &str, exts: &str, index_base: &std::path::Path) -> PathBuf {
    let canonical = canonicalize_or_warn(dir);
    let hash = stable_hash(&[canonical.to_string_lossy().as_bytes(), exts.as_bytes()]);
    let prefix = extract_semantic_prefix(&canonical);
    index_base.join(format!("{}_{:08x}.word-search", prefix, hash as u32))
}

pub fn save_content_index(index: &ContentIndex, index_base: &std::path::Path) -> Result<(), SearchError> {
    let prepared = prepare_content_index(index, index_base)?;
    #[cfg(test)]
    let path = prepared.shard.path.clone();
    prepared.publish()?;
    #[cfg(test)]
    build_counts::after_content_save(&index.root, &path);
    Ok(())
}

pub(crate) struct PreparedContentIndex {
    shard: PreparedShard,
    meta: IndexMeta,
}

impl PreparedContentIndex {
    pub(crate) fn reload(&self, _root: &str) -> Result<ContentIndex, SearchError> {
        #[cfg(test)]
        build_counts::after_content_save(_root, &self.shard.temporary);
        load_content_index_at_path(&self.shard.temporary)
    }

    pub(crate) fn publish(self) -> Result<(), SearchError> {
        let Self { shard, meta } = self;
        let path = shard.path.clone();
        shard.publish()?;
        save_index_meta(&path, &meta);
        Ok(())
    }
}

pub(crate) fn prepare_content_index(
    index: &ContentIndex,
    index_base: &std::path::Path,
) -> Result<PreparedContentIndex, SearchError> {
    fs::create_dir_all(index_base)?;
    let exts_str = index.extensions.join(",");
    let path = content_index_path_for(&index.root, &exts_str, index_base);
    let head = index.build_head();
    // Borrowed entries — cheap O(n) pointer collect, no per-entry clone.
    let entries: Vec<(&String, &Vec<Posting>)> = index.index.iter().collect();
    let shard = prepare_sharded(&path, &head, entries, "content-index")?;
    Ok(PreparedContentIndex { shard, meta: content_index_meta(index) })
}

pub fn load_content_index(dir: &str, exts: &str, index_base: &std::path::Path) -> Result<ContentIndex, SearchError> {
    let path = content_index_path_for(dir, exts, index_base);
    load_content_index_at_path(&path)
}

/// Load a content index from an explicit path (used by `find_content_index_for_dir`
/// after metadata-based discovery). Performs the same fast version-check the
/// directory-keyed `load_content_index` does, then dispatches by file magic:
/// `SHARD_MAGIC` -> sharded parallel decode, `LZ4_MAGIC` -> legacy single-frame
/// load. Legacy fallback exists only for tests that still write via raw
/// `save_compressed`; production saves always use the sharded path.
pub fn load_content_index_at_path(path: &std::path::Path) -> Result<ContentIndex, SearchError> {
    let open_start = Instant::now();
    let mut file = open_index_file(path)?;
    let open_elapsed = open_start.elapsed();
    // Fast version check BEFORE full deserialization — reads ~100 bytes via LZ4
    // streaming decompression (legacy) or 12 bytes of plain header (sharded).
    // Prevents OOM/abort from deserializing old indexes whose shifted binary
    // layout causes garbled Vec lengths.
    match read_format_version_from_file(&mut file) {
        Some(v) if v != CONTENT_INDEX_VERSION => {
            eprintln!(
                "[content-index] Format version mismatch (found {}, expected {}), index outdated",
                v, CONTENT_INDEX_VERSION
            );
            return Err(SearchError::IndexLoad {
                path: path.display().to_string(),
                message: format!("format version mismatch: found {}, expected {}", v, CONTENT_INDEX_VERSION),
            });
        }
        None => {
            warn!(target: "xray::index", path = %path.display(), "content-index: cannot read format version, treating as outdated");
            return Err(SearchError::IndexLoad {
                path: path.display().to_string(),
                message: "cannot read format version (legacy or corrupt index)".to_string(),
            });
        }
        Some(_) => {} // version matches, proceed to full load
    }

    #[cfg(test)]
    cache_load_test_hooks::run(path, cache_load_test_hooks::Stage::Version);

    // Dispatch by magic so test harnesses that still use raw `save_compressed`
    // (LZ4_MAGIC, single frame) keep loading. Production save path emits
    // SHARD_MAGIC.
    let mut magic = [0u8; 4];
    file.rewind().map_err(|e| SearchError::IndexLoad {
        path: path.display().to_string(), message: format!("seek error: {}", e),
    })?;
    file.read_exact(&mut magic).map_err(|e| SearchError::IndexLoad {
        path: path.display().to_string(), message: format!("read error (magic): {}", e),
    })?;
    file.rewind().map_err(|e| SearchError::IndexLoad {
        path: path.display().to_string(), message: format!("seek error: {}", e),
    })?;

    #[cfg(test)]
    cache_load_test_hooks::run(path, cache_load_test_hooks::Stage::Magic);

    let mut index: ContentIndex = if &magic == SHARD_MAGIC {
        let (head, entries) = load_sharded_from_file::<ContentIndexHead, (String, Vec<Posting>)>(file, path, "content-index")?;
        ContentIndex::from_head_and_entries(head, entries)
    } else {
        // Legacy LZ4_MAGIC or pre-LZ4 plain bincode — keep working for tests.
        load_compressed_from_file(file, path, "content-index", open_elapsed)?
    };
    index.normalize_loaded_path_to_id();
    Ok(index)
}

pub(crate) fn validate_content_extensions(extensions: &[String]) -> Result<(), SearchError> {
    if extensions.is_empty() || extensions.iter().any(|ext| ext.trim().is_empty()) {
        return Err(SearchError::InvalidArgs(
            "Content index extensions must be non-empty (for example, --ext rs,cs). Empty comma-separated entries are not allowed.".to_string()
        ));
    }
    Ok(())
}

/// Try to find any content index (.word-search) file matching the given directory.
///
/// When `expected_exts` is non-empty, the cached index must contain ALL
/// of the expected extensions (superset check). If the cached index is
/// missing any expected extension, it is skipped so the caller can
/// trigger a full rebuild with the correct extensions.
///
/// This prevents a stale cache (e.g., built with `--ext cs` only) from
/// being used when the server now requires `--ext cs,sql`.
///
/// Lightweight root headers filter unrelated caches before full loading.
/// Optional `.meta` sidecars can attribute otherwise unreadable alternates.
/// Tries the exact key first, retaining failures until all candidates are
/// exhausted: `Ok(None)` is missing, `Err` is an attributable unusable cache.
pub fn find_content_index_for_dir(dir: &str, index_base: &std::path::Path, expected_exts: &[String]) -> Result<Option<ContentIndex>, SearchError> {
    let entries = match fs::read_dir(index_base) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let clean = clean_path(&canonicalize_or_warn(dir).to_string_lossy());
    let exact = (!expected_exts.is_empty())
        .then(|| content_index_path_for(dir, &expected_exts.join(","), index_base));
    let mut paths = entries.map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?;
    paths.retain(|path| path.extension().is_some_and(|ext| ext == "word-search"));
    paths.sort();
    if let Some(position) = paths.iter().position(|path| Some(path) == exact.as_ref()) {
        let path = paths.remove(position);
        paths.insert(0, path);
    }
    let mut failure = None;
    for path in paths {
        let is_exact = exact.as_ref() == Some(&path);
        let meta = load_index_meta(&path);
        let root = read_root_from_index_file(&path);
        let attributed_root = root.as_deref().or_else(|| meta.as_ref().map(|meta| meta.root.as_str()));
        if let Some(root) = attributed_root {
            if !path_eq(root, &clean) {
                if is_exact && failure.is_none() {
                    failure = Some(SearchError::IndexLoad {
                        path: path.display().to_string(),
                        message: "exact cache key has a different root".to_string(),
                    });
                }
                continue;
            }
        } else if !is_exact {
            // A rootless, sidecarless alternate cannot be attributed to this
            // directory. Never let another root's damaged cache poison it.
            warn!(target: "xray::index", path = %path.display(), "ignoring unattributable content cache (no readable root or metadata)");
            continue;
        }
        let relevant = is_exact || meta.as_ref().is_none_or(|meta|
            validate_content_extensions(&meta.extensions).is_ok()
                && expected_exts.iter().all(|ext|
                    meta.extensions.iter().any(|cached| cached.eq_ignore_ascii_case(ext))));
        if !relevant {
            continue;
        }
        match load_content_index_at_path(&path) {
            Ok(index) => {
                if !path_eq(&index.root, &clean)
                    || validate_content_extensions(&index.extensions).is_err()
                    || !expected_exts.iter().all(|ext|
                        index.extensions.iter().any(|cached| cached.eq_ignore_ascii_case(ext)))
                {
                    continue;
                }
                return Ok(Some(index));
            }
            Err(err) => {
                // Keep evidence until every compatible candidate has been tried.
                // Sidecars may attribute failures, never supply traversal flags.
                if failure.is_none() {
                    failure = Some(err);
                }
            }
        }
    }
    match failure {
        Some(err) => Err(err),
        None => Ok(None),
    }
}

/// Read the root field from an index file without deserializing the whole file.
/// Handles both LZ4-compressed and legacy uncompressed formats.
/// Bincode stores a String as: u64 (length) + bytes. Since `root` is the first field in
/// FileIndex, ContentIndex, and DefinitionIndex, we can read just the first few bytes.
fn read_root_from_index_file(path: &std::path::Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).ok()?;

    let reader: Box<dyn Read> = if &magic == SHARD_MAGIC {
        // Sharded layout: skip the 8-byte head_size prefix, then `root: String`
        // is the first field of the plain (non-LZ4) head bincode payload.
        let mut size_buf = [0u8; 8];
        file.read_exact(&mut size_buf).ok()?;
        Box::new(BufReader::new(file))
    } else if &magic == LZ4_MAGIC {
        Box::new(lz4_flex::frame::FrameDecoder::new(BufReader::new(file)))
    } else {
        file.seek(SeekFrom::Start(0)).ok()?;
        Box::new(BufReader::new(file))
    };

    // Read bincode-encoded string: 8-byte length prefix + UTF-8 bytes
    let mut len_buf = [0u8; 8];
    let mut reader = reader;
    reader.read_exact(&mut len_buf).ok()?;
    let len = u64::from_le_bytes(len_buf) as usize;
    if len > 4096 { return None; }
    let mut str_buf = vec![0u8; len];
    reader.read_exact(&mut str_buf).ok()?;
    String::from_utf8(str_buf).ok()
}

/// Public wrapper for `read_root_from_index_file` — used by `handle_xray_info`
/// to get the root directory from a file-list index without full deserialization.
pub fn read_root_from_index_file_pub(path: &std::path::Path) -> Option<String> {
    read_root_from_index_file(path)
}

/// Read `format_version` from an index file without deserializing the whole struct.
/// Layout: `root: String` (8-byte len + N bytes) then `format_version: u32` (4 bytes).
/// Returns `None` if the file is too short or unreadable (legacy index without version).
pub fn read_format_version_from_index_file(path: &std::path::Path) -> Option<u32> {
    let mut file = std::fs::File::open(path).ok()?;
    read_format_version_from_file(&mut file)
}

pub(crate) fn read_format_version_from_file(file: &mut std::fs::File) -> Option<u32> {
    file.rewind().ok()?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).ok()?;

    let reader: Box<dyn Read + '_> = if &magic == SHARD_MAGIC {
        // Sharded layout: skip the 8-byte head_size prefix, then the head
        // starts with `root: String` followed by `format_version: u32` — the
        // same logical layout the legacy single-frame format used inside LZ4,
        // so the same skip-string + read-u32 logic below applies.
        let mut size_buf = [0u8; 8];
        file.read_exact(&mut size_buf).ok()?;
        Box::new(BufReader::new(file))
    } else if &magic == LZ4_MAGIC {
        Box::new(lz4_flex::frame::FrameDecoder::new(BufReader::new(file)))
    } else {
        file.seek(SeekFrom::Start(0)).ok()?;
        Box::new(BufReader::new(file))
    };

    let mut reader = reader;

    // Skip root: String (8-byte length prefix + N bytes)
    let mut len_buf = [0u8; 8];
    reader.read_exact(&mut len_buf).ok()?;
    let len = u64::from_le_bytes(len_buf) as usize;
    if len > 4096 { return None; } // sanity check
    let mut skip_buf = vec![0u8; len];
    reader.read_exact(&mut skip_buf).ok()?;

    // Read format_version: u32 (4 bytes, little-endian)
    let mut ver_buf = [0u8; 4];
    reader.read_exact(&mut ver_buf).ok()?;
    Some(u32::from_le_bytes(ver_buf))
}

/// Remove stale index files for the same root directory but with a different hash.
///
/// When the user changes `--ext` (e.g., `rs` → `rs,md`), a new index file is
/// created with a different hash. The old index file remains on disk as an orphan.
/// This function cleans up such orphans after a new index is successfully saved.
///
/// Uses `.meta` sidecar for fast root comparison (~200 bytes). Falls back to
/// `read_root_from_index_file` (~100 bytes) if no sidecar exists.
///
/// Only removes files with the same extension (`word-search` or `code-structure`)
/// to avoid accidentally deleting definition indexes when saving content indexes.
pub fn cleanup_stale_same_root_indexes(
    index_base: &std::path::Path,
    newly_saved_path: &std::path::Path,
    root: &str,
    extension: &str,
) {
    let entries = match fs::read_dir(index_base) {
        Ok(e) => e,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let path = entry.path();

        // Only check files with the same extension (e.g., "word-search")
        if path.extension().is_none_or(|e| e != extension) {
            continue;
        }

        // Skip the newly saved file
        if path == newly_saved_path {
            continue;
        }

        // Check root via meta sidecar (fast) or header (fallback)
        let file_root = if let Some(meta) = load_index_meta(&path) {
            Some(meta.root)
        } else {
            read_root_from_index_file(&path)
        };

        if let Some(ref file_root) = file_root
            && path_eq(file_root, root) {
                // Same root, different hash → stale index
                if fs::remove_file(&path).is_ok() {
                    info!(target: "xray::index", extension = extension, path = %path.display(), "cleanup: removed stale index (same root, different extensions)");
                    // Also remove sidecar .meta file
                    let _ = fs::remove_file(meta_path_for(&path));
                }
            }
    }
}

fn valid_git_cache_root(root: &str) -> bool {
    let path = Path::new(root);
    path.is_absolute() && !root.contains('\0')
        && !path.components().any(|c| c == std::path::Component::ParentDir)
}

pub(crate) fn normalized_git_cache_root(path: &Path) -> Option<String> {
    let absolute = fs::canonicalize(path).or_else(|_| std::path::absolute(path)).ok()?;
    let root = absolute.to_str()?;
    let root = if cfg!(windows) {
        if let Some(unc) = root.strip_prefix(r"\\?\UNC\") {
            format!("//{}", unc.replace('\\', "/"))
        } else {
            clean_path(root)
        }
    } else {
        root.to_owned()
    };
    valid_git_cache_root(&root).then_some(root)
}

pub(crate) fn git_cache_root(index_path: &Path) -> Option<String> {
    if !fs::symlink_metadata(meta_path_for(index_path)).ok()?.is_file() {
        return None;
    }
    let meta = load_index_meta(index_path)?;
    (matches!(meta.details, IndexDetails::GitHistory { .. }) && valid_git_cache_root(&meta.root))
        .then_some(meta.root)
}

pub(crate) fn save_git_cache_meta(index_path: &Path, meta: &IndexMeta) {
    let path = meta_path_for(index_path);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(_) => {
            eprintln!("[git-cache] Warning: metadata path is not a regular file: {}", path.display());
            return;
        }
        Err(error) => {
            eprintln!("[git-cache] Warning: cannot check metadata {}: {error}", path.display());
            return;
        }
    }
    save_index_meta(index_path, meta);
}

fn git_cache_cleanup_root(entry: &fs::DirEntry) -> Option<String> {
    if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
        return None;
    }
    let path = entry.path();
    git_cache_root(&path).or_else(|| {
        eprintln!("  Skipped Git-history cache with no usable ownership metadata: {}", path.display());
        None
    })
}

fn remove_git_cache_for_cleanup(path: &Path) -> bool {
    if let Err(error) = fs::remove_file(path) {
        eprintln!("  Failed to remove Git-history cache {}: {error}", path.display());
        return false;
    }
    let meta = meta_path_for(path);
    if let Err(error) = fs::remove_file(&meta)
        && error.kind() != std::io::ErrorKind::NotFound {
        eprintln!("  Failed to remove Git-history metadata {}: {error}", meta.display());
    }
    true
}

/// Remove orphaned index files whose root directory no longer exists on disk.
/// Returns the number of files removed.
/// Reads the root from each file header, or the sidecar for Git history.
pub fn cleanup_orphaned_indexes(index_base: &std::path::Path) -> usize {
    if !index_base.exists() {
        return 0;
    }

    let mut removed = 0;

    if let Ok(entries) = std::fs::read_dir(index_base) {
        for entry in entries.flatten() {
            let path = entry.path();
            let ext = path.extension().and_then(|e| e.to_str());
            if ext == Some("git-history") {
                if let Some(root) = git_cache_cleanup_root(&entry) {
                    match Path::new(&root).try_exists() {
                        Ok(false) if remove_git_cache_for_cleanup(&path) => {
                            removed += 1;
                            eprintln!("  Removed orphaned index: {} (root: {})", path.display(), root);
                        }
                        Err(error) => eprintln!("  Skipped Git-history cache {}: cannot check root {root}: {error}", path.display()),
                        Ok(_) => {}
                    }
                }
                continue;
            }
            if !matches!(ext, Some("file-list") | Some("word-search") | Some("code-structure")) {
                continue;
            }

            if let Some(root) = read_root_from_index_file(&path)
                && !std::path::Path::new(&root).exists()
                    && std::fs::remove_file(&path).is_ok() {
                        removed += 1;
                        eprintln!("  Removed orphaned index: {} (root: {})", path.display(), root);
                        // Also remove sidecar .meta file
                        let _ = std::fs::remove_file(meta_path_for(&path));
                    }
        }
    }

    removed
}

enum IndexTempOwner {
    Legacy,
    Process(u32),
}

fn generated_index_name(name: &str) -> Option<&str> {
    let (stem, ext) = name.rsplit_once('.')?;
    if !matches!(ext, "file-list" | "word-search" | "code-structure" | "git-history") {
        return None;
    }
    let (prefix, hash) = stem.rsplit_once('_')?;
    (!prefix.is_empty()
        && prefix.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
        && hash.len() == 8
        && hash.bytes().all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f')))
        .then_some(ext)
}

fn split_index_temp_name(name: &str) -> Option<(&str, u32)> {
    fn decimal<T: std::str::FromStr>(s: &str) -> Option<T> {
        if s.is_empty() || (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    }

    let (target, fields) = name.strip_prefix('.')?.rsplit_once(".xray_tmp.")?;
    let (pid, rest) = fields.split_once('.')?;
    let (nanos, counter) = rest.split_once('.')?;
    let pid = decimal::<u32>(pid).filter(|&pid| pid != 0)?;
    decimal::<u128>(nanos)?;
    decimal::<u64>(counter)?;
    Some((target, pid))
}

fn index_temp_owner(name: &str) -> Option<IndexTempOwner> {
    if let Some(target) = name.strip_suffix(".tmp") {
        generated_index_name(target)?;
        return Some(IndexTempOwner::Legacy);
    }
    let (target, pid) = split_index_temp_name(name)?;
    if generated_index_name(target).is_some() {
        return Some(IndexTempOwner::Process(pid));
    }
    // The Git writer stages a target which is itself already a staging name.
    let (final_name, outer_pid) = split_index_temp_name(target)?;
    (outer_pid == pid && generated_index_name(final_name) == Some("git-history"))
        .then_some(IndexTempOwner::Process(pid))
}

#[cfg(windows)]
fn index_temp_process_exited(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

    // SAFETY: OpenProcess returns an owned handle or null; only a valid handle is
    // waited on (without blocking) and closed.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return std::io::Error::last_os_error().raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32);
        }
        let status = WaitForSingleObject(process, 0);
        CloseHandle(process);
        status == WAIT_OBJECT_0
    }
}

#[cfg(unix)]
fn index_temp_process_exited(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: PID is positive and signal zero only queries whether it exists.
    let result = unsafe { libc::kill(pid, 0) };
    result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[cfg(not(any(unix, windows)))]
fn index_temp_process_exited(_pid: u32) -> bool {
    false
}

/// Remove stale staging files left behind by crashed atomic index saves.
/// Current writers must also have exited; legacy names have no owner PID.
pub fn cleanup_stale_tmp_files(index_base: &std::path::Path, min_age: std::time::Duration) -> usize {
    if !index_base.exists() {
        return 0;
    }
    let now = std::time::SystemTime::now();
    let mut removed = 0;
    if let Ok(entries) = std::fs::read_dir(index_base) {
        for entry in entries.flatten() {
            let Some(owner) = entry.file_name().to_str().and_then(index_temp_owner) else {
                continue;
            };
            let age_ok = entry.metadata()
                .ok()
                .filter(fs::Metadata::is_file)
                .and_then(|m| m.modified().ok())
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age >= min_age);
            if age_ok && match owner {
                IndexTempOwner::Legacy => true,
                IndexTempOwner::Process(pid) => index_temp_process_exited(pid),
            } {
                let path = entry.path();
                match fs::remove_file(&path) {
                    Ok(()) => {
                        removed += 1;
                        eprintln!("  Removed stale tmp: {}", path.display());
                    }
                    Err(error) => eprintln!("  Failed to remove stale tmp {}: {error}", path.display()),
                }
            }
        }
    }
    removed
}

/// Remove indexes whose ownership matches the given directory.
/// Comparison is case-insensitive on the canonicalized paths on Windows.
/// Returns the number of files removed.
pub fn cleanup_indexes_for_dir(dir: &str, index_base: &std::path::Path) -> usize {
    if !index_base.exists() {
        return 0;
    }

    let target = std::fs::canonicalize(dir)
        .map(|p| clean_path(&p.to_string_lossy()))
        .unwrap_or_else(|_| clean_path(dir));
    let git_target = normalized_git_cache_root(Path::new(dir));

    let mut removed = 0;

    if let Ok(entries) = std::fs::read_dir(index_base) {
        for entry in entries.flatten() {
            let path = entry.path();
            let ext = path.extension().and_then(|e| e.to_str());
            if ext == Some("git-history") {
                if let Some(target) = &git_target
                    && let Some(root) = git_cache_cleanup_root(&entry)
                    && path_eq(&root, target)
                    && remove_git_cache_for_cleanup(&path) {
                    removed += 1;
                    eprintln!("  Removed index for dir '{}': {} (git-history)", dir, path.display());
                }
                continue;
            }
            if !matches!(ext, Some("file-list") | Some("word-search") | Some("code-structure")) {
                continue;
            }

            if let Some(root) = read_root_from_index_file(&path) {
                let root_canonical = std::fs::canonicalize(&root)
                    .map(|p| clean_path(&p.to_string_lossy()))
                    .unwrap_or_else(|_| clean_path(&root));
                if path_eq(&root_canonical, &target)
                    && std::fs::remove_file(&path).is_ok() {
                        removed += 1;
                        eprintln!("  Removed index for dir '{}': {} ({})",
                            dir, path.display(), ext.unwrap_or("?"));
                        // Also remove sidecar .meta file
                        let _ = std::fs::remove_file(meta_path_for(&path));
                    }
            }
        }
    }

    removed
}

// ─── Index building ──────────────────────────────────────────────────

pub fn build_index(args: &IndexArgs) -> Result<FileIndex, SearchError> {
    let root = fs::canonicalize(&args.dir)
        .map_err(|_| SearchError::DirNotFound(args.dir.clone()))?;
    let root_str = clean_path(&root.to_string_lossy());

    eprintln!("Indexing {}...", root_str);
    let start = Instant::now();

    let mut builder = WalkBuilder::new(&root);
    builder.follow_links(true);
    builder.hidden(!args.hidden);
    builder.git_ignore(!args.no_ignore);
    builder.git_global(!args.no_ignore);
    builder.git_exclude(args.respect_git_exclude);

    let thread_count = if args.threads == 0 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    } else {
        args.threads
    };
    builder.threads(thread_count);

    let entries: Mutex<Vec<FileEntry>> = Mutex::new(Vec::new());

    let walk_start = Instant::now();
    builder.build_parallel().run(|| {
        let entries = &entries;
        Box::new(move |result| {
            if let Ok(entry) = result {
                let path = clean_path(&entry.path().to_string_lossy());
                let metadata = entry.metadata().ok();
                let (size, modified, is_dir) = if let Some(m) = metadata {
                    let mod_time = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    (m.len(), mod_time, m.is_dir())
                } else {
                    (0, 0, false)
                };

                let fe = FileEntry {
                    path,
                    size,
                    modified,
                    is_dir,
                };

                entries.lock().unwrap_or_else(|e| e.into_inner()).push(fe);
            }
            ignore::WalkState::Continue
        })
    });

    let entries = recover_mutex(entries, "file-index");
    let walk_elapsed = walk_start.elapsed();
    let count = entries.len();

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();

    let index = FileIndex {
        root: root_str,
        format_version: FILE_INDEX_VERSION,
        created_at: now,
        max_age_secs: args.max_age_hours * 3600,
        entries,
        respect_git_exclude: args.respect_git_exclude,
        hidden: args.hidden,
        no_ignore: args.no_ignore,
    };

    let elapsed = start.elapsed();
    log_phase("fileListBuild", &[
        ("fileListWalkMs", format_duration_ms(walk_elapsed)),
        ("fileListEntries", count.to_string()),
        ("fileListTotalBuildMs", format_duration_ms(elapsed)),
        ("fileListThreadCount", thread_count.to_string()),
    ]);
    eprintln!(
        "Indexed {} entries in {:.3}s",
        count,
        elapsed.as_secs_f64()
    );

    Ok(index)
}

// ─── Content index building ──────────────────────────────────────────

#[cfg(test)]
pub(crate) mod build_counts {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{LazyLock, Mutex};

    #[derive(Default)]
    struct Counts {
        calls: [usize; 2],
        remove_saved_content: bool,
        clock: Option<u64>,
        after_read: [Option<ReadBarrier>; 2],
    }

    type ReadBarrier = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);

    static COUNTS: LazyLock<Mutex<HashMap<PathBuf, Counts>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    pub(crate) struct Probe {
        root: PathBuf,
    }

    impl Probe {
        pub(crate) fn new(root: &str) -> Self {
            let root = std::fs::canonicalize(root).unwrap();
            let mut counts = COUNTS.lock().unwrap();
            assert!(!counts.contains_key(&root));
            counts.insert(root.clone(), Counts::default());
            Self { root }
        }

        pub(crate) fn counts(&self) -> [usize; 2] {
            COUNTS.lock().unwrap()[&self.root].calls
        }

        pub(crate) fn remove_next_saved_content(&self) {
            COUNTS.lock().unwrap().get_mut(&self.root).unwrap().remove_saved_content = true;
        }

        pub(crate) fn set_clock(&self, timestamp: u64) {
            COUNTS.lock().unwrap().get_mut(&self.root).unwrap().clock = Some(timestamp);
        }

        pub(crate) fn pause_after_read(&self, definition: bool) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
            let (reached, entered) = std::sync::mpsc::channel();
            let (resume, release) = std::sync::mpsc::channel();
            COUNTS.lock().unwrap().get_mut(&self.root).unwrap().after_read[usize::from(definition)] =
                Some((reached, release));
            (entered, resume)
        }
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            COUNTS.lock().unwrap().remove(&self.root);
        }
    }

    pub(crate) fn record(root: &Path, definition: bool) {
        if let Some(counts) = COUNTS.lock().unwrap().get_mut(root) {
            counts.calls[usize::from(definition)] += 1;
        }
    }

    pub(crate) fn after_content_save(root: &str, path: &Path) {
        let Ok(root) = std::fs::canonicalize(root) else { return; };
        let remove = COUNTS.lock().unwrap().get_mut(&root)
            .is_some_and(|counts| std::mem::take(&mut counts.remove_saved_content));
        if remove {
            std::fs::remove_file(path).unwrap();
        }
    }

    pub(crate) fn clock(root: &Path) -> Option<u64> {
        COUNTS.lock().unwrap().get(root).and_then(|counts| counts.clock)
    }

    pub(crate) fn after_read(root: &Path, definition: bool) {
        let barrier = COUNTS.lock().unwrap().get_mut(root)
            .and_then(|counts| counts.after_read[usize::from(definition)].take());
        if let Some((reached, release)) = barrier {
            reached.send(()).unwrap();
            release.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        }
    }
}

pub(crate) fn build_timestamp(_root: &std::path::Path) -> u64 {
    #[cfg(test)]
    if let Some(timestamp) = build_counts::clock(_root) {
        return timestamp;
    }
    crate::current_unix_secs().unwrap_or_default()
}

pub fn build_content_index(args: &ContentIndexArgs) -> Result<ContentIndex, SearchError> {
    let root = fs::canonicalize(&args.dir)
        .map_err(|_| SearchError::DirNotFound(args.dir.clone()))?;
    #[cfg(test)]
    build_counts::record(&root, false);
    let root_str = clean_path(&root.to_string_lossy());
    let extensions: Vec<String> = args.ext.split(',').map(|s| s.trim().to_lowercase()).collect();
    validate_content_extensions(&extensions)?;

    eprintln!(
        "Building content index for {} (extensions: {})...",
        root_str,
        extensions.join(", ")
    );
    let start = Instant::now();
    let scan_start = build_timestamp(&root);

    let mut builder = WalkBuilder::new(&root);
    builder.follow_links(true);
    builder.hidden(!args.hidden);
    builder.git_ignore(!args.no_ignore);
    builder.git_global(!args.no_ignore);
    builder.git_exclude(args.respect_git_exclude);

    let thread_count = if args.threads == 0 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    } else {
        args.threads
    };
    builder.threads(thread_count);

    let extensions: Arc<[String]> = extensions.into();
    let file_data: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    let read_errors = std::sync::atomic::AtomicUsize::new(0);
    let lossy_file_count = std::sync::atomic::AtomicUsize::new(0);
    let worker_panic_count = std::sync::atomic::AtomicUsize::new(0);
    let files_discovered = std::sync::atomic::AtomicUsize::new(0);
    let bytes_read = std::sync::atomic::AtomicU64::new(0);
    let read_nanos = std::sync::atomic::AtomicU64::new(0);

    let walk_start = Instant::now();
    builder.build_parallel().run(|| {
        let extensions = Arc::clone(&extensions);
        let file_data = &file_data;
        let read_errors = &read_errors;
        let lossy_file_count = &lossy_file_count;
        let files_discovered = &files_discovered;
        let bytes_read = &bytes_read;
        let read_nanos = &read_nanos;
        Box::new(move |result| {
            if let Ok(entry) = result {
                if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                    return ignore::WalkState::Continue;
                }
                let ext_match = entry
                    .path()
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| extensions.iter().any(|x| x.eq_ignore_ascii_case(e)));
                if !ext_match {
                    return ignore::WalkState::Continue;
                }
                files_discovered.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let path = clean_path(&entry.path().to_string_lossy());
                let read_start = Instant::now();
                match read_file_lossy(entry.path()) {
                    Ok((content, was_lossy)) => {
                        read_nanos.fetch_add(read_start.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
                        bytes_read.fetch_add(content.len() as u64, std::sync::atomic::Ordering::Relaxed);
                        if was_lossy {
                            lossy_file_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            warn!(target: "xray::index", path = %path, "content-index: lossy UTF-8 conversion");
                        }
                        file_data.lock().unwrap_or_else(|e| e.into_inner()).push((path, content));
                    }
                    Err(e) => {
                        read_nanos.fetch_add(read_start.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
                        read_errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        warn!(target: "xray::index", path = %path, error = %e, "content-index: failed to read file");
                    }
                }
            }
            ignore::WalkState::Continue
        })
    });

    let mut file_data = recover_mutex(file_data, "content-index");
    let walk_elapsed = walk_start.elapsed();
    let file_count = file_data.len();
    let files_discovered = files_discovered.load(std::sync::atomic::Ordering::Relaxed);
    let read_errors = read_errors.load(std::sync::atomic::Ordering::Relaxed);
    let lossy_file_count = lossy_file_count.load(std::sync::atomic::Ordering::Relaxed);
    let bytes_read = bytes_read.load(std::sync::atomic::Ordering::Relaxed);
    let read_elapsed = Duration::from_nanos(read_nanos.load(std::sync::atomic::Ordering::Relaxed));
    let min_len = args.min_token_len;
    log_phase("contentBuildWalk", &[
        ("contentWalkMs", format_duration_ms(walk_elapsed)),
        ("contentFilesDiscovered", files_discovered.to_string()),
        ("contentFilesRead", file_count.to_string()),
        ("contentBytesRead", bytes_read.to_string()),
        ("contentReadMs", format_duration_ms(read_elapsed)),
        ("contentReadErrors", read_errors.to_string()),
        ("contentLossyUtf8", lossy_file_count.to_string()),
        ("contentThreadCount", thread_count.to_string()),
    ]);
    log_memory(&format!("content-build: after file walk ({} files)", file_count));

    // ─── Chunked parallel tokenization ─────────────────────────
    // Instead of tokenizing ALL files at once (peak: file_data + ALL chunk_results),
    // we drain file_data in macro-chunks of 4096. Each drain() call moves
    // ownership of String contents out of file_data, allowing them to be freed
    // after each chunk is tokenized and merged. This reduces peak memory by
    // ~300-500 MB because only 1 chunk's worth of file contents + tokenization
    // results are alive at a time.
    let num_tok_threads = thread_count.max(1);

    let mut files: Vec<String> = Vec::with_capacity(file_count);
    let mut file_token_counts: Vec<u32> = Vec::with_capacity(file_count);
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    let mut total_tokens: u64 = 0;

    const CONTENT_CHUNK_SIZE: usize = 4096;
    let total_chunks = file_count.div_ceil(CONTENT_CHUNK_SIZE).max(1);
    let tokenize_start = Instant::now();
    let mut merge_elapsed = Duration::ZERO;

    for chunk_idx in 0..total_chunks {
        let drain_count = file_data.len().min(CONTENT_CHUNK_SIZE);
        let chunk: Vec<(String, String)> = file_data.drain(..drain_count).collect();
        // Drained entries' String contents are now owned by `chunk`.
        // file_data backing array shrinks logically but Vec capacity stays (~3MB, negligible).

        let base_file_id = (chunk_idx * CONTENT_CHUNK_SIZE) as u32;

        // Parallel tokenize this chunk (num_tok_threads sub-chunks)
        let sub_chunk_size = chunk.len().div_ceil(num_tok_threads).max(1);

        let chunk_results: Vec<_> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .chunks(sub_chunk_size)
                .enumerate()
                .map(|(sub_idx, sub_chunk)| {
                    let sub_base_id = base_file_id + (sub_idx * sub_chunk_size) as u32;
                    s.spawn(move || {
                        let mut local_files: Vec<String> = Vec::with_capacity(sub_chunk.len());
                        let mut local_counts: Vec<u32> = Vec::with_capacity(sub_chunk.len());
                        let mut local_index: HashMap<String, Vec<Posting>> = HashMap::new();
                        let mut local_total: u64 = 0;

                        for (i, (path, content)) in sub_chunk.iter().enumerate() {
                            let file_id = sub_base_id + i as u32;
                            local_files.push(path.clone());
                            let mut file_tokens: HashMap<String, Vec<u32>> = HashMap::new();
                            let mut file_total: u32 = 0;

                            for (line_num, line) in content.lines().enumerate() {
                                for token in tokenize(line, min_len) {
                                    local_total += 1;
                                    file_total += 1;
                                    file_tokens
                                        .entry(token)
                                        .or_default()
                                        .push((line_num + 1) as u32);
                                }
                            }

                            local_counts.push(file_total);

                            for (token, lines) in file_tokens {
                                local_index
                                    .entry(token)
                                    .or_default()
                                    .push(Posting { file_id, lines });
                            }
                        }

                        (local_files, local_counts, local_index, local_total)
                    })
                })
                .collect();

            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| {
                eprintln!("[WARN] Worker thread panicked during content index building");
                worker_panic_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                (Vec::new(), Vec::new(), HashMap::new(), 0u64)
            })).collect()
        });

        // Merge this chunk's results into global accumulators
        let merge_start = Instant::now();
        for (local_files, local_counts, local_index, local_total) in chunk_results {
            files.extend(local_files);
            file_token_counts.extend(local_counts);
            total_tokens += local_total;
            for (token, postings) in local_index {
                index.entry(token).or_default().extend(postings);
            }
        }
        merge_elapsed = merge_elapsed.saturating_add(merge_start.elapsed());
        // chunk + chunk_results are DROPPED here — memory freed

        log_memory(&format!(
            "content-build: chunk {}/{} ({} tokens so far)",
            chunk_idx + 1, total_chunks, index.len()
        ));
        force_mimalloc_collect();
    }
    // file_data is now empty (all entries drained)
    drop(file_data);
    let tokenize_elapsed = tokenize_start.elapsed();
    let tokenize_only_elapsed = tokenize_elapsed.checked_sub(merge_elapsed).unwrap_or(Duration::ZERO);

    let unique_tokens = index.len();
    log_memory(&format!("content-build: after all chunks ({} tokens)", unique_tokens));

    // IDX-008: load `worker_panics` AFTER the chunked tokenization loop.
    // The previous early load (right after the file walk) captured a snapshot
    // before any tokenization-thread panics could be recorded, so panics in the
    // tokenization phase were silently dropped from the persisted index.
    let worker_panics = worker_panic_count.load(std::sync::atomic::Ordering::Relaxed);

    // Build trigram index from inverted index tokens
    let trigram_start = Instant::now();
    let trigram = build_trigram_index_from_tokens(index.keys().cloned().collect(), thread_count);
    let trigram_elapsed = trigram_start.elapsed();
    eprintln!(
        "Trigram index: {} trigrams, {} tokens",
        trigram.trigram_map.len(),
        trigram.tokens.len()
    );
    log_memory("content-build: after trigram build");

    let elapsed = start.elapsed();
    log_phase("contentBuildComplete", &[
        ("contentWalkMs", format_duration_ms(walk_elapsed)),
        ("contentFilesDiscovered", files_discovered.to_string()),
        ("contentFilesRead", file_count.to_string()),
        ("contentBytesRead", bytes_read.to_string()),
        ("contentReadMs", format_duration_ms(read_elapsed)),
        ("contentTokenizeMs", format_duration_ms(tokenize_only_elapsed)),
        ("contentTokenCount", total_tokens.to_string()),
        ("contentMergeMs", format_duration_ms(merge_elapsed)),
        ("contentTrigramBuildMs", format_duration_ms(trigram_elapsed)),
        ("contentTotalBuildMs", format_duration_ms(elapsed)),
        ("contentThreadCount", thread_count.to_string()),
        ("contentReadErrors", read_errors.to_string()),
        ("contentLossyUtf8", lossy_file_count.to_string()),
        ("contentWorkerPanics", worker_panics.to_string()),
    ]);

    eprintln!(
        "Indexed {} files, {} unique tokens ({} total) in {:.3}s ({} read errors, {} lossy-utf8)",
        file_count, unique_tokens, total_tokens, elapsed.as_secs_f64(),
        read_errors, lossy_file_count
    );

    #[cfg(test)]
    build_counts::after_read(&root, false);
    Ok(ContentIndex {
        root: root_str,
        format_version: CONTENT_INDEX_VERSION,
        created_at: scan_start,
        max_age_secs: args.max_age_hours * 3600,
        files,
        index,
        file_tokens: Vec::new(),
        file_tokens_authoritative: false,
        total_tokens,
        extensions: extensions.to_vec(),
        file_token_counts,
        trigram,
        trigram_dirty: false,
        trigram_generation: 0,
        publication_generation: 0,
        path_to_id: None,
        read_errors,
        lossy_file_count,
        worker_panics,
        respect_git_exclude: args.respect_git_exclude,
        hidden: args.hidden,
        no_ignore: args.no_ignore,
    })
}

/// Build a trigram index from the inverted index's token keys.
/// Uses `max_threads=0` (auto) — callers with a thread budget should use
/// `build_trigram_index_from_tokens` directly.
#[cfg(test)]
pub fn build_trigram_index(inverted: &HashMap<String, Vec<Posting>>) -> TrigramIndex {
    build_trigram_index_from_tokens(inverted.keys().cloned().collect(), 0)
}

/// Build a trigram index from a list of tokens.
/// `max_threads`: 0 = auto (available_parallelism), >0 = cap thread count.
pub fn build_trigram_index_from_tokens(mut tokens: Vec<String>, max_threads: usize) -> TrigramIndex {
    tokens.sort();

    let auto_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let capped = if max_threads > 0 { auto_threads.min(max_threads) } else { auto_threads };
    let num_threads = capped.min(tokens.len().div_ceil(1000).max(1)); // at least 1000 tokens per thread

    if num_threads <= 1 || tokens.len() < 2000 {
        // Small index — serial path (avoids thread spawn overhead)
        let mut trigram_map: HashMap<String, Vec<u32>> = HashMap::new();
        for (idx, token) in tokens.iter().enumerate() {
            for trigram in generate_trigrams(token) {
                trigram_map.entry(trigram).or_default().push(idx as u32);
            }
        }
        // A token like "01010" generates trigram "010" twice, pushing the same
        // idx consecutively. Dedup removes these adjacent duplicates.
        for list in trigram_map.values_mut() {
            list.dedup();
        }
        return TrigramIndex { tokens, trigram_map, ..Default::default() };
    }

    // Parallel: split tokens into chunks, build local trigram maps, merge.
    let chunk_size = tokens.len().div_ceil(num_threads).max(1);
    let local_maps: Vec<HashMap<String, Vec<u32>>> = std::thread::scope(|s| {
        let handles: Vec<_> = tokens
            .chunks(chunk_size)
            .enumerate()
            .map(|(chunk_idx, chunk)| {
                let base = chunk_idx * chunk_size;
                s.spawn(move || {
                    let mut local: HashMap<String, Vec<u32>> = HashMap::new();
                    for (i, token) in chunk.iter().enumerate() {
                        let global_idx = (base + i) as u32;
                        for trigram in generate_trigrams(token) {
                            local.entry(trigram).or_default().push(global_idx);
                        }
                    }
                    local
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("trigram worker panicked")).collect()
    });

    // Merge local maps. Each local map has sorted indices (tokens were sorted,
    // chunk indices are monotonically increasing within each chunk).
    // Merging N sorted sublists preserves sorted order.
    let mut trigram_map: HashMap<String, Vec<u32>> = HashMap::new();
    for local in local_maps {
        for (trigram, indices) in local {
            trigram_map.entry(trigram).or_default().extend(indices);
        }
    }
    // Indices are already in sorted order (each chunk processes a contiguous
    // range of the globally-sorted tokens array, and chunks are merged in
    // order), so dedup without re-sorting.
    for list in trigram_map.values_mut() {
        list.dedup();
    }

    TrigramIndex { tokens, trigram_map, ..Default::default() }
}

#[cfg(test)]
#[path = "index_tests.rs"]
mod index_tests;
