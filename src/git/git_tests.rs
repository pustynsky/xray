//! Unit tests for the git history module (CLI-based implementation).
//!
//! Tests run against the search repository itself (which has a `.git/` directory).
//! Requires `git` to be in PATH.

use super::*;

// ─── Date validation tests ──────────────────────────────────────────

#[test]
fn test_validate_date_valid() {
    assert!(validate_date("2025-01-15").is_ok());
}

#[test]
fn test_validate_date_epoch() {
    assert!(validate_date("1970-01-01").is_ok());
}

#[test]
fn test_validate_date_invalid_format() {
    assert!(validate_date("not-a-date").is_err());
}

#[test]
fn test_validate_date_invalid_month() {
    assert!(validate_date("2025-13-01").is_err());
}

#[test]
fn test_validate_date_invalid_day() {
    assert!(validate_date("2025-01-32").is_err());
}

#[test]
fn test_validate_date_too_short() {
    assert!(validate_date("2025-1-1").is_err());
}

// ─── next_day tests ─────────────────────────────────────────────────

#[test]
fn test_next_day_normal() {
    assert_eq!(next_day("2025-01-15"), "2025-01-16");
}

#[test]
fn test_next_day_end_of_month() {
    assert_eq!(next_day("2025-01-31"), "2025-02-01");
}

#[test]
fn test_next_day_end_of_year() {
    assert_eq!(next_day("2025-12-31"), "2026-01-01");
}

#[test]
fn test_next_day_leap_year_feb() {
    assert_eq!(next_day("2024-02-28"), "2024-02-29");
    assert_eq!(next_day("2024-02-29"), "2024-03-01");
}

#[test]
fn test_next_day_non_leap_feb() {
    assert_eq!(next_day("2025-02-28"), "2025-03-01");
}

// ─── Date filter tests ──────────────────────────────────────────────

#[test]
fn test_parse_date_filter_none() {
    let filter = parse_date_filter(None, None, None).unwrap();
    assert!(filter.from_date.is_none());
    assert!(filter.to_date.is_none());
}

#[test]
fn test_parse_date_filter_from_only() {
    let filter = parse_date_filter(Some("2025-01-01"), None, None).unwrap();
    assert_eq!(filter.from_date.as_deref(), Some("2025-01-01"));
    assert!(filter.to_date.is_none());
}

#[test]
fn test_parse_date_filter_to_only() {
    let filter = parse_date_filter(None, Some("2025-12-31"), None).unwrap();
    assert!(filter.from_date.is_none());
    assert_eq!(filter.to_date.as_deref(), Some("2025-12-31"));
}

#[test]
fn test_parse_date_filter_exact_date_overrides() {
    let filter = parse_date_filter(Some("2024-01-01"), Some("2024-12-31"), Some("2025-06-15")).unwrap();
    // date should override from/to
    assert_eq!(filter.from_date.as_deref(), Some("2025-06-15"));
    assert_eq!(filter.to_date.as_deref(), Some("2025-06-15"));
}

#[test]
fn test_parse_date_filter_invalid_date() {
    let result = parse_date_filter(Some("bad"), None, None);
    assert!(result.is_err());
}

// ─── File history tests (using search repo itself) ──────────────────

#[test]
fn test_file_history_returns_commits() {
    let filter = DateFilter { from_date: None, to_date: None };
    let result = file_history(".", "Cargo.toml", &filter, false, 10, None, None);
    assert!(result.is_ok(), "Should succeed on own repo: {:?}", result.err());
    let (commits, total) = result.unwrap();
    assert!(!commits.is_empty(), "Cargo.toml should have commit history");
    assert!(total >= commits.len(), "Total should be >= returned commits");
}

#[test]
fn test_file_history_nonexistent_file() {
    let filter = DateFilter { from_date: None, to_date: None };
    let result = file_history(".", "nonexistent_file_xyz_abc_123.rs", &filter, false, 50, None, None);
    assert!(result.is_ok(), "Should succeed even for nonexistent file");
    let (commits, total) = result.unwrap();
    assert!(commits.is_empty(), "Nonexistent file should have no commits");
    assert_eq!(total, 0);
}

#[test]
fn test_file_history_bad_repo() {
    let filter = DateFilter { from_date: None, to_date: None };
    let result = file_history("C:\\nonexistent\\repo\\path\\xyz", "file.rs", &filter, false, 50, None, None);
    assert!(result.is_err(), "Should fail for nonexistent repo");
}

#[test]
fn test_file_history_max_results_limits_output() {
    let filter = DateFilter { from_date: None, to_date: None };
    let result = file_history(".", "Cargo.toml", &filter, false, 2, None, None);
    assert!(result.is_ok());
    let (commits, total) = result.unwrap();
    assert!(commits.len() <= 2, "Should return at most 2 commits");
    assert!(total >= commits.len(), "Total should count all matching commits");
}

#[test]
fn test_file_history_with_diff() {
    let filter = DateFilter { from_date: None, to_date: None };
    let result = file_history(".", "Cargo.toml", &filter, true, 3, None, None);
    assert!(result.is_ok());
    let (commits, _) = result.unwrap();
    assert!(!commits.is_empty());
    // At least one commit should have a non-empty patch
    let has_patch = commits.iter().any(|c| c.patch.as_ref().is_some_and(|p| !p.is_empty()));
    assert!(has_patch, "Diff mode should include patch text");
}

#[test]
fn test_file_history_date_filter_narrows_results() {
    let no_filter = DateFilter { from_date: None, to_date: None };
    let (_, all_total) = file_history(".", "Cargo.toml", &no_filter, false, 0, None, None).unwrap();

    // Filter to a very old date range that likely has no commits
    let narrow_filter = parse_date_filter(Some("1970-01-01"), Some("1970-01-02"), None).unwrap();
    let (narrow_commits, narrow_total) = file_history(".", "Cargo.toml", &narrow_filter, false, 0, None, None).unwrap();

    assert!(narrow_total <= all_total, "Narrow filter should return <= total commits");
    assert!(narrow_commits.is_empty(), "1970 date range should have no commits");
}

// ─── Top authors tests ──────────────────────────────────────────────

#[test]
fn test_top_authors_returns_ranked() {
    let filter = DateFilter { from_date: None, to_date: None };
    let result = top_authors(".", "Cargo.toml", &filter, 10, None);
    assert!(result.is_ok(), "Should succeed: {:?}", result.err());
    let (authors, total_commits, total_authors) = result.unwrap();
    assert!(!authors.is_empty(), "Should have at least one author");
    assert!(total_commits > 0);
    assert!(total_authors > 0);

    // Verify ranking: each author should have >= commits than the next
    for i in 1..authors.len() {
        assert!(
            authors[i - 1].commit_count >= authors[i].commit_count,
            "Authors should be ranked by commit count (descending)"
        );
    }
}

#[test]
fn test_top_authors_nonexistent_file() {
    let filter = DateFilter { from_date: None, to_date: None };
    let result = top_authors(".", "nonexistent_xyz_abc_123.rs", &filter, 10, None);
    assert!(result.is_ok());
    let (authors, total_commits, _) = result.unwrap();
    assert!(authors.is_empty());
    assert_eq!(total_commits, 0);
}

#[test]
fn test_top_authors_limits_results() {
    let filter = DateFilter { from_date: None, to_date: None };
    let result = top_authors(".", "Cargo.toml", &filter, 1, None);
    assert!(result.is_ok());
    let (authors, _, _) = result.unwrap();
    assert!(authors.len() <= 1, "Should return at most 1 author");
}


/// PERF-04 follow-up: tied counts must be ranked deterministically by
/// (name asc, email asc) instead of falling out of HashMap iteration
/// order. Pre-fix the only sort key was `Reverse(count)` and ties came
/// out in HashMap order — dependent on the hash of the key type. PERF-04
/// (commit `490b036`) changed the key from `String` to `(String, String)`
/// and silently flipped that order; the tie-break comparator pins it.
///
/// Setup: 4 commits across 3 authors, with two authors tied at 1 commit
/// each. Build via tempdir to avoid coupling to the live xray repo's
/// real author list.
#[test]
fn test_top_authors_tie_break_by_name_then_email() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    // 3 distinct authors. "Charlie" has 2 commits (top), "Alice" and
    // "Bob" each have 1 commit (tied). Tie-break by name asc =>
    // Alice before Bob.
    commit_as(repo, "Charlie", "charlie@example.com", "f.txt", "v1\n", "c1");
    commit_as(repo, "Alice", "alice@example.com", "f.txt", "v2\n", "a1");
    commit_as(repo, "Bob", "bob@example.com", "f.txt", "v3\n", "b1");
    commit_as(repo, "Charlie", "charlie@example.com", "f.txt", "v4\n", "c2");

    let repo_str = repo.to_str().expect("repo utf-8");
    let filter = DateFilter { from_date: None, to_date: None };
    let (authors, _, total_authors) =
        top_authors(repo_str, "", &filter, 10, None).expect("top_authors must succeed");
    assert_eq!(total_authors, 3);
    assert_eq!(authors.len(), 3);
    assert_eq!(authors[0].name, "Charlie");
    assert_eq!(authors[0].commit_count, 2);
    // Tied at 1 each — must be name asc: Alice before Bob.
    assert_eq!(
        (authors[1].name.as_str(), authors[2].name.as_str()),
        ("Alice", "Bob"),
        "tied authors must sort by name ascending; got {:?}, {:?}",
        authors[1].name, authors[2].name
    );
    assert_eq!(authors[1].commit_count, 1);
    assert_eq!(authors[2].commit_count, 1);
}

/// PERF-04 follow-up: same display name with two distinct emails counts
/// as TWO authors (the tuple key disambiguates by both fields). Pre-PERF-04
/// this was already the case (the formatted key included the email), but
/// no test pinned it — a future refactor that drops email from the key
/// would silently merge them. Tie-break is by email asc within the
/// same name.
#[test]
fn test_top_authors_same_name_different_email_are_distinct() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    // Two commits with the same display name but different emails.
    commit_as(repo, "Pat", "pat@work.example", "f.txt", "v1\n", "work");
    commit_as(repo, "Pat", "pat@home.example", "f.txt", "v2\n", "home");

    let repo_str = repo.to_str().expect("repo utf-8");
    let filter = DateFilter { from_date: None, to_date: None };
    let (authors, total_commits, total_authors) =
        top_authors(repo_str, "", &filter, 10, None).expect("top_authors must succeed");
    assert_eq!(total_commits, 2);
    assert_eq!(
        total_authors, 2,
        "same name + different email must count as two authors (tuple key disambiguates by email)"
    );
    // Both at 1 commit — tie-break by email asc: home@ before work@.
    assert_eq!(
        (authors[0].email.as_str(), authors[1].email.as_str()),
        ("pat@home.example", "pat@work.example"),
        "tied authors with same name must sort by email ascending"
    );
}

/// PERF-04 follow-up: different display names with the same email count
/// as TWO authors. The tuple key disambiguates on both fields, so this
/// is also pinned by the same comparator that resolves count ties.
#[test]
fn test_top_authors_different_name_same_email_are_distinct() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    commit_as(repo, "Old Name", "shared@example.com", "f.txt", "v1\n", "a");
    commit_as(repo, "New Name", "shared@example.com", "f.txt", "v2\n", "b");

    let repo_str = repo.to_str().expect("repo utf-8");
    let filter = DateFilter { from_date: None, to_date: None };
    let (_, total_commits, total_authors) =
        top_authors(repo_str, "", &filter, 10, None).expect("top_authors must succeed");
    assert_eq!(total_commits, 2);
    assert_eq!(
        total_authors, 2,
        "different name + same email must count as two authors (tuple key includes name)"
    );
}

// ─── Repo activity tests ────────────────────────────────────────────

#[test]
fn test_repo_activity_returns_files() {
    // Use a broad date range
    let filter = parse_date_filter(Some("2020-01-01"), Some("2030-12-31"), None).unwrap();
    let result = repo_activity(".", &filter, None, None, None);
    assert!(result.is_ok(), "Should succeed: {:?}", result.err());
    let (files, commits_processed) = result.unwrap();
    assert!(!files.is_empty(), "Should have at least one file with changes");
    assert!(commits_processed > 0, "Should have processed some commits");
}

#[test]
fn test_repo_activity_empty_date_range() {
    let filter = parse_date_filter(Some("1970-01-01"), Some("1970-01-02"), None).unwrap();
    let result = repo_activity(".", &filter, None, None, None);
    assert!(result.is_ok());
    let (files, _) = result.unwrap();
    assert!(files.is_empty(), "Very old date range should have no activity");
}

#[test]
fn test_repo_activity_with_path_filter() {
    let filter = parse_date_filter(Some("2020-01-01"), Some("2030-12-31"), None).unwrap();
    let result = repo_activity(".", &filter, None, None, Some("src/git"));
    assert!(result.is_ok(), "Should succeed: {:?}", result.err());
    let (files, commits_processed) = result.unwrap();
    assert!(!files.is_empty(), "Should have files in src/git");
    assert!(commits_processed > 0, "Should have processed commits");
    // All returned files should be under src/git
    for path in files.keys() {
        assert!(
            path.starts_with("src/git"),
            "File '{}' should be under src/git",
            path
        );
    }
}

#[test]
fn test_repo_activity_with_path_filter_no_results() {
    let filter = parse_date_filter(Some("2020-01-01"), Some("2030-12-31"), None).unwrap();
    let result = repo_activity(".", &filter, None, None, Some("nonexistent_directory_xyz"));
    assert!(result.is_ok(), "Should succeed even with nonexistent path");
    let (files, _) = result.unwrap();
    assert!(files.is_empty(), "Nonexistent path should return no files");
}

#[test]
fn test_repo_activity_bad_repo() {
    let filter = DateFilter { from_date: None, to_date: None };
    let result = repo_activity("C:\\nonexistent\\repo\\xyz", &filter, None, None, None);
    assert!(result.is_err(), "Should fail for nonexistent repo");
}

#[test]
fn test_repo_activity_preserves_exact_file_names_and_commit_mapping() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    run_git(repo, &["config", "commit.gpgsign", "false"]);
    run_git(repo, &["config", "core.quotepath", "true"]);

    let mut names = vec!["plain.rs", " leading.rs", "two words.rs", "пример.rs"];
    if cfg!(unix) {
        names.extend(["trailing.rs ", "line\n\nbreak.rs", "quote\".rs"]);
    }
    for name in &names {
        std::fs::write(repo.join(name), "first\n").unwrap();
    }
    run_git(repo, &["add", "-A"]);
    run_git(repo, &["commit", "--quiet", "-m", "first"]);
    run_git(repo, &["commit", "--quiet", "--allow-empty", "-m", "empty"]);
    run_git(repo, &["checkout", "--quiet", "-b", "side"]);
    std::fs::write(repo.join("side.rs"), "side\n").unwrap();
    run_git(repo, &["add", "-A"]);
    run_git(repo, &["commit", "--quiet", "-m", "side"]);
    run_git(repo, &["checkout", "--quiet", "main"]);
    std::fs::write(repo.join("plain.rs"), "second\n").unwrap();
    run_git(repo, &["commit", "--quiet", "-am", "second"]);
    run_git(repo, &["merge", "--quiet", "--no-ff", "-m", "merge", "side"]);

    let filter = DateFilter { from_date: None, to_date: None };
    let (files, commits) =
        repo_activity(repo.to_str().unwrap(), &filter, None, None, None).unwrap();

    assert_eq!(commits, 5);
    let actual: std::collections::HashSet<String> = files.keys().cloned().collect();
    assert_eq!(actual, list_tracked_files_under(repo.to_str().unwrap(), ""));
    let subjects = |name: &str| -> Vec<&str> {
        files[name].iter().map(|commit| commit.message.as_str()).collect()
    };
    assert_eq!(subjects("plain.rs"), ["second", "first"]);
    assert_eq!(subjects("side.rs"), ["side"]);
    for name in &names[1..] {
        assert_eq!(subjects(name), ["first"], "{name:?}");
    }

    let (scoped, _) =
        repo_activity(repo.to_str().unwrap(), &filter, None, None, Some("пример.rs")).unwrap();
    assert_eq!(scoped.keys().collect::<Vec<_>>(), ["пример.rs"]);
}

// ─── Commit info field tests ────────────────────────────────────────

#[test]
fn test_parse_commit_record_preserves_field_separator_and_full_body() {
    let subject = format!("Part A{FIELD_SEP}Part B");
    let subject_record = format!(
        "hash{FIELD_SEP}date{FIELD_SEP}name{FIELD_SEP}email{FIELD_SEP}{subject}{FIELD_SEP}"
    );
    let subject_info = parse_commit_record(&subject_record).unwrap();
    assert_eq!(subject_info.message, subject);
    assert_eq!(subject_info.full_message, subject);

    let full_message = format!("{subject}\n\nbody{FIELD_SEP}tail{RECORD_SEP}end");
    let full_output = format!(
        "empty\0date0\0name0\0email0\0\0\0{}\0hash\0date\0name\0email\0{subject}\0{full_message}\0{}\0", 1, 2
    );
    let full_infos: Vec<_> = parse_full_commit_output(&full_output, None).map(|record| record.unwrap().commit).collect();
    assert_eq!(full_infos.len(), 2);
    assert_eq!(full_infos[0].hash, "empty");
    assert_eq!(full_infos[0].message, "");
    assert_eq!(full_infos[0].full_message, "");
    assert_eq!(full_infos[1].hash, "hash");
    assert_eq!(full_infos[1].message, subject);
    assert_eq!(full_infos[1].full_message, full_message);
}

#[test]
fn test_commit_info_has_all_fields() {
    let filter = DateFilter { from_date: None, to_date: None };
    let (commits, _) = file_history(".", "Cargo.toml", &filter, false, 1, None, None).unwrap();
    assert!(!commits.is_empty());

    let commit = &commits[0];
    assert!(!commit.hash.is_empty(), "Hash should not be empty");
    assert!(commit.hash.len() >= 40, "Hash should be full SHA, got len={}", commit.hash.len());
    assert!(!commit.date.is_empty(), "Date should not be empty");
    assert!(!commit.author_name.is_empty(), "Author name should not be empty");
    assert!(!commit.author_email.is_empty(), "Author email should not be empty");
    assert!(!commit.message.is_empty(), "Message should not be empty");
    assert!(commit.patch.is_none(), "Patch should be None when include_diff=false");
}

// ─── Git blame tests ────────────────────────────────────────────────

#[test]
fn test_blame_lines_returns_results() {
    // Blame a known file in the search repo itself
    let result = blame_lines(".", "Cargo.toml", 1, Some(3));
    assert!(result.is_ok(), "Should succeed: {:?}", result.err());
    let lines = result.unwrap();
    assert_eq!(lines.len(), 3, "Should return 3 blame lines");

    for line in &lines {
        assert!(!line.hash.is_empty(), "Hash should not be empty");
        assert!(!line.author_name.is_empty(), "Author should not be empty");
        assert!(!line.date.is_empty(), "Date should not be empty");
    }
}

#[test]
fn test_blame_lines_single_line() {
    let result = blame_lines(".", "Cargo.toml", 1, None);
    assert!(result.is_ok());
    let lines = result.unwrap();
    assert_eq!(lines.len(), 1, "Should return exactly 1 line");
    assert_eq!(lines[0].line, 1);
}

#[test]
fn test_blame_lines_nonexistent_file() {
    let result = blame_lines(".", "nonexistent_xyz_abc_123.rs", 1, Some(5));
    assert!(result.is_err(), "Should fail for nonexistent file");
}

#[test]
fn test_blame_lines_bad_repo() {
    let result = blame_lines("C:\\nonexistent\\repo\\xyz", "file.rs", 1, Some(5));
    assert!(result.is_err(), "Should fail for nonexistent repo");
}

#[test]
fn test_blame_lines_has_content() {
    let result = blame_lines(".", "Cargo.toml", 1, Some(1));
    assert!(result.is_ok());
    let lines = result.unwrap();
    assert!(!lines.is_empty());
    // First line of Cargo.toml should contain "[package]"
    assert!(
        lines[0].content.contains("[package]"),
        "First line of Cargo.toml should be [package], got: '{}'",
        lines[0].content
    );
}

// ─── Blame porcelain parser tests ───────────────────────────────────

#[test]
fn test_parse_blame_porcelain_basic() {
    let porcelain = "\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 1 1 1\n\
author Alice\n\
author-mail <alice@example.com>\n\
author-time 1700000000\n\
author-tz +0000\n\
committer Alice\n\
committer-mail <alice@example.com>\n\
committer-time 1700000000\n\
committer-tz +0000\n\
summary Initial commit\n\
filename src/main.rs\n\
\tlet x = 42;\n";

    let result = parse_blame_porcelain(porcelain);
    assert!(result.is_ok());
    let lines = result.unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].line, 1);
    assert_eq!(lines[0].hash, "aaaaaaaa"); // short hash
    assert_eq!(lines[0].author_name, "Alice");
    assert_eq!(lines[0].author_email, "alice@example.com");
    assert_eq!(lines[0].content, "let x = 42;");
}

#[test]
fn test_parse_blame_porcelain_repeated_hash() {
    // When the same commit appears on multiple lines, git only emits full headers
    // on the first occurrence. Subsequent lines have just the hash line and content.
    let porcelain = "\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 1 1 2\n\
author Alice\n\
author-mail <alice@example.com>\n\
author-time 1700000000\n\
author-tz +0000\n\
committer Alice\n\
committer-mail <alice@example.com>\n\
committer-time 1700000000\n\
committer-tz +0000\n\
summary Initial commit\n\
filename src/main.rs\n\
\tline one\n\
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 2 2\n\
\tline two\n";

    let result = parse_blame_porcelain(porcelain);
    assert!(result.is_ok());
    let lines = result.unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].line, 1);
    assert_eq!(lines[0].content, "line one");
    assert_eq!(lines[1].line, 2);
    assert_eq!(lines[1].content, "line two");
    // Both should have Alice's info (reused from cache of first occurrence)
    assert_eq!(lines[1].author_name, "Alice");
    assert_eq!(lines[1].author_email, "alice@example.com");
}

#[test]
fn test_parse_blame_porcelain_rejects_output_without_records() {
    let error = parse_blame_porcelain("abc123 1 1 1\nauthor Alice\n\tlet x = 42;\n")
        .expect_err("unrecognized output must not look like an empty blame");
    assert!(error.contains("git blame"), "got: {error}");
}

#[test]
fn test_parse_blame_porcelain_empty_input() {
    let result = parse_blame_porcelain("");
    assert!(result.is_ok());
    assert!(result.unwrap().is_empty());
}

#[test]
fn test_next_day_malformed_fallback() {
    // Fallback should return original date unchanged (not append garbage)
    assert_eq!(next_day("baddate"), "baddate");
    assert_eq!(next_day(""), "");
}

// ─── format_blame_date / parse_tz_offset tests ─────────────────────

#[test]
fn test_format_blame_date() {
    // UTC — baseline (no offset)
    let date = format_blame_date(1700000000, "+0000");
    assert_eq!(date, "2023-11-14 22:13:20 +0000");
}

#[test]
fn test_format_blame_date_positive_offset() {
    // +0300 — crosses midnight (UTC 22:13 + 3h = next day 01:13)
    let date = format_blame_date(1700000000, "+0300");
    assert_eq!(date, "2023-11-15 01:13:20 +0300");
}

#[test]
fn test_format_blame_date_negative_offset() {
    // -0500 — goes back 5 hours
    let date = format_blame_date(1700000000, "-0500");
    assert_eq!(date, "2023-11-14 17:13:20 -0500");
}

#[test]
fn test_format_blame_date_nepal_offset() {
    // +0545 — quarter-hour offset (Nepal)
    let date = format_blame_date(1700000000, "+0545");
    assert_eq!(date, "2023-11-15 03:58:20 +0545");
}

#[test]
fn test_parse_tz_offset() {
    assert_eq!(parse_tz_offset("+0000"), 0);
    assert_eq!(parse_tz_offset("+0300"), 10800);
    assert_eq!(parse_tz_offset("-0500"), -18000);
    assert_eq!(parse_tz_offset("+0545"), 20700);
    assert_eq!(parse_tz_offset("+1200"), 43200);
    assert_eq!(parse_tz_offset("-1200"), -43200);
    assert_eq!(parse_tz_offset(""), 0);       // empty
    assert_eq!(parse_tz_offset("UTC"), 0);    // text zone
    assert_eq!(parse_tz_offset("+00"), 0);    // truncated
}
// ─── BUG-4: Reversed date range validation ──────────────────────────

#[test]
fn test_parse_date_filter_reversed_range_returns_error() {
    // from > to should return an error (BUG-4 fix)
    let result = parse_date_filter(Some("2026-12-31"), Some("2026-01-01"), None);
    assert!(result.is_err(), "Reversed date range (from > to) should return error");
    let err = result.unwrap_err();
    assert!(err.contains("after"), "Error should mention 'after', got: {}", err);
}

#[test]
fn test_parse_date_filter_same_dates_is_ok() {
    // from == to is valid (single-day filter)
    let result = parse_date_filter(Some("2026-06-15"), Some("2026-06-15"), None);
    assert!(result.is_ok(), "Same from/to dates should be valid");
}

#[test]
fn test_parse_date_filter_correct_order_is_ok() {
    let result = parse_date_filter(Some("2026-01-01"), Some("2026-12-31"), None);
    assert!(result.is_ok(), "Correct date order should be valid");
}

// ─── file_exists_in_git tests ───────────────────────────────────────

#[test]
fn test_file_exists_in_git_tracked_file() {
    // Cargo.toml is tracked in the search repo
    assert!(file_exists_in_current_head(".", "Cargo.toml"), "Cargo.toml should be tracked in git");
}

#[test]
fn test_file_exists_in_git_nonexistent_file() {
    assert!(
        !file_exists_in_current_head(".", "nonexistent_file_xyz_abc_123.rs"),
        "Nonexistent file should not be tracked in git"
    );
}

#[test]
fn test_file_exists_in_git_bad_repo() {
    assert!(
        !file_exists_in_current_head("C:\\nonexistent\\repo\\path\\xyz", "file.rs"),
        "Bad repo should return false"
    );
}


// ─── Deleted file support tests ──────────────────────────────────────
// These tests create a temporary git repo with a file that is added,
// modified, then deleted. They verify:
//   * file_exists_in_current_head returns false for the deleted file
//   * file_ever_existed_in_git returns true for the deleted file
//   * file_history (with internal --follow fallback) returns all commits
//   * list_tracked_files_under returns only files that currently exist in HEAD

#[cfg(test)]
fn run_git(repo: &std::path::Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test Author")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test Author")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("failed to run git");
    assert!(status.success(), "git {:?} failed", args);
}


/// Test helper: create a single commit with the specified author identity.
/// Bypasses the GIT_AUTHOR_* env override baked into `run_git` (which forces
/// every commit to "Test Author <test@example.com>" — incompatible with tests
/// that need multiple distinct authors, e.g. PERF-04 tie-break tests).
#[cfg(test)]
fn commit_as(
    repo: &std::path::Path,
    name: &str,
    email: &str,
    file: &str,
    body: &str,
    msg: &str,
) {
    std::fs::write(repo.join(file), body).expect("write commit body");
    let add = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["add", file])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("git add");
    assert!(add.success(), "git add failed for {}", file);

    let commit = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["commit", "-m", msg, "--quiet"])
        .env("GIT_AUTHOR_NAME", name)
        .env("GIT_AUTHOR_EMAIL", email)
        .env("GIT_COMMITTER_NAME", name)
        .env("GIT_COMMITTER_EMAIL", email)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("git commit");
    assert!(commit.success(), "git commit as {} <{}> failed", name, email);
}

#[cfg(test)]
fn setup_repo_with_deleted_file() -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().expect("create tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    run_git(repo, &["config", "user.email", "test@example.com"]);
    run_git(repo, &["config", "user.name", "Test Author"]);
    // Create and commit a file that will survive.
    std::fs::write(repo.join("survivor.txt"), "survivor v1\n").expect("write survivor.txt");
    run_git(repo, &["add", "survivor.txt"]);
    run_git(repo, &["commit", "-m", "add survivor", "--quiet"]);
    // Create a file that will be deleted.
    std::fs::write(repo.join("legacy.txt"), "legacy v1\n").expect("write legacy.txt");
    run_git(repo, &["add", "legacy.txt"]);
    run_git(repo, &["commit", "-m", "add legacy", "--quiet"]);
    std::fs::write(repo.join("legacy.txt"), "legacy v2\n").expect("update legacy.txt");
    run_git(repo, &["commit", "-am", "modify legacy", "--quiet"]);
    // Delete the file.
    std::fs::remove_file(repo.join("legacy.txt")).expect("remove legacy.txt");
    run_git(repo, &["commit", "-am", "delete legacy", "--quiet"]);
    dir
}

#[test]
fn test_file_exists_in_current_head_rejects_deleted() {
    let dir = setup_repo_with_deleted_file();
    let repo = dir.path().to_str().expect("repo path utf-8");
    assert!(
        !file_exists_in_current_head(repo, "legacy.txt"),
        "legacy.txt was deleted -- should not be in current HEAD"
    );
    assert!(
        file_exists_in_current_head(repo, "survivor.txt"),
        "survivor.txt is still in HEAD"
    );
}

#[test]
fn test_file_ever_existed_in_git_accepts_deleted() {
    let dir = setup_repo_with_deleted_file();
    let repo = dir.path().to_str().expect("repo path utf-8");
    assert!(
        file_ever_existed_in_git(repo, "legacy.txt"),
        "legacy.txt was deleted but must still be recognised by file_ever_existed_in_git"
    );
    assert!(
        file_ever_existed_in_git(repo, "survivor.txt"),
        "survivor.txt exists in HEAD -- must also return true"
    );
    assert!(
        !file_ever_existed_in_git(repo, "never_added.txt"),
        "never_added.txt was never committed -- must return false"
    );
}

#[test]
fn test_file_history_returns_commits_for_deleted_file() {
    // Critical scenario: deleted file must still yield history via --follow fallback.
    let dir = setup_repo_with_deleted_file();
    let repo = dir.path().to_str().expect("repo path utf-8");
    let filter = DateFilter { from_date: None, to_date: None };
    let (commits, _) = file_history(repo, "legacy.txt", &filter, false, 50, None, None)
        .expect("file_history must succeed for deleted file");
    // We expect 3 commits: add, modify, delete.
    assert!(
        commits.len() >= 3,
        "deleted file must return full history (expected >= 3, got {})",
        commits.len()
    );
    // The delete commit must be among them.
    assert!(
        commits.iter().any(|c| c.message.contains("delete legacy")),
        "history for deleted file must include the delete commit. Got: {:?}",
        commits.iter().map(|c| &c.message).collect::<Vec<_>>()
    );
}

#[test]
fn test_file_history_returns_empty_for_never_existed_file() {
    let dir = setup_repo_with_deleted_file();
    let repo = dir.path().to_str().expect("repo path utf-8");
    let filter = DateFilter { from_date: None, to_date: None };
    let (commits, _) = file_history(repo, "never_here.txt", &filter, false, 50, None, None)
        .expect("file_history succeeds but returns empty for never-existed file");
    assert!(
        commits.is_empty(),
        "never-existed file must return empty history"
    );
}

#[test]
fn test_list_tracked_files_under_excludes_deleted() {
    let dir = setup_repo_with_deleted_file();
    let repo = dir.path().to_str().expect("repo path utf-8");
    let tracked = list_tracked_files_under(repo, ".");
    assert!(
        tracked.contains("survivor.txt"),
        "survivor.txt must be in tracked set, got {:?}",
        tracked
    );
    assert!(
        !tracked.contains("legacy.txt"),
        "legacy.txt is deleted -- must NOT appear in tracked set, got {:?}",
        tracked
    );
}

#[test]
fn test_list_tracked_files_under_bad_repo_returns_empty() {
    let tracked = list_tracked_files_under("C:\\nonexistent\\repo\\path\\xyz", ".");
    assert!(
        tracked.is_empty(),
        "bad repo must return empty set, got {:?}",
        tracked
    );
}

// ── PERF-03: get_commit_diff via `git show` ─────────────────────

/// Initial-commit regression guard. Pre-PERF-03 the path used a
/// hard-coded empty-tree SHA (`4b825dc6…`) which does not exist in
/// every clone (it only resolves when the empty tree object is
/// reachable from a ref) — so `git diff <empty-tree> <hash>` could
/// fail with `bad object` on perfectly valid initial commits in
/// freshly-init'd repos. PERF-03 switches to `git show` which handles
/// the no-parent case natively (diff against /dev/null). This test
/// builds a tempdir repo with exactly one commit and asserts the
/// returned patch contains the canonical `new file mode` /
/// `--- /dev/null` header lines so a future "optimisation" that
/// reintroduces the empty-tree SHA fails loudly here.
#[test]
fn test_file_history_with_diff_includes_initial_commit_patch() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    run_git(repo, &["config", "user.email", "perf03@example.com"]);
    run_git(repo, &["config", "user.name", "PERF-03 Test"]);
    std::fs::write(repo.join("seed.txt"), "alpha\nbeta\n").expect("write seed.txt");
    run_git(repo, &["add", "seed.txt"]);
    run_git(repo, &["commit", "-m", "initial commit (no parent)", "--quiet"]);

    let repo_str = repo.to_str().expect("repo utf-8");
    let filter = DateFilter { from_date: None, to_date: None };
    let result = file_history(repo_str, "seed.txt", &filter, true, 5, None, None);
    let (commits, _) = result.expect("file_history must succeed on initial commit");
    assert_eq!(commits.len(), 1, "exactly one commit expected");
    let patch = commits[0]
        .patch
        .as_ref()
        .expect("initial commit must include patch — pre-PERF-03 this could be empty if the empty-tree SHA was unreachable");
    assert!(
        patch.contains("new file mode"),
        "initial-commit patch must declare a new-file header, got:\n{}",
        patch
    );
    assert!(
        patch.contains("--- /dev/null"),
        "initial-commit patch must diff against /dev/null (proves git show handled no-parent case natively without the magic empty-tree SHA), got:\n{}",
        patch
    );
    assert!(
        patch.contains("+alpha") && patch.contains("+beta"),
        "initial-commit patch must include the seeded content, got:\n{}",
        patch
    );
}

/// Non-initial commit regression guard. Asserts the patch section
/// produced by PERF-03's `git show` path contains the same
/// `+`/`-` content lines you'd get from `git diff <hash>^..<hash>`.
/// Byte-identity of the patch section (after the `+++`/`---` lines)
/// was verified pre-merge by walking real history on the xray repo;
/// this test pins the structural shape that future refactors must
/// preserve.
#[test]
fn test_file_history_with_diff_normal_commit_patch_shape() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    run_git(repo, &["config", "user.email", "perf03@example.com"]);
    run_git(repo, &["config", "user.name", "PERF-03 Test"]);
    std::fs::write(repo.join("seed.txt"), "v1\n").expect("write seed.txt v1");
    run_git(repo, &["add", "seed.txt"]);
    run_git(repo, &["commit", "-m", "v1", "--quiet"]);
    std::fs::write(repo.join("seed.txt"), "v2\n").expect("write seed.txt v2");
    run_git(repo, &["commit", "-am", "v2", "--quiet"]);

    let repo_str = repo.to_str().expect("repo utf-8");
    let filter = DateFilter { from_date: None, to_date: None };
    let (commits, _) = file_history(repo_str, "seed.txt", &filter, true, 5, None, None)
        .expect("file_history must succeed");
    // commits come newest-first; index 0 is the v2 modification commit.
    let patch = commits[0]
        .patch
        .as_ref()
        .expect("v2 commit must include patch");
    assert!(
        patch.contains("-v1") && patch.contains("+v2"),
        "v2 commit patch must show -v1 / +v2, got:\n{}",
        patch
    );
    assert!(
        !patch.contains("new file mode"),
        "non-initial commit patch must NOT declare a new-file header (would mean git show treated v2 as a creation), got:\n{}",
        patch
    );
}
/// PERF-03 follow-up regression: `get_commit_diff` against a merge
/// commit MUST yield a non-empty FIRST-PARENT patch (matching legacy
/// `git diff <hash>^..<hash>` semantics), not the default `git show
/// <merge>` combined diff which prunes paths that are uninteresting
/// against AT LEAST ONE parent.
///
/// Setup: branch `feat` writes `v2-feat`, then main writes `v2-main`,
/// then merge with manual resolution to `v2-merged` (distinct from
/// both parents — otherwise `git log <file>` history simplification
/// would skip the merge anyway). Pre-fix `get_commit_diff(repo,
/// <merge>, "f.txt")` returned an EMPTY string because the default
/// `git show <merge>` produces combined-diff output for merges, and
/// combined-diff prunes paths where the merge result equals at least
/// one parent's tree (here the feature side equals `v2-feat` which
/// the merge took). Post-fix `--first-parent` restores legacy
/// behaviour: diff against parent #1 (the main-side commit).
///
/// We bypass `file_history` (which uses `--follow` by default and
/// activates aggressive history simplification that hides merges)
/// and call `get_commit_diff` directly so the fix is tested in
/// isolation — this is the function that PERF-03 changed and that
/// the regression actually lives in.
#[test]
fn test_get_commit_diff_merge_commit_uses_first_parent() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    run_git(repo, &["config", "user.email", "perf03-merge@example.com"]);
    run_git(repo, &["config", "user.name", "PERF-03 Merge Test"]);
    // Disable autocrlf for predictable byte-level patch shape on Windows.
    run_git(repo, &["config", "core.autocrlf", "false"]);

    std::fs::write(repo.join("f.txt"), "v1\n").expect("write v1");
    run_git(repo, &["add", "f.txt"]);
    run_git(repo, &["commit", "-m", "a", "--quiet"]);

    run_git(repo, &["checkout", "-q", "-b", "feat"]);
    std::fs::write(repo.join("f.txt"), "v2-feat\n").expect("write v2-feat");
    run_git(repo, &["commit", "-am", "b", "--quiet"]);

    run_git(repo, &["checkout", "-q", "main"]);
    std::fs::write(repo.join("f.txt"), "v2-main\n").expect("write v2-main");
    run_git(repo, &["commit", "-am", "c", "--quiet"]);

    // --no-ff guarantees an actual merge commit; --no-commit + manual
    // resolution to a value distinct from both parents avoids history
    // simplification (and is more representative of real-world merges
    // with conflicts).
    run_git(
        repo,
        &[
            "merge",
            "--no-ff",
            "--no-commit",
            "--quiet",
            "--strategy-option=theirs",
            "feat",
        ],
    );
    std::fs::write(repo.join("f.txt"), "v2-merged\n").expect("write merge resolution");
    run_git(repo, &["commit", "-am", "merge", "--quiet"]);

    let repo_str = repo.to_str().expect("repo utf-8");
    let merge_hash = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .expect("git rev-parse")
        .stdout;
    let merge_hash = String::from_utf8(merge_hash).expect("hash utf-8").trim().to_string();

    let patch =
        get_commit_diff(repo_str, &merge_hash, "f.txt", None).expect("get_commit_diff must succeed");
    assert!(
        patch.contains("-v2-main") && patch.contains("+v2-merged"),
        "merge commit patch must show first-parent diff (-v2-main / +v2-merged) — \
         pre-fix `git show <merge>` produced an EMPTY combined diff because the merge \
         result was uninteresting against the feature-side parent. Got:\n{}",
        patch
    );
}


// ── file_first_commit (firstCommit mode) ─────────────────────────────

/// Basic creation commit lookup: 3 commits (create, modify, modify); first_commit
/// returns the original create commit (oldest), not HEAD.
#[test]
fn test_file_first_commit_returns_creation() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    run_git(repo, &["config", "user.email", "first@example.com"]);
    run_git(repo, &["config", "user.name", "First Author"]);

    std::fs::write(repo.join("a.txt"), "v1\n").expect("write v1");
    run_git(repo, &["add", "a.txt"]);
    run_git(repo, &["commit", "-m", "create a.txt", "--quiet"]);

    std::fs::write(repo.join("a.txt"), "v2\n").expect("write v2");
    run_git(repo, &["commit", "-am", "modify a.txt v2", "--quiet"]);

    std::fs::write(repo.join("a.txt"), "v3\n").expect("write v3");
    run_git(repo, &["commit", "-am", "modify a.txt v3", "--quiet"]);

    let repo_str = repo.to_str().expect("repo utf-8");
    let creation = file_first_commit(repo_str, "a.txt")
        .expect("file_first_commit must succeed")
        .expect("creation commit must be Some for an existing tracked file");
    assert_eq!(
        creation.message, "create a.txt",
        "firstCommit must return the CREATE commit, not the latest modification. Got: {:?}",
        creation
    );
    assert!(!creation.hash.is_empty(), "hash must be populated");
    assert!(!creation.author_email.is_empty(), "author email must be populated");
}

/// Rename robustness: file created as `old.txt`, later renamed to `new.txt`.
/// Querying first_commit on the CURRENT name must follow the rename and
/// return the original create commit — not the rename commit.
#[test]
fn test_file_first_commit_follows_renames() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    run_git(repo, &["config", "user.email", "rename@example.com"]);
    run_git(repo, &["config", "user.name", "Rename Author"]);

    std::fs::write(repo.join("old.txt"), "original content\n").expect("write old");
    run_git(repo, &["add", "old.txt"]);
    run_git(repo, &["commit", "-m", "create old.txt (creation)", "--quiet"]);

    // Padding modification so rename is not the first commit reachable from new.txt.
    std::fs::write(repo.join("old.txt"), "original content v2\n").expect("modify old");
    run_git(repo, &["commit", "-am", "modify old.txt", "--quiet"]);

    run_git(repo, &["mv", "old.txt", "new.txt"]);
    run_git(repo, &["commit", "-m", "rename old.txt -> new.txt", "--quiet"]);

    let repo_str = repo.to_str().expect("repo utf-8");
    let creation = file_first_commit(repo_str, "new.txt")
        .expect("file_first_commit must succeed")
        .expect("creation must be Some — --follow should trace back through the rename");
    assert_eq!(
        creation.message, "create old.txt (creation)",
        "firstCommit on new.txt must return the original old.txt creation commit \
         (git log --follow --diff-filter=A --max-count=1 traces back through the rename to the \
         original add). Returning the rename commit means --follow is missing or git classified \
         the rename as Add. Got: {:?}",
        creation
    );
}

/// Deleted-file robustness: file existed for two commits, then was deleted.
/// first_commit must still return the original creation commit even though
/// the file is no longer in HEAD.
#[test]
fn test_file_first_commit_works_for_deleted_files() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    run_git(repo, &["config", "user.email", "deleted@example.com"]);
    run_git(repo, &["config", "user.name", "Deleted Author"]);

    std::fs::write(repo.join("gone.txt"), "hello\n").expect("write gone");
    run_git(repo, &["add", "gone.txt"]);
    run_git(repo, &["commit", "-m", "create gone.txt", "--quiet"]);

    std::fs::write(repo.join("gone.txt"), "hello v2\n").expect("modify gone");
    run_git(repo, &["commit", "-am", "modify gone.txt", "--quiet"]);

    run_git(repo, &["rm", "gone.txt"]);
    run_git(repo, &["commit", "-m", "delete gone.txt", "--quiet"]);

    let repo_str = repo.to_str().expect("repo utf-8");
    let creation = file_first_commit(repo_str, "gone.txt")
        .expect("file_first_commit must succeed for deleted files")
        .expect("creation must be Some — deleted files still have a creation commit");
    assert_eq!(
        creation.message, "create gone.txt",
        "firstCommit on a deleted file must return the original creation commit. Got: {:?}",
        creation
    );
}

/// Nonexistent file: first_commit returns Ok(None), not an error.
#[test]
fn test_file_first_commit_returns_none_for_nonexistent_file() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    run_git(repo, &["config", "user.email", "none@example.com"]);
    run_git(repo, &["config", "user.name", "None Author"]);
    std::fs::write(repo.join("only.txt"), "x\n").expect("write only");
    run_git(repo, &["add", "only.txt"]);
    run_git(repo, &["commit", "-m", "only commit", "--quiet"]);

    let repo_str = repo.to_str().expect("repo utf-8");
    let result = file_first_commit(repo_str, "never-existed.txt")
        .expect("git log on a nonexistent path is not an error — just empty output");
    assert!(result.is_none(), "nonexistent file must yield None, got: {:?}", result);
}

/// Renamed THEN deleted: `old.txt` -> `new.txt` -> `git rm new.txt`.
/// Querying by the post-rename name (`new.txt`) must STILL return the original
/// `old.txt` creation commit. `--follow` traces back through both the delete
/// and the rename via tree traversal even though `new.txt` is no longer in
/// HEAD. This pins the contract advertised by the tool description: "correct
/// across renames; works for deleted files" — the two compose.
#[test]
fn test_file_first_commit_renamed_then_deleted_traces_to_original_create() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path();
    run_git(repo, &["init", "--quiet", "-b", "main"]);
    run_git(repo, &["config", "user.email", "rename-del@example.com"]);
    run_git(repo, &["config", "user.name", "RenameDel Author"]);

    std::fs::write(repo.join("old.txt"), "original\n").expect("write old");
    run_git(repo, &["add", "old.txt"]);
    run_git(repo, &["commit", "-m", "create old.txt", "--quiet"]);

    run_git(repo, &["mv", "old.txt", "new.txt"]);
    run_git(repo, &["commit", "-m", "rename old.txt -> new.txt", "--quiet"]);

    run_git(repo, &["rm", "new.txt"]);
    run_git(repo, &["commit", "-m", "delete new.txt", "--quiet"]);

    let repo_str = repo.to_str().expect("repo utf-8");
    let creation = file_first_commit(repo_str, "new.txt")
        .expect("file_first_commit on renamed-and-deleted file must succeed")
        .expect(
            "creation must be Some — --follow on the post-rename name must trace back \
             through delete + rename to the original add",
        );
    assert_eq!(
        creation.message, "create old.txt",
        "renamed-and-deleted file queried by the post-rename name must return the \
         original creation commit (compose: --follow + --diff-filter=A across rename + \
         delete). If the result is the rename commit, --follow regressed for deleted paths. \
         Got: {:?}",
        creation
    );
}


// ─── Shallow-clone detection tests ──────────────────────

/// Build a tempdir initialised as a real git repo. Required because
/// `detect_shallow` / `shallow_fingerprint` now resolve the shallow file
/// location via `git rev-parse --git-path shallow`, which fails on a
/// synthetic `.git/` directory that was never `git init`ed.
fn make_real_git_repo() -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let status = std::process::Command::new("git")
        .arg("init")
        .arg("-q")
        .current_dir(dir.path())
        .status()
        .expect("git init must run");
    assert!(status.success(), "git init failed");
    dir
}

#[test]
fn test_detect_shallow_returns_none_for_non_git_dir() {
    shallow_cache_clear();
    let dir = tempfile::TempDir::new().expect("tempdir");
    let info = detect_shallow(dir.path().to_str().unwrap());
    assert!(info.is_none(), "non-git dir is not shallow");
}

#[test]
fn test_detect_shallow_returns_none_when_no_shallow_file() {
    shallow_cache_clear();
    let dir = make_real_git_repo();
    let info = detect_shallow(dir.path().to_str().unwrap());
    assert!(info.is_none(), "no .git/shallow => not shallow");
}

#[test]
fn test_detect_shallow_reads_boundaries() {
    shallow_cache_clear();
    let dir = make_real_git_repo();
    std::fs::write(
        dir.path().join(".git").join("shallow"),
        "abc1230000000000000000000000000000000001\nabc1230000000000000000000000000000000002\n",
    )
    .unwrap();

    let info = detect_shallow(dir.path().to_str().unwrap()).expect("shallow detected");
    assert_eq!(info.boundaries.len(), 2);
    assert!(info.boundaries[0].starts_with("abc123"));
}

#[test]
fn test_detect_shallow_ignores_blank_lines() {
    shallow_cache_clear();
    let dir = make_real_git_repo();
    std::fs::write(dir.path().join(".git").join("shallow"), "\n\n  \n").unwrap();
    assert!(
        detect_shallow(dir.path().to_str().unwrap()).is_none(),
        "only-whitespace shallow file == not shallow"
    );
}

#[test]
fn test_shallow_fingerprint_is_sorted_and_deduped() {
    shallow_cache_clear();
    let dir = make_real_git_repo();
    std::fs::write(
        dir.path().join(".git").join("shallow"),
        "bbb\naaa\nbbb\nccc\n",
    )
    .unwrap();

    let fp = shallow_fingerprint(dir.path().to_str().unwrap()).expect("fp");
    assert_eq!(fp, "aaa,bbb,ccc", "fingerprint must be sorted and deduped");
}

#[test]
fn test_shallow_fingerprint_changes_when_unshallowed() {
    shallow_cache_clear();
    let dir = make_real_git_repo();
    let shallow_path = dir.path().join(".git").join("shallow");

    std::fs::write(&shallow_path, "abc\n").unwrap();
    let before = shallow_fingerprint(dir.path().to_str().unwrap());
    assert_eq!(before.as_deref(), Some("abc"));

    // Bump mtime so the memo notices the change. Without the sleep, the
    // remove below can land in the same FS tick as the create on fast disks.
    std::thread::sleep(std::time::Duration::from_millis(15));

    // Simulate `git fetch --unshallow`: shallow file goes away.
    std::fs::remove_file(&shallow_path).unwrap();
    let after = shallow_fingerprint(dir.path().to_str().unwrap());
    assert_eq!(after, None, "after unshallow, fingerprint becomes None");
}

#[test]
fn test_shallow_fingerprint_resolves_path_via_git() {
    shallow_cache_clear();
    let dir = make_real_git_repo();
    // Mirror what worktrees do: ask git where shallow would live, then
    // write there. This proves we are not hard-coding `<repo>/.git/shallow`.
    let resolved = std::process::Command::new("git")
        .args(["rev-parse", "--git-path", "shallow"])
        .current_dir(dir.path())
        .output()
        .expect("git rev-parse");
    let target = String::from_utf8(resolved.stdout).unwrap();
    let target_path = dir.path().join(target.trim());
    std::fs::write(&target_path, "abc\n").unwrap();

    let fp = shallow_fingerprint(dir.path().to_str().unwrap());
    assert_eq!(
        fp.as_deref(),
        Some("abc"),
        "shallow_fingerprint must read via git-resolved path"
    );
}

#[test]
fn test_shallow_warning_text_mentions_unshallow_command() {
    let info = ShallowInfo {
        boundaries: vec!["deadbeefdeadbeefdeadbeefdeadbeefdeadbeef".to_string()],
    };
    let text = info.warning_text();
    assert!(text.contains("shallow-cloned"));
    assert!(text.contains("git fetch --unshallow"));
    // Truncated preview (12 chars).
    assert!(text.contains("deadbeefdead"));
}

#[test]
fn test_shallow_warning_text_truncates_when_many_boundaries() {
    let info = ShallowInfo {
        boundaries: (0..5).map(|i| format!("{:040x}", i)).collect(),
    };
    let text = info.warning_text();
    assert!(text.contains("+2 more"), "more-than-3 boundaries should show +N more, got: {text}");
}


#[test]
fn test_shallow_fingerprint_resolves_path_for_real_worktree() {
    shallow_cache_clear();

    // Build a parent repo with one commit so `worktree add` succeeds.
    let parent = make_real_git_repo();
    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(parent.path())
            .status()
            .expect("git");
        assert!(status.success(), "git {:?} failed", args);
    };
    run(&["config", "user.email", "x@x"]);
    run(&["config", "user.name", "X"]);
    run(&["commit", "-q", "--allow-empty", "-m", "init"]);

    // Create a linked worktree. `git worktree add` writes a `.git` FILE
    // (gitfile pointing at <parent>/.git/worktrees/<name>/), not a dir.
    let wt_path = parent.path().join("linked-worktree");
    let status = std::process::Command::new("git")
        .args(["worktree", "add", "-q", "-b", "feat-branch"])
        .arg(&wt_path)
        .current_dir(parent.path())
        .status()
        .expect("git worktree add");
    assert!(status.success(), "git worktree add failed");

    // Sanity-check: worktree's `.git` is a gitfile, not a directory — this is
    // the exact case the hard-coded `<repo>/.git/shallow` path used to miss.
    let dot_git = wt_path.join(".git");
    assert!(
        std::fs::metadata(&dot_git).unwrap().is_file(),
        "worktree's .git must be a gitfile, not a directory"
    );

    // Drop a shallow file at the gitdir location git resolves to.
    let resolved = std::process::Command::new("git")
        .args(["rev-parse", "--git-path", "shallow"])
        .current_dir(&wt_path)
        .output()
        .expect("git rev-parse");
    assert!(resolved.status.success(), "git rev-parse failed");
    let rel = String::from_utf8(resolved.stdout).unwrap();
    let target = wt_path.join(rel.trim());
    if let Some(pd) = target.parent() {
        std::fs::create_dir_all(pd).ok();
    }
    std::fs::write(&target, "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef\n").unwrap();

    // Hard-coded `<repo>/.git/shallow` would have looked at a path that does
    // NOT exist (worktree's .git is a file). The git-resolved path lives
    // under the parent's .git/worktrees/<name>/shallow.
    let fp = shallow_fingerprint(wt_path.to_str().unwrap());
    assert_eq!(
        fp.as_deref(),
        Some("deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"),
        "shallow_fingerprint must resolve via git for linked worktrees"
    );
}


#[test]
fn test_git_spawn_error_names_the_fix_when_the_path_is_fine() {
    let err = std::io::Error::new(std::io::ErrorKind::NotFound, "program not found");
    let msg = git_spawn_error(".", &err);
    assert!(msg.contains("git is not available"), "got: {msg}");
    assert!(msg.contains("PATH"), "message must carry the remedy, got: {msg}");
}

#[test]
fn test_git_spawn_error_blames_the_path_not_the_binary() {
    let err = std::io::Error::new(std::io::ErrorKind::NotFound, "program not found");
    let msg = git_spawn_error("/nonexistent/repo/path/xyz", &err);
    assert!(
        msg.starts_with("Not a git repository: '/nonexistent/repo/path/xyz'"),
        "an unusable working dir must not be reported as a missing git, got: {msg}"
    );
    assert!(!msg.contains("PATH"), "got: {msg}");
}

#[test]
fn test_git_spawn_error_without_repo_falls_back_to_binary_diagnosis() {
    let err = std::io::Error::new(std::io::ErrorKind::NotFound, "program not found");
    let msg = git_spawn_error("", &err);
    assert!(msg.contains("git is not available"), "got: {msg}");
}

#[test]
fn test_git_spawn_error_stays_neutral_when_the_failure_is_inconclusive() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let err = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "access is denied");
    let msg = git_spawn_error(&dir.path().display().to_string(), &err);
    assert!(msg.starts_with("Failed to start git in "), "got: {msg}");
    assert!(!msg.contains("Install git"), "a denied spawn is not a missing git, got: {msg}");
    assert!(!msg.contains("Not a git repository"), "got: {msg}");
}

#[test]
fn test_git_command_error_maps_missing_repo_to_actionable_message() {
    let msg = git_command_error(
        "C:/tmp/not-a-repo",
        "rev-parse --abbrev-ref HEAD",
        "fatal: not a git repository (or any of the parent directories): .git\n",
        Some(128),
    );
    assert!(
        msg.starts_with("Not a git repository: 'C:/tmp/not-a-repo'"),
        "got: {msg}"
    );
    assert!(!msg.contains("fatal:"), "raw git stderr must not leak, got: {msg}");
}

#[test]
fn test_git_command_error_keeps_subcommand_context() {
    let msg = git_command_error("C:/repo", "blame", "fatal: no such path 'nope.rs'\n", Some(128));
    assert_eq!(msg, "git blame failed: fatal: no such path 'nope.rs'");
}

#[test]
fn test_git_command_error_without_subcommand() {
    let msg = git_command_error("C:/repo", "", "boom", Some(128));
    assert_eq!(msg, "git command failed: boom");
}

#[test]
fn test_spawn_and_stderr_paths_agree_on_the_repo_message() {
    let err = std::io::Error::new(std::io::ErrorKind::NotFound, "program not found");
    assert_eq!(
        git_spawn_error("/nonexistent/repo/path/xyz", &err),
        git_command_error(
            "/nonexistent/repo/path/xyz",
            "rev-parse",
            "fatal: not a git repository (or any of the parent directories): .git",
            Some(128)
        )
    );
}

#[test]
fn test_run_git_reports_non_repository_directory() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let mut cmd = Command::new("git");
    cmd.current_dir(dir.path()).args(["rev-parse", "--abbrev-ref", "HEAD"]);

    let err = super::run_git(&mut cmd).expect_err("a non-repository directory must fail");
    assert_eq!(err, not_a_git_repo_error(&dir.path().display().to_string()));
}

#[test]
fn test_run_git_names_the_failing_subcommand() {
    let repo = make_real_git_repo();
    let mut cmd = Command::new("git");
    cmd.current_dir(repo.path()).args(["log", "--", "no-such-file-here.txt", "--bogus-flag"]);

    let err = super::run_git(&mut cmd).expect_err("a bad flag must fail");
    assert!(err.starts_with("git log failed: "), "got: {err}");
}

#[test]
fn test_git_command_error_ignores_a_path_that_quotes_the_fatal_text() {
    let repo = make_real_git_repo();
    let msg = git_command_error(
        &repo.path().display().to_string(),
        "blame",
        "fatal: no such path 'not a git repository' in HEAD",
        Some(128),
    );
    assert_eq!(
        msg,
        "git blame failed: fatal: no such path 'not a git repository' in HEAD"
    );
}

#[test]
fn test_git_command_error_detects_non_repository_without_english_stderr() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path().display().to_string();
    let msg = git_command_error(&repo, "rev-parse", "fatal: ce n'est pas un dépôt git", Some(128));
    assert_eq!(msg, not_a_git_repo_error(&repo));
}

#[test]
fn test_git_command_error_skips_the_probe_for_non_fatal_exits() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let repo = dir.path().display().to_string();
    // `git config --get-regexp` exits 1 for "key not set" — a routine outcome
    // read_eol_config relies on, not a broken `repo` argument.
    let msg = git_command_error(&repo, "config", "", Some(1));
    assert_eq!(msg, "git config failed: ");
}

#[test]
fn test_git_command_error_does_not_claim_a_bare_repository_is_no_repository() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    let status = Command::new("git")
        .args(["init", "--bare", "-q"])
        .current_dir(dir.path())
        .env_remove("GIT_DIR")
        .status()
        .expect("git init --bare");
    assert!(status.success(), "git init --bare failed");

    // Asserted directly so the test cannot pass vacuously through the wrapper.
    assert!(
        !no_repository_below(dir.path(), false),
        "a bare repository must never be reported as a non-repository"
    );

    let msg = git_command_error(
        &dir.path().display().to_string(),
        "log",
        "fatal: quelque chose a échoué",
        Some(128),
    );
    assert_eq!(msg, "git log failed: fatal: quelque chose a échoué");
}

#[test]
fn test_no_repository_below_accepts_a_linked_worktree() {
    let parent = make_real_git_repo();
    let run = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(parent.path())
            .env_remove("GIT_DIR")
            .env("GIT_AUTHOR_NAME", "Test Author")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test Author")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("git");
        assert!(status.success(), "git {:?} failed", args);
    };
    run(&["commit", "-q", "--allow-empty", "-m", "init"]);

    let wt_path = parent.path().join("linked-worktree");
    let status = Command::new("git")
        .args(["worktree", "add", "-q", "-b", "probe-branch"])
        .arg(&wt_path)
        .current_dir(parent.path())
        .env_remove("GIT_DIR")
        .status()
        .expect("git worktree add");
    assert!(status.success(), "git worktree add failed");

    // A worktree's `.git` is a FILE; the walk must still count it as a repo.
    assert!(
        !no_repository_below(&wt_path, false),
        "a linked worktree must never be reported as a non-repository"
    );
}

#[test]
fn test_git_dir_override_suppresses_the_filesystem_probe() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    assert!(
        no_repository_below(dir.path(), false),
        "the walk itself sees no repository here"
    );
    assert!(
        !no_repository_below(dir.path(), true),
        "GIT_DIR redirects discovery, so the walk must not return a verdict"
    );
}
