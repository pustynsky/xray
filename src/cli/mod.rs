//! CLI layer: argument parsing, command dispatch, and subcommand implementations.

pub mod args;
mod info;
mod serve;
mod shared_backend;
mod workspace_profiles;

pub use args::*;

use clap::{Parser, Subcommand};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Instant;

use regex::Regex;

use crate::{
    build_content_index, build_index, cleanup_indexes_for_dir, cleanup_orphaned_indexes, cleanup_stale_tmp_files,
    content_index_path_for, find_content_index_for_dir,
    index_dir, index_path_for, load_index,
    save_content_index, save_index, tokenize,
    FileIndex, SearchError, DEFAULT_MIN_TOKEN_LEN,
};
use crate::definitions;
use crate::mcp::handlers::token_regex::{
    expand_regex_terms_preserving_duplicates as expand_shared_regex_terms,
};
use crate::mcp::handlers::utils::normalize_path_sep;

// ─── CLI ─────────────────────────────────────────────────────────────

/// High-performance code search engine with inverted indexing and AST-based code intelligence
#[derive(Parser, Debug)]
#[command(
    name = "xray",
    version,
    author = "Sergey Pustynsky",
    long_version = concat!(
        env!("CARGO_PKG_VERSION"), " (built ", env!("BUILD_DATETIME"), ")\n",
        "Author: Sergey Pustynsky\n",
        "License: MIT OR Apache-2.0"
    ),
    about,
    after_help = "\
Run 'xray <COMMAND> --help' for detailed options and examples.\n\
Common options: -d <DIR> (directory), -e <EXT> (extension filter), -c (count only)"
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub(crate) enum Commands {
    /// Build a file index for a directory
    Index(IndexArgs),

    /// Search using a pre-built index (instant results)
    Fast(FastArgs),

    /// Show index info or list indexed directories
    Info,

    /// Build an inverted (content) index for text/code files
    ContentIndex(ContentIndexArgs),

    /// Search file contents using inverted index (instant grep).
    Grep(GrepArgs),

    /// Start MCP (Model Context Protocol) server over stdio.
    Serve(ServeArgs),

    /// Start MCP using the local profile for the current workspace.
    ServeWorkspace(workspace_profiles::WorkspaceServeArgs),

    /// Build a code definition index (classes, methods, interfaces, etc.)
    DefIndex(definitions::DefIndexArgs),

    /// Audit definition index coverage (load from disk, no rebuild)
    DefAudit(definitions::DefAuditArgs),

    /// Remove orphaned index files, or indexes for a specific directory.
    Cleanup(CleanupArgs),

    /// Show best practices and tips.
    Tips,

    /// Create a stale content index with format_version=0 (for E2E testing).
    #[command(hide = true)]
    TestCreateStaleIndex(TestCreateStaleIndexArgs),
}

// ─── Main entry point ───────────────────────────────────────────────

pub fn run() {
    let cli = Cli::parse();

    let result = match cli.command {
        Commands::Index(args) => cmd_index(args),
        Commands::Fast(args) => cmd_fast(args),
        Commands::Info => { info::cmd_info(); Ok(()) },
        Commands::ContentIndex(args) => cmd_content_index(args),
        Commands::Grep(args) => cmd_grep(args),
        Commands::Serve(args) => shared_backend::run(args).map_err(SearchError::Io),
        Commands::ServeWorkspace(args) => workspace_profiles::run(args).map_err(SearchError::Io),
        Commands::DefIndex(args) => cmd_def_index(args),
        Commands::DefAudit(args) => cmd_def_audit(args),
        Commands::Cleanup(args) => {
            let idx_base = index_dir();
            if let Some(ref dir) = args.dir {
                eprintln!("Removing indexes for directory '{}' from {}...", dir, idx_base.display());
                let removed = cleanup_indexes_for_dir(dir, &idx_base);
                if removed == 0 {
                    eprintln!("No indexes found for '{}'.", dir);
                } else {
                    eprintln!("Removed {} index file(s) for '{}'.", removed, dir);
                }
            } else {
                eprintln!("Scanning for orphaned indexes in {}...", idx_base.display());
                let removed = cleanup_orphaned_indexes(&idx_base);
                // MINOR-5: also sweep stale `.tmp` sidecars (older than 1h to avoid
                // racing with a concurrently-running xray process).
                let tmp_removed = cleanup_stale_tmp_files(
                    &idx_base,
                    std::time::Duration::from_secs(60 * 60),
                );
                if removed == 0 && tmp_removed == 0 {
                    eprintln!("No orphaned indexes found.");
                } else {
                    eprintln!(
                        "Removed {} orphaned index file(s) and {} stale tmp file(s).",
                        removed, tmp_removed,
                    );
                }
            }
            Ok(())
        },
        Commands::Tips => {
            let all_exts: Vec<String> = crate::definitions::definition_extensions()
                .iter().map(|s| s.to_string()).collect();
            print!("{}", crate::tips::render_cli(&all_exts));
            Ok(())
        },
        Commands::TestCreateStaleIndex(args) => cmd_test_create_stale_index(args),
    };

    if let Err(e) = result {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }
}

// ─── Small commands ─────────────────────────────────────────────────

/// Hidden test helper: build a content index then overwrite format_version.
fn cmd_test_create_stale_index(args: TestCreateStaleIndexArgs) -> Result<(), SearchError> {
    let idx_base = index_dir();
    // Build a real content index first
    // respect_git_exclude: false is intentional — this is a test-only utility
    // used by E2E tests to simulate stale indexes. Production paths propagate
    // the flag from ServeArgs / CLI args; this helper does not expose it.
    let mut idx = build_content_index(&ContentIndexArgs {
        dir: args.dir.clone(),
        ext: args.ext.clone(),
        max_age_hours: 24,
        hidden: false,
        no_ignore: false, respect_git_exclude: false,
        threads: 0,
        min_token_len: 2,
    })?;
    // Override format_version to simulate stale/old index
    idx.format_version = args.version;
    save_content_index(&idx, &idx_base)?;
    let exts_str = idx.extensions.join(",");
    let path = content_index_path_for(&idx.root, &exts_str, &idx_base);
    eprintln!("Created stale content index (version={}) at {}", args.version, path.display());
    Ok(())
}

fn cmd_index(args: IndexArgs) -> Result<(), SearchError> {
    let idx_base = index_dir();
    let index = build_index(&args)?;
    save_index(&index, &idx_base)?;
    let path = index_path_for(&args.dir, &idx_base);
    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    eprintln!(
        "Index saved to {} ({:.1} MB)",
        path.display(),
        size as f64 / 1_048_576.0
    );
    Ok(())
}

fn cmd_content_index(args: ContentIndexArgs) -> Result<(), SearchError> {
    let idx_base = index_dir();
    let exts_str = args.ext.clone();
    let index = build_content_index(&args)?;
    save_content_index(&index, &idx_base)?;
    let path = content_index_path_for(&args.dir, &exts_str, &idx_base);
    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    eprintln!(
        "Content index saved to {} ({:.1} MB)",
        path.display(),
        size as f64 / 1_048_576.0
    );
    Ok(())
}

fn cmd_def_index(args: definitions::DefIndexArgs) -> Result<(), SearchError> {
    let idx_base = index_dir();
    let index = definitions::build_definition_index(&args);
    definitions::save_definition_index(&index, &idx_base)?;
    eprintln!("[def-index] Done! {} definitions from {} files",
        index.definitions.len(), index.files.len());
    Ok(())
}

fn cmd_def_audit(args: definitions::DefAuditArgs) -> Result<(), SearchError> {
    let idx_base = index_dir();
    let exts = args.ext.split(',').map(|s| s.trim().to_lowercase()).collect::<Vec<_>>().join(",");

    let index = match definitions::load_definition_index(&args.dir, &exts, &idx_base) {
        Ok(idx) => idx,
        Err(_) => {
            eprintln!("[def-audit] No definition index found for dir='{}' ext='{}'. Run 'xray def-index' first.", args.dir, args.ext);
            return Ok(());
        }
    };

    let files_with_defs = index.file_index.len();
    let total_files = index.files.len();
    let files_without_defs = index.empty_file_ids.len();

    eprintln!("[def-audit] Index: {} total files, {} with definitions, {} without definitions",
        total_files, files_with_defs, files_without_defs);
    eprintln!("[def-audit] {} definitions, {} read errors, {} lossy-UTF8 files",
        index.definitions.len(), index.parse_errors, index.lossy_file_count);

    let suspicious: Vec<_> = index.empty_file_ids.iter()
        .filter(|(_, size)| *size > args.min_bytes)
        .collect();

    if suspicious.is_empty() {
        eprintln!("[def-audit] No suspicious files (all files >{}B have definitions). ✓", args.min_bytes);
    } else {
        eprintln!("[def-audit] {} suspicious files (>{}B with 0 definitions):",
            suspicious.len(), args.min_bytes);
        for (fid, size) in &suspicious {
            let path = index.files.get(*fid as usize).map(|s| s.as_str()).unwrap_or("?");
            eprintln!("  {} ({} bytes)", path, size);
        }
    }

    if args.show_lossy && index.lossy_file_count > 0 {
        eprintln!("\n[def-audit] Files with lossy UTF-8 conversion:");
        // We don't store the list of lossy paths in the index (only count),
        // so we can't enumerate them here. Re-run def-index to see warnings.
        eprintln!("  (lossy file paths are logged during def-index build, not stored in index)");
        eprintln!("  Re-run: xray def-index --dir {} --ext {} 2>&1 | findstr /i \"lossy\"", args.dir, args.ext);
    }

    Ok(())
}





// ─── cmd_fast ───────────────────────────────────────────────────────

fn load_fast_index(dir: &str, auto_reindex: bool, respect_git_exclude: bool, idx_base: &Path) -> Result<FileIndex, SearchError> {
    let path = index_path_for(dir, idx_base);
    let index = match load_index(dir, idx_base) {
        Ok(idx) => {
            if idx.is_stale() && auto_reindex {
                eprintln!("Index is stale, rebuilding...");
                let effective_respect = resolve_respect_git_exclude(
                    "file",
                    Some(idx.respect_git_exclude),
                    respect_git_exclude,
                );
                let new_index = build_index(&IndexArgs {
                    dir: dir.to_string(), max_age_hours: idx.max_age_secs / 3600,
                    hidden: idx.hidden, no_ignore: idx.no_ignore, respect_git_exclude: effective_respect, threads: 0,
                })?;
                if let Err(e) = save_index(&new_index, idx_base) {
                    eprintln!("Warning: failed to save updated index: {}", e);
                }
                new_index
            } else {
                if idx.is_stale() {
                    eprintln!("Warning: index is stale (use 'xray index -d {}' to rebuild)", dir);
                }
                idx
            }
        }
        Err(err) => {
            match fs::symlink_metadata(&path) {
                Ok(_) => return Err(cache_rebuild_required(err, dir, "index", None)),
                Err(io) if io.kind() == std::io::ErrorKind::NotFound => {}
                Err(io) => return Err(io.into()),
            }
            eprintln!("No index found for '{}'. Building one now...", dir);
            let new_index = build_index(&IndexArgs {
                dir: dir.to_string(), max_age_hours: 24,
                hidden: false, no_ignore: false, respect_git_exclude, threads: 0,
            })?;
            if let Err(e) = save_index(&new_index, idx_base) {
                eprintln!("Warning: failed to save index: {}", e);
            }
            new_index
        }
    };
    Ok(index)
}

fn cmd_fast(args: FastArgs) -> Result<(), SearchError> {
    if args.pattern.trim().is_empty() {
        return Err(SearchError::InvalidArgs("Pattern must not be empty.".to_string()));
    }
    let start = Instant::now();
    let idx_base = index_dir();
    let index = load_fast_index(&args.dir, args.auto_reindex, args.respect_git_exclude, &idx_base)?;
    let load_elapsed = start.elapsed();

    let pattern = if args.ignore_case { args.pattern.to_lowercase() } else { args.pattern.clone() };

    let re = if args.regex {
        let pat = if args.ignore_case { format!("(?i){}", args.pattern) } else { args.pattern.clone() };
        match Regex::new(&pat) {
            Ok(r) => Some(r),
            Err(e) => return Err(SearchError::InvalidRegex { pattern: pat, source: e }),
        }
    } else {
        None
    };

    let search_start = Instant::now();
    let mut match_count = 0usize;

    for entry in &index.entries {
        if args.dirs_only && !entry.is_dir { continue; }
        if args.files_only && entry.is_dir { continue; }
        if let Some(min) = args.min_size && entry.size < min { continue; }
        if let Some(max) = args.max_size && entry.size > max { continue; }
        if let Some(ref ext) = args.ext {
            let matches_ext = Path::new(&entry.path).extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext));
            if !matches_ext { continue; }
        }

        let name = Path::new(&entry.path).file_name().and_then(|n| n.to_str()).unwrap_or("");
        let search_name = if args.ignore_case { name.to_lowercase() } else { name.to_string() };

        let matched = if let Some(ref re) = re { re.is_match(&search_name) } else { search_name.contains(&pattern) };
        if matched {
            match_count += 1;
            if !args.count {
                if entry.is_dir { println!("[DIR]  {}", entry.path); }
                else { println!("       {}", entry.path); }
            }
        }
    }

    let search_elapsed = search_start.elapsed();
    let total_elapsed = start.elapsed();
    eprintln!("\n{} matches found among {} indexed entries", match_count, index.entries.len());
    eprintln!("Index load: {:.3}s | Search: {:.6}s | Total: {:.3}s",
        load_elapsed.as_secs_f64(), search_elapsed.as_secs_f64(), total_elapsed.as_secs_f64());
    Ok(())
}

// ─── cmd_grep helpers ───────────────────────────────────────────────

use crate::ContentIndex;
use std::time::Duration;

/// Check if a file path passes extension + exclude_dir + exclude filters.
fn file_matches_filters(
    file_path: &str,
    ext: &Option<Vec<String>>,
    exclude_dir: &[String],
    exclude: &[String],
) -> bool {
    if let Some(ext) = ext {
        let m = Path::new(file_path).extension().and_then(|e| e.to_str())
            .is_some_and(|e| ext.iter().any(|ext| e.eq_ignore_ascii_case(ext)));
        if !m { return false; }
    }
    if !exclude_dir.is_empty() || !exclude.is_empty() {
        let path_lower = normalize_path_sep(file_path).to_lowercase();
        if exclude_dir.iter().chain(exclude)
            .any(|excl| path_lower.contains(&normalize_path_sep(excl).to_lowercase())) {
            return false;
        }
    }
    true
}

/// Display a single file's matching lines with context (shared by phrase and token search).
fn display_lines_with_context(
    file_path: &str,
    match_line_numbers: &[u32],
    ctx_before: usize,
    ctx_after: usize,
) -> Result<(), SearchError> {
    let (content, _) = code_xray::read_file_lossy(Path::new(file_path)).map_err(|error| {
        std::io::Error::new(error.kind(), format!("Cannot read source lines from '{file_path}': {error}"))
    })?;
    let lines_vec: Vec<&str> = content.lines().collect();
    let total_lines = lines_vec.len();
    let mut lines_to_show: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    let mut match_lines_set: std::collections::HashSet<usize> = std::collections::HashSet::new();
    for &ln in match_line_numbers {
        let idx = (ln as usize).saturating_sub(1);
        if idx < total_lines {
            match_lines_set.insert(idx);
            let s = idx.saturating_sub(ctx_before);
            let e = (idx + ctx_after).min(total_lines - 1);
            for i in s..=e { lines_to_show.insert(i); }
        }
    }
    let mut prev: Option<usize> = None;
    for &idx in &lines_to_show {
        if let Some(p) = prev && idx > p + 1 { println!("--"); }
        let marker = if match_lines_set.contains(&idx) { ">" } else { " " };
        println!("{}{}:{}: {}", marker, file_path, idx + 1, lines_vec[idx]);
        prev = Some(idx);
    }
    if !lines_to_show.is_empty() { println!(); }
    Ok(())
}

/// Resolve the effective `respect_git_exclude` value for an auto-rebuild path.
///
/// Prefers the persisted value (from the existing index) over the CLI flag.
/// When the two disagree, emits a warning so the user is aware that their
/// new flag value did NOT take effect (use an explicit rebuild command to
/// flip the persisted value). When there is no persisted value (legacy
/// pre-v3 indexes), falls back to the CLI flag.
///
/// See `docs/bug-reports/2026-04-23_417f315_cli-auto-rebuild-loses-flag.md`.
pub(crate) fn resolve_respect_git_exclude(
    index_kind: &str,
    persisted: Option<bool>,
    cli_flag: bool,
) -> bool {
    match persisted {
        Some(p) if p != cli_flag => {
            eprintln!(
                "Warning: {} index was built with --respect-git-exclude={}, but current invocation requested --respect-git-exclude={}. \
                 Preserving persisted value to avoid silently flipping the index. \
                 Use an explicit `xray index-content` / `xray index` command to change the persisted setting.",
                index_kind, p, cli_flag,
            );
            p
        }
        Some(p) => p,
        None => cli_flag,
    }
}

/// Load content index, handle stale/missing/auto-reindex.
fn cache_rebuild_required(err: SearchError, dir: &str, command: &str, ext: Option<&str>) -> SearchError {
    let extensions = ext.map(|ext| format!(" -e \"{ext}\"")).unwrap_or_default();
    SearchError::InvalidArgs(format!(
        "{err}\nRefusing to replace an existing cache: its traversal options cannot be recovered safely.\n\
         Rebuild explicitly: xray {command} -d \"{dir}\"{extensions}\n\
         Deliberately choose --hidden and --no-ignore (include or omit each to select the intended scope)."
    ))
}

fn normalize_grep_extensions(ext: &Option<String>) -> Option<Vec<String>> {
    ext.as_ref().map(|exts| exts.split(',').map(|ext| ext.trim().to_lowercase()).collect())
}

fn load_grep_index(
    dir: &str,
    ext: &Option<Vec<String>>,
    auto_reindex: bool,
    respect_git_exclude: bool,
    idx_base: &Path,
) -> Result<(ContentIndex, Duration), SearchError> {
    let start = Instant::now();
    let expected_exts = ext.as_deref().unwrap_or_default();
    if ext.is_some() {
        crate::index::validate_content_extensions(expected_exts)?;
    }

    let ext_csv = ext.as_ref().map(|exts| exts.join(","));
    let loaded = find_content_index_for_dir(dir, idx_base, expected_exts)
        .map_err(|err| cache_rebuild_required(err, dir, "content-index", Some(ext_csv.as_deref().unwrap_or("<extensions>"))))?;
    let mut index = match loaded {
        Some(idx) => idx,
        None => {
            let Some(rebuild_ext) = ext_csv.filter(|_| auto_reindex) else {
                return Err(SearchError::IndexNotFound { dir: dir.to_string() });
            };
            eprintln!("Auto-rebuilding content index for '{}' (ext={})...", dir, rebuild_ext);
            let new_idx = build_content_index(&ContentIndexArgs {
                dir: dir.to_string(), ext: rebuild_ext,
                max_age_hours: 24, hidden: false, no_ignore: false, respect_git_exclude,
                threads: 0, min_token_len: DEFAULT_MIN_TOKEN_LEN,
            })?;
            save_content_index(&new_idx, idx_base)?;
            new_idx
        }
    };

    crate::index::validate_content_extensions(&index.extensions)?;
    if index.is_stale() {
        if auto_reindex {
            eprintln!("Content index is stale, rebuilding...");
            let effective_respect = resolve_respect_git_exclude(
                "content",
                Some(index.respect_git_exclude),
                respect_git_exclude,
            );
            index = build_content_index(&ContentIndexArgs {
                dir: dir.to_string(), ext: index.extensions.join(","),
                max_age_hours: index.max_age_secs / 3600,
                hidden: index.hidden, no_ignore: index.no_ignore, respect_git_exclude: effective_respect,
                threads: 0, min_token_len: DEFAULT_MIN_TOKEN_LEN,
            })?;
            save_content_index(&index, idx_base)?;
        } else {
            eprintln!("Warning: content index is stale");
        }
    }

    let load_elapsed = start.elapsed();
    Ok((index, load_elapsed))
}

/// Find file IDs that contain all phrase tokens via inverted index intersection.
#[cfg(test)]
fn find_phrase_candidates(
    index: &ContentIndex,
    phrase_tokens: &[String],
    ext: &Option<Vec<String>>,
    exclude_dir: &[String],
    exclude: &[String],
) -> std::collections::HashSet<u32> {
    crate::phrase_search::collect_phrase_line_candidates(index, phrase_tokens, |file_id| {
        index.files.get(file_id as usize).is_some_and(|path| {
            file_matches_filters(path, ext, exclude_dir, exclude)
        })
    })
    .candidates
    .into_iter()
    .map(|(file_id, _)| file_id)
    .collect()
}

struct PhraseMatch { file_path: String, lines: Vec<u32> }

/// Read candidate files from disk and verify phrase regex matches.
fn verify_phrase_matches(
    index: &ContentIndex,
    candidates: &std::collections::HashSet<u32>,
    phrase_re: &Regex,
) -> Result<(Vec<PhraseMatch>, usize), SearchError> {
    let mut results: Vec<PhraseMatch> = Vec::new();
    let mut files_read = 0;
    for &file_id in candidates {
        let file_path = match index.files.get(file_id as usize) {
            Some(p) => p,
            None => continue,
        };
        let (content, _) = code_xray::read_file_lossy(Path::new(file_path)).map_err(|error| {
            std::io::Error::new(error.kind(), format!("Cannot verify phrase in '{file_path}': {error}"))
        })?;
        files_read += 1;
        if phrase_re.is_match(&content) {
            let mut matching_lines = Vec::new();
            for (line_num, line) in content.lines().enumerate() {
                if phrase_re.is_match(line) { matching_lines.push((line_num + 1) as u32); }
            }
            if !matching_lines.is_empty() {
                results.push(PhraseMatch { file_path: file_path.clone(), lines: matching_lines });
            }
        }
    }
    Ok((results, files_read))
}

/// Handle the entire phrase search branch (early return path).
fn cmd_grep_phrase(
    index: &ContentIndex,
    args: &GrepArgs,
    ext: &Option<Vec<String>>,
    load_elapsed: Duration,
) -> Result<(), SearchError> {
    let search_start = Instant::now();

    let phrase = &args.pattern;
    let phrase_lower = phrase.to_lowercase();
    let phrase_tokens = tokenize(&phrase_lower, DEFAULT_MIN_TOKEN_LEN);
    if phrase_tokens.is_empty() {
        return Err(SearchError::EmptyPhrase { phrase: phrase.to_string() });
    }

    let phrase_regex_pattern = phrase_tokens.iter()
        .map(|t| regex::escape(t)).collect::<Vec<_>>().join(r"\s+");
    let phrase_re_pat = format!("(?i){}", phrase_regex_pattern);
    let phrase_re = match Regex::new(&phrase_re_pat) {
        Ok(r) => r,
        Err(e) => return Err(SearchError::InvalidRegex { pattern: phrase_re_pat, source: e }),
    };

    eprintln!("Phrase search: '{}' -> tokens: {:?} -> regex: {}", phrase, phrase_tokens, phrase_regex_pattern);

    let candidate_scan = crate::phrase_search::collect_phrase_line_candidates(
        index,
        &phrase_tokens,
        |file_id| {
            index.files.get(file_id as usize).is_some_and(|path| {
                file_matches_filters(path, ext, &args.exclude_dir, &args.exclude)
            })
        },
    );
    let candidates: std::collections::HashSet<u32> = candidate_scan.candidates
        .iter()
        .map(|(file_id, _)| *file_id)
        .collect();
    eprintln!("Found {} candidate files containing all tokens", candidates.len());

    let file_verify_start = Instant::now();
    let (results, files_read) = verify_phrase_matches(index, &candidates, &phrase_re)?;
    let file_verify_ms = file_verify_start.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "Phrase detail: postingScanMs={:.3} intersectionMs={:.3} filesRead={} fileVerifyMs={:.3}",
        candidate_scan.posting_scan_ms,
        candidate_scan.intersection_ms,
        files_read,
        file_verify_ms,
    );

    let search_elapsed = search_start.elapsed();
    let total_elapsed = load_elapsed + search_elapsed;
    let match_count = results.len();
    let line_count: usize = results.iter().map(|r| r.lines.len()).sum();

    let display_results = if args.max_results > 0 { &results[..results.len().min(args.max_results)] } else { &results };
    let ctx_before = if args.context > 0 { args.context } else { args.before };
    let ctx_after = if args.context > 0 { args.context } else { args.after };

    if !args.count {
        for result in display_results {
            if args.show_lines {
                display_lines_with_context(&result.file_path, &result.lines, ctx_before, ctx_after)?;
            } else {
                println!("{} ({} matches, lines: {})", result.file_path, result.lines.len(),
                    result.lines.iter().take(10).map(|n| n.to_string()).collect::<Vec<_>>().join(", "));
            }
        }
    }

    eprintln!("\n{} files, {} lines matching phrase '{}' (candidates: {}, index: {} files)",
        match_count, line_count, phrase, candidates.len(), index.files.len());
    eprintln!("Index load: {:.3}s | Search+Verify: {:.6}s | Total: {:.3}s",
        load_elapsed.as_secs_f64(), search_elapsed.as_secs_f64(), total_elapsed.as_secs_f64());
    Ok(())
}

struct GrepExpansion {
    tokens: Vec<String>,
    // Consecutive runs in query order, including zero-length runs for unmatched conditions.
    group_sizes: Vec<usize>,
}

/// Expand terms using trigram index for substring matching.
fn expand_substring_terms(
    raw_terms: &[String],
    trigram_idx: &crate::TrigramIndex,
) -> GrepExpansion {
    let mut expanded = Vec::new();
    let mut group_sizes = Vec::with_capacity(raw_terms.len());
    for term in raw_terms {
        let matched_tokens = crate::mcp::handlers::utils::find_matching_tokens_for_term(term, trigram_idx);
        if matched_tokens.is_empty() {
            eprintln!("Warning: substring '{}' matched 0 tokens", term);
        } else {
            eprintln!("Substring '{}' matched {} tokens: {}", term, matched_tokens.len(),
                matched_tokens.iter().take(10).cloned().collect::<Vec<_>>().join(", "));
        }
        group_sizes.push(matched_tokens.len());
        expanded.extend(matched_tokens.into_iter().map(str::to_owned));
    }
    GrepExpansion { tokens: expanded, group_sizes }
}

/// Expand terms using regex pattern matching against all indexed tokens.
fn expand_regex_terms(
    raw_terms: &[String],
    index_keys: &HashMap<String, Vec<crate::Posting>>,
) -> Result<GrepExpansion, SearchError> {
    let expansion = expand_shared_regex_terms(raw_terms, index_keys)
        .map_err(|error| SearchError::InvalidRegex {
            pattern: error.pattern,
            source: error.source,
        })?;
    for (pattern, match_count) in raw_terms.iter().zip(&expansion.pattern_match_counts) {
        if *match_count == 0 {
            eprintln!("Warning: regex '{}' matched 0 tokens", pattern);
        } else {
            eprintln!("Regex '{}' matched {} tokens", pattern, match_count);
        }
    }
    Ok(GrepExpansion {
        tokens: expansion.expanded_tokens,
        group_sizes: expansion.pattern_match_counts,
    })
}

/// Expand raw comma-separated search terms based on search mode (substring/regex/exact).
fn expand_grep_terms(
    raw_terms: &[String],
    index: &ContentIndex,
    use_substring: bool,
    use_regex: bool,
) -> Result<GrepExpansion, SearchError> {
    if use_substring {
        Ok(expand_substring_terms(raw_terms, &index.trigram))
    } else if use_regex {
        expand_regex_terms(raw_terms, &index.index)
    } else {
        let mut seen = std::collections::HashSet::new();
        let tokens: Vec<_> = raw_terms
            .iter()
            .filter(|term| seen.insert((*term).clone()))
            .cloned()
            .collect();
        Ok(GrepExpansion { group_sizes: vec![1; tokens.len()], tokens })
    }
}

struct FileScore { file_path: String, lines: Vec<u32>, tf_idf: f64, occurrences: usize, terms_matched: usize }

struct GrepScoreOptions {
    require_all: bool,
    group_sizes: Vec<usize>,
    boost_exact_file_stem: bool,
}

fn exact_file_stem_boost_enabled(exact: bool, regex: bool) -> bool {
    exact && !regex
}

/// Compute TF-IDF scores per file for expanded terms.
fn score_grep_results(
    index: &ContentIndex,
    terms: &[String],
    ext: &Option<Vec<String>>,
    exclude_dir: &[String],
    exclude: &[String],
    options: GrepScoreOptions,
) -> Vec<FileScore> {
    let total_docs = index.files.len() as f64;
    let mut file_scores: HashMap<u32, FileScore> = HashMap::new();
    let normalized_file_stem_term = (options.boost_exact_file_stem && terms.len() == 1)
        .then(|| code_xray::normalize_identifier_for_file_stem(&terms[0]));

    let groups = options.group_sizes.iter().enumerate()
        .flat_map(|(group, &size)| std::iter::repeat_n(group, size));
    for (group, term) in groups.zip(terms) {
        if let Some(postings) = index.index.get(term.as_str()) {
            let doc_freq = postings.len() as f64;
            let idf = (total_docs / doc_freq).ln();
            for posting in postings {
                let file_path = match index.files.get(posting.file_id as usize) {
                    Some(p) => p,
                    None => continue,
                };
                if !file_matches_filters(file_path, ext, exclude_dir, exclude) { continue; }

                let occurrences = posting.lines.len();
                let file_total = if (posting.file_id as usize) < index.file_token_counts.len() {
                    index.file_token_counts[posting.file_id as usize] as f64
                } else { 1.0 };
                let tf = occurrences as f64 / file_total;
                let tf_idf = code_xray::score_token_tf_idf(
                    tf,
                    idf,
                    file_path,
                    normalized_file_stem_term.as_deref(),
                );

                let entry = file_scores.entry(posting.file_id).or_insert(FileScore {
                    file_path: file_path.clone(), lines: Vec::new(), tf_idf: 0.0, occurrences: 0, terms_matched: 0,
                });
                entry.tf_idf += tf_idf;
                entry.occurrences += occurrences;
                entry.lines.extend_from_slice(&posting.lines);
                // AND advances through the matched prefix once per group; a gap cannot be filled later.
                if !options.require_all || entry.terms_matched == group {
                    entry.terms_matched += 1;
                }
            }
        }
    }

    let mut results: Vec<FileScore> = file_scores.into_values()
        .filter(|fs| !options.require_all || fs.terms_matched == options.group_sizes.len()).collect();

    for result in &mut results { result.lines.sort(); result.lines.dedup(); }
    results.sort_by(|a, b| b.tf_idf.partial_cmp(&a.tf_idf).unwrap_or(std::cmp::Ordering::Equal));

    results
}

// ─── cmd_grep ───────────────────────────────────────────────────────

fn cmd_grep(args: GrepArgs) -> Result<(), SearchError> {
    let start = Instant::now();
    let ext = normalize_grep_extensions(&args.ext);
    let (index, load_elapsed) = load_grep_index(&args.dir, &ext, args.auto_reindex, args.respect_git_exclude, &index_dir())?;
    let search_start = Instant::now();

    // Default: substring search (like MCP). Disabled by --exact, --regex, or --phrase.
    let use_substring = !args.exact && !args.regex && !args.phrase;

    // Phrase search: separate code path with early return
    if args.phrase {
        return cmd_grep_phrase(&index, &args, &ext, load_elapsed);
    }

    // ─── Normal token search ────────────────────────────────
    let mut raw_terms: Vec<String> = args.pattern.split(',')
        .map(|s| if args.regex { s.trim().to_string() } else { s.trim().to_lowercase() })
        .filter(|s| !s.is_empty()).collect();
    if args.regex {
        let mut seen = std::collections::HashSet::new();
        raw_terms.retain(|term| seen.insert(term.clone()));
    }

    let GrepExpansion { tokens, group_sizes } = expand_grep_terms(&raw_terms, &index, use_substring, args.regex)?;

    let mode_str = if use_substring { if args.all { "SUBSTRING-AND" } else { "SUBSTRING-OR" } }
        else if args.regex { "REGEX" } else if args.all { "AND" } else { "OR" };

    let term_count = if args.all { group_sizes.len() } else { tokens.len() };
    let results = score_grep_results(
        &index,
        &tokens,
        &ext,
        &args.exclude_dir,
        &args.exclude,
        GrepScoreOptions {
            require_all: args.all,
            group_sizes,
            boost_exact_file_stem: exact_file_stem_boost_enabled(args.exact, args.regex),
        },
    );

    let match_count = results.len();
    let line_count: usize = results.iter().map(|r| r.lines.len()).sum();
    let max = args.max_results;
    let display_results = if max > 0 { &results[..results.len().min(max)] } else { &results };

    let ctx_before = if args.context > 0 { args.context } else { args.before };
    let ctx_after = if args.context > 0 { args.context } else { args.after };

    if !args.count {
        for result in display_results {
            if args.show_lines {
                // Indexed token results remain valid when a best-effort source preview is unavailable.
                let _ = display_lines_with_context(&result.file_path, &result.lines, ctx_before, ctx_after);
            } else {
                println!("[{:.4}] {} ({} occurrences, {}/{} terms, lines: {})",
                    result.tf_idf, result.file_path, result.occurrences,
                    result.terms_matched, term_count,
                    result.lines.iter().take(10).map(|n| n.to_string()).collect::<Vec<_>>().join(", "));
            }
        }
    }

    let search_elapsed = search_start.elapsed();
    let total_elapsed = start.elapsed();
    eprintln!("\n{} files, {} occurrences matching {} terms [{}]: '{}' (index: {} files, {} unique tokens)",
        match_count, line_count, term_count, mode_str, args.pattern, index.files.len(), index.index.len());
    eprintln!("Index load: {:.3}s | Search+Rank: {:.6}s | Total: {:.3}s",
        load_elapsed.as_secs_f64(), search_elapsed.as_secs_f64(), total_elapsed.as_secs_f64());
    Ok(())
}

// ─── Tests for extracted cmd_grep helpers ────────────────────────────

#[cfg(test)]
#[path = "cli_tests.rs"]
mod grep_helper_tests;
