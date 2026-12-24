use super::*;
use std::sync::{Arc, RwLock};
use crate::mcp::handlers::WorkspaceBinding;
use serde_json::json;
use std::path::PathBuf;

fn regex_occurrence_context_fixture() -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    let original = format!("FIRST_CONTEXT\nFoo\n{}SECOND_CONTEXT\nFoo\n", "\n".repeat(12));
    std::fs::write(tmp.path().join("context.txt"), &original).unwrap();
    (tmp, original)
}

#[test]
fn test_regex_nth_context_checks_selected_occurrence() {
    let (tmp, original) = regex_occurrence_context_fixture();
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": "context.txt", "regex": true,
        "edits": [{"search": "Foo", "replace": "Changed", "occurrence": 2,
                   "expectedContext": "SECOND_CONTEXT"}]
    }));
    assert!(!result.is_error, "{}", result.content[0].text);
    assert_eq!(std::fs::read_to_string(tmp.path().join("context.txt")).unwrap(),
        original.replace("SECOND_CONTEXT\nFoo", "SECOND_CONTEXT\nChanged"));
}

#[test]
fn test_regex_nth_context_rejects_context_only_near_first_match() {
    let (tmp, original) = regex_occurrence_context_fixture();
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": "context.txt", "regex": true,
        "edits": [{"search": "Foo", "replace": "Changed", "occurrence": 2,
                   "expectedContext": "FIRST_CONTEXT"}]
    }));
    assert!(result.is_error, "{}", result.content[0].text);
    assert!(result.content[0].text.contains("Expected context"));
    assert_eq!(std::fs::read(tmp.path().join("context.txt")).unwrap(), original.as_bytes());
}

#[test]
fn test_regex_nth_context_validates_bounds_before_context() {
    let (tmp, original) = regex_occurrence_context_fixture();
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": "context.txt", "regex": true,
        "edits": [{"search": "Foo", "replace": "Changed", "occurrence": 3,
                   "expectedContext": "ABSENT_CONTEXT"}]
    }));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("Occurrence 3 requested"), "{}", result.content[0].text);
    assert_eq!(std::fs::read(tmp.path().join("context.txt")).unwrap(), original.as_bytes());
}

#[test]
fn test_regex_nth_context_replace_all_preserves_first_match_contract() {
    let (tmp, original) = regex_occurrence_context_fixture();
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": "context.txt", "regex": true,
        "edits": [{"search": "Foo", "replace": "Changed", "occurrence": 0,
                   "expectedContext": "FIRST_CONTEXT"}]
    }));
    assert!(!result.is_error, "{}", result.content[0].text);
    assert_eq!(std::fs::read_to_string(tmp.path().join("context.txt")).unwrap(), original.replace("Foo", "Changed"));
}

#[test]
fn test_regex_nth_context_preserves_capture_expansion() {
    let (tmp, original) = regex_occurrence_context_fixture();
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": "context.txt", "regex": true,
        "edits": [{"search": "F(o+)", "replace": "$1$1", "occurrence": 2,
                   "expectedContext": "SECOND_CONTEXT"}]
    }));
    assert!(!result.is_error, "{}", result.content[0].text);
    assert_eq!(std::fs::read_to_string(tmp.path().join("context.txt")).unwrap(),
        original.replace("SECOND_CONTEXT\nFoo", "SECOND_CONTEXT\noooo"));
}

/// Helper: create a HandlerContext with server_dir pointing to a temp directory.
fn make_ctx(dir: &std::path::Path) -> HandlerContext {
    HandlerContext {
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(dir.to_string_lossy().to_string()))),
        ..HandlerContext::default()
    }
}

/// Helper: create a temp file with given content, return (dir, filename, full_path).
fn create_temp_file(content: &str) -> (tempfile::TempDir, String, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let filename = "test_file.txt";
    let path = tmp.path().join(filename);
    std::fs::write(&path, content).unwrap();
    (tmp, filename.to_string(), path)
}

/// Helper: like `create_temp_file` but uses a `.rs` extension. Required by
/// brace-balance tests because `.txt` (the default in `create_temp_file`) is
/// in the prose-extension skip list, which silences `braceBalanceWarnings`.
fn create_temp_source_file(content: &str) -> (tempfile::TempDir, String, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let filename = "test_file.rs";
    let path = tmp.path().join(filename);
    std::fs::write(&path, content).unwrap();
    (tmp, filename.to_string(), path)
}

/// Helper: create a temp file with a custom name, return full path.
fn create_named_temp_file(dir: &std::path::Path, name: &str, content: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    path
}

// ─── Mode A: Line-range operations ──────────────────────────────────

#[test]
fn test_successful_edit_reindex_increments_index_epoch() {
    let temp = tempfile::tempdir().unwrap();
    create_named_temp_file(temp.path(), "tracked.cs", "class Before {}\n");
    let ctx = make_ctx_with_ext(temp.path(), "cs");
    let before = ctx.index_epoch.load(std::sync::atomic::Ordering::Acquire);

    let result = handle_xray_edit(&ctx, &json!({
        "path": "tracked.cs",
        "edits": [{ "search": "Before", "replace": "After" }],
    }));
    assert!(!result.is_error, "{}", result.content[0].text);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["reindexStatus"], "completed", "{response}");
    assert_eq!(response["contentIndexUpdated"], true, "{response}");
    assert!(
        ctx.index_epoch.load(std::sync::atomic::Ordering::Acquire) > before,
        "successful synchronous reindex must invalidate continuation tokens: {response}",
    );
}


#[test]
fn test_mode_a_replace_single_line() {
    let (tmp, filename, path) = create_temp_file("line1\nline2\nline3\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 2, "content": "replaced" }
        ]
    }));

    assert!(!result.is_error, "Expected success, got error: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("replaced"), "File should contain replaced line");
    assert!(content.contains("line1"), "Line 1 should be preserved");
    assert!(content.contains("line3"), "Line 3 should be preserved");
    assert!(!content.contains("line2"), "Line 2 should be replaced");
}

#[test]
fn test_mode_a_replace_range() {
    let (tmp, filename, path) = create_temp_file("line1\nline2\nline3\nline4\nline5\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 4, "content": "new_content" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("line1"));
    assert!(content.contains("new_content"));
    assert!(content.contains("line5"));
    assert!(!content.contains("line2"));
    assert!(!content.contains("line3"));
    assert!(!content.contains("line4"));
}

#[test]
fn test_mode_a_insert_before_line() {
    let (tmp, filename, path) = create_temp_file("line1\nline2\nline3\n");
    let ctx = make_ctx(tmp.path());

    // endLine < startLine = insert mode
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 1, "content": "inserted" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.split('\n').collect();
    assert_eq!(lines[0], "line1");
    assert_eq!(lines[1], "inserted");
    assert_eq!(lines[2], "line2");
    assert_eq!(lines[3], "line3");
}

#[test]
fn test_mode_a_delete_lines() {
    let (tmp, filename, path) = create_temp_file("line1\nline2\nline3\nline4\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 3, "content": "" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("line1"));
    assert!(content.contains("line4"));
    assert!(!content.contains("line2"));
    assert!(!content.contains("line3"));
}

#[test]
fn test_mode_a_multiple_operations_bottom_up() {
    let (tmp, filename, path) = create_temp_file("a\nb\nc\nd\ne\n");
    let ctx = make_ctx(tmp.path());

    // Replace line 4 and line 2 — should work regardless of order
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 2, "content": "B" },
            { "startLine": 4, "endLine": 4, "content": "D" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.split('\n').collect();
    assert_eq!(lines[0], "a");
    assert_eq!(lines[1], "B");
    assert_eq!(lines[2], "c");
    assert_eq!(lines[3], "D");
    assert_eq!(lines[4], "e");
}

#[test]
fn test_mode_a_overlap_error() {
    let (tmp, filename, _) = create_temp_file("a\nb\nc\nd\ne\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 4, "content": "X" },
            { "startLine": 3, "endLine": 5, "content": "Y" }
        ]
    }));

    assert!(result.is_error, "Overlapping operations should fail");
}

#[test]
fn test_mode_a_out_of_range_error() {
    let (tmp, filename, _) = create_temp_file("a\nb\nc\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 10, "endLine": 10, "content": "X" }
        ]
    }));

    assert!(result.is_error, "Out-of-range startLine should fail");
}

#[test]
fn test_mode_a_expected_line_count_mismatch() {
    let (tmp, filename, _) = create_temp_file("a\nb\nc\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 1, "endLine": 1, "content": "X" }
        ],
        "expectedLineCount": 100
    }));

    assert!(result.is_error, "expectedLineCount mismatch should fail");
    let text = &result.content[0].text;
    assert!(text.contains("Expected 100 lines"), "Error should mention expected count");
}

// ─── Mode B: Text-match edits ────────────────────────────────────────

#[test]
fn test_mode_b_literal_replace_all() {
    let (tmp, filename, path) = create_temp_file("foo bar foo baz foo\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "foo", "replace": "qux" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "qux bar qux baz qux\n");
}

#[test]
fn test_mode_b_literal_replace_specific_occurrence() {
    let (tmp, filename, path) = create_temp_file("foo bar foo baz foo\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "foo", "replace": "qux", "occurrence": 2 }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "foo bar qux baz foo\n");
}

#[test]
fn test_mode_b_regex_replace() {
    let (tmp, filename, path) = create_temp_file("count: 10\nmax: 20\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": r"\d+", "replace": "0" }
        ],
        "regex": true
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "count: 0\nmax: 0\n");
}

#[test]
fn test_mode_b_text_not_found_error() {
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "nonexistent", "replace": "x" }
        ]
    }));

    assert!(result.is_error, "Text not found should fail");
    let text = &result.content[0].text;
    assert!(text.contains("not found"), "Error should mention not found");
}

// ─── General tests ───────────────────────────────────────────────────

#[test]
fn test_file_not_found_error() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "nonexistent.txt",
        "edits": [
            { "search": "x", "replace": "y" }
        ]
    }));

    assert!(result.is_error, "Nonexistent file should fail");
    let text = &result.content[0].text;
    assert!(text.contains("not found"), "Error should mention not found");
}

#[test]
fn test_both_operations_and_edits_error() {
    let (tmp, filename, _) = create_temp_file("hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [{ "startLine": 1, "endLine": 1, "content": "X" }],
        "edits": [{ "search": "hello", "replace": "bye" }]
    }));

    assert!(result.is_error, "Both operations and edits should fail");
    let text = &result.content[0].text;
    assert!(text.contains("not both"), "Error should mention 'not both'");
}

#[test]
fn test_neither_operations_nor_edits_error() {
    let (tmp, filename, _) = create_temp_file("hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename
    }));

    assert!(result.is_error, "Neither operations nor edits should fail");
}

#[test]
fn test_dry_run_does_not_write() {
    let (tmp, filename, path) = create_temp_file("original content\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "original", "replace": "modified" }
        ],
        "dryRun": true
    }));

    assert!(!result.is_error);
    // File should NOT be modified
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "original content\n", "dryRun should not modify file");

    // Response should contain diff
    let text = &result.content[0].text;
    assert!(text.contains("diff"), "dryRun should return diff");
    assert!(text.contains("dryRun"), "Response should mention dryRun");
}

#[test]
fn test_unified_diff_format() {
    let (tmp, filename, _) = create_temp_file("line1\nline2\nline3\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 2, "content": "REPLACED" }
        ],
        "dryRun": true
    }));

    assert!(!result.is_error);
    let text = &result.content[0].text;
    // Unified diff should contain --- and +++ headers
    assert!(text.contains("a/"), "Diff should have a/ header");
    assert!(text.contains("b/"), "Diff should have b/ header");
}

#[test]
fn test_crlf_preservation() {
    let (tmp, filename, path) = create_temp_file("line1\r\nline2\r\nline3\r\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 2, "content": "REPLACED" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    // Should preserve CRLF line endings
    assert!(content.contains("\r\n"), "CRLF should be preserved");
    assert!(content.contains("REPLACED\r\n"), "Replaced line should have CRLF ending");
}


#[test]
fn test_mixed_line_endings_are_rejected_without_writing() {
    let original = b"first\r\nsecond\nthird\r\n";
    for dry_run in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let path = root.join("mixed.txt");
        std::fs::write(&path, original).unwrap();
        let ctx = make_ctx(&root);

        let result = handle_xray_edit(&ctx, &json!({
            "path": "mixed.txt",
            "dryRun": dry_run,
            "edits": [{ "search": "second", "replace": "changed" }],
        }));

        assert!(result.is_error);
        assert!(result.content[0].text.contains("mixed LF and CRLF"));
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }
}


#[test]
fn test_mixed_line_endings_abort_multi_file_batch() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let clean_path = root.join("clean.txt");
    let mixed_path = root.join("mixed.txt");
    std::fs::write(&clean_path, b"target\n").unwrap();
    std::fs::write(&mixed_path, b"target\r\nmiddle\ntail\r\n").unwrap();
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["clean.txt", "mixed.txt"],
        "edits": [{ "search": "target", "replace": "changed" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("mixed LF and CRLF"));
    assert_eq!(std::fs::read(&clean_path).unwrap(), b"target\n");
    assert_eq!(
        std::fs::read(&mixed_path).unwrap(),
        b"target\r\nmiddle\ntail\r\n"
    );
}

#[test]
fn test_empty_file() {
    let (tmp, filename, path) = create_temp_file("");
    let ctx = make_ctx(tmp.path());

    // Insert into empty file
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 1, "endLine": 0, "content": "new content" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("new content"));
}

#[test]
fn test_empty_file_replace_rejected_with_insert_hint() {
    // Regression for `docs/user-stories/todo_approved_2026-04-24_expected-line-count-empty-file-semantics.md`.
    // Previously an empty file was internally treated as 1 phantom line slot,
    // so REPLACE 1..1 silently succeeded and wrote content WITHOUT a trailing
    // newline — while the response simultaneously reported `originalLineCount: 0`.
    // After the carve-out, REPLACE on an empty file must error with an explicit
    // hint pointing at the canonical INSERT idiom.
    let (tmp, filename, _path) = create_temp_file("");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 1, "endLine": 1, "content": "hello" }
        ]
    }));

    assert!(result.is_error, "REPLACE 1..1 on empty file must error");
    let text = &result.content[0].text;
    assert!(text.contains("empty file"), "error should mention 'empty file': {text}");
    assert!(text.contains("INSERT"), "error should suggest INSERT mode: {text}");
    assert!(text.contains("startLine: 1, endLine: 0"),
        "error should spell out the canonical INSERT idiom: {text}");
}

#[test]
fn test_empty_file_insert_with_expected_line_count_zero() {
    // Verifies the contract: empty file → expectedLineCount: 0 → INSERT 1..0
    // succeeds. This is the LLM round-trip path (after a previous edit returned
    // `newLineCount: 0` on a freshly-emptied file).
    let (tmp, filename, path) = create_temp_file("");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "expectedLineCount": 0,
        "operations": [
            { "startLine": 1, "endLine": 0, "content": "hello" }
        ]
    }));

    assert!(!result.is_error,
        "empty file + expectedLineCount=0 + INSERT 1..0 should succeed: {}",
        result.content[0].text);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("hello"));
}

#[test]
fn test_round_trip_new_line_count_to_expected_line_count() {
    // End-to-end round-trip guard for the documented contract:
    //   1. perform an edit → response carries `newLineCount`
    //   2. feed that value back as `expectedLineCount` on the next edit
    //   3. the next edit must NOT fail with an off-by-one
    // Uses a file whose final byte is `\n` because that is the historical
    // off-by-one trap (`split('\n').count()` returned N+1 for `"a\nb\nc\n"`).
    let (tmp, filename, _path) = create_temp_file("a\nb\nc\n");
    let ctx = make_ctx(tmp.path());

    // Edit 1 — replace line 2.
    let result1 = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 2, "content": "B" }
        ]
    }));
    assert!(!result1.is_error, "first edit should succeed: {}", result1.content[0].text);
    let v1: serde_json::Value = serde_json::from_str(&result1.content[0].text).unwrap();
    let new_line_count = v1.get("newLineCount").and_then(|v| v.as_u64())
        .expect("response must carry newLineCount");
    assert_eq!(new_line_count, 3, "human semantics: 'a\\nB\\nc\\n' is 3 lines");

    // Edit 2 — feed newLineCount back as expectedLineCount.
    let result2 = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "expectedLineCount": new_line_count,
        "operations": [
            { "startLine": 1, "endLine": 1, "content": "A" }
        ]
    }));
    assert!(!result2.is_error,
        "round-trip newLineCount → expectedLineCount must not off-by-one: {}",
        result2.content[0].text);
}

/// Regression for `user-stories/xray-edit-blank-line-only-file-line-count-drift.md`.
/// A file containing exactly one blank line (`"\n"`) splits to `["", ""]`.
/// The earlier carve-out only handled the empty-file `[""]` case, leaving
/// blank-line-only files reporting `originalLineCount: 1` while
/// `apply_line_operations` still saw 2 addressable lines — REPLACE 1..2 /
/// DELETE 1..2 / range checks against line 2 silently succeeded against a
/// phantom slot. The generalized rule (drop the trailing-empty sentinel for
/// any non-empty `lines`) eliminates the phantom across all files.
#[test]
fn test_blank_line_only_file_lf_treated_as_one_line() {
    let (tmp, filename, _) = create_temp_file("\n");
    let ctx = make_ctx(tmp.path());

    // Range 1..2 must error — line 2 is the phantom slot, not addressable.
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 1, "endLine": 2, "content": "x" }
        ]
    }));
    assert!(result.is_error,
        "REPLACE 1..2 on a 1-line blank file must error (no phantom line 2): {:?}",
        result.content[0].text);
    assert!(result.content[0].text.contains("out of range"),
        "error should be the canonical out-of-range diagnostic, got: {}",
        result.content[0].text);
}

#[test]
fn test_blank_line_only_file_crlf_treated_as_one_line() {
    // Same shape as the LF case, but for CRLF — the contract is line-count
    // semantics, not line-ending preservation.
    let (tmp, filename, _) = create_temp_file("\r\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 2, "content": "x" }
        ]
    }));
    assert!(result.is_error,
        "REPLACE on phantom line 2 of a CRLF blank-line-only file must error: {:?}",
        result.content[0].text);
}

#[test]
fn test_blank_line_only_file_round_trip_line_counts_agree() {
    // expectedLineCount and newLineCount must agree with Mode A semantics for
    // blank-line-only files — the whole point of the line-count drift fix.
    let (tmp, filename, _) = create_temp_file("\n");
    let ctx = make_ctx(tmp.path());

    // expectedLineCount=1 + REPLACE 1..1 → succeeds (1 is the only addressable line).
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "expectedLineCount": 1,
        "operations": [
            { "startLine": 1, "endLine": 1, "content": "" }
        ]
    }));
    assert!(!result.is_error,
        "expectedLineCount=1 + REPLACE 1..1 on blank-line-only file must succeed: {}",
        result.content[0].text);
}

#[test]
fn test_single_line_file() {
    let (tmp, filename, path) = create_temp_file("only line");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 1, "endLine": 1, "content": "replaced line" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "replaced line");
}

#[test]
fn test_missing_path_error() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "edits": [{ "search": "x", "replace": "y" }]
    }));

    assert!(result.is_error, "Missing path should fail");
    let text = &result.content[0].text;
    assert!(text.contains("path"), "Error should mention 'path'");
}

#[test]
fn test_mode_b_occurrence_out_of_range() {
    let (tmp, filename, _) = create_temp_file("foo bar foo\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "foo", "replace": "qux", "occurrence": 5 }
        ]
    }));

    assert!(result.is_error, "Occurrence beyond count should fail");
}

#[test]
fn test_response_contains_stats() {
    let (tmp, filename, _) = create_temp_file("line1\nline2\nline3\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 2, "content": "X\nY" }
        ]
    }));

    assert!(!result.is_error);
    let text = &result.content[0].text;
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(parsed["applied"], 1);
    assert!(parsed["newLineCount"].as_u64().unwrap() > 0);
    assert!(parsed["diff"].as_str().is_some());
}

#[test]
fn test_absolute_path_works() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("abs_test.txt");
    std::fs::write(&path, "hello\n").unwrap();

    // Use a different server_dir to confirm absolute path bypasses it
    let ctx = make_ctx(std::path::Path::new("."));

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [
            { "search": "hello", "replace": "world" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "world\n");
}

#[test]
fn test_directory_path_error() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": tmp.path().to_string_lossy(),
        "edits": [
            { "search": "x", "replace": "y" }
        ]
    }));

    assert!(result.is_error, "Directory path should fail");
    let text = &result.content[0].text;
    assert!(text.contains("directory"), "Error should mention directory");
}

#[test]
fn test_mode_a_multiline_content_replace() {
    let (tmp, filename, path) = create_temp_file("a\nb\nc\nd\ne\n");
    let ctx = make_ctx(tmp.path());

    // Replace single line with multiple lines
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 2, "content": "x\ny\nz" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.split('\n').collect();
    assert_eq!(lines[0], "a");
    assert_eq!(lines[1], "x");
    assert_eq!(lines[2], "y");
    assert_eq!(lines[3], "z");
    assert_eq!(lines[4], "c");
}

#[test]
fn test_mode_b_multiple_edits_sequential() {
    let (tmp, filename, path) = create_temp_file("int x = 10;\nint y = 20;\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "10", "replace": "100" },
            { "search": "20", "replace": "200" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "int x = 100;\nint y = 200;\n");
}
// ─── Additional edge-case tests ──────────────────────────────────────

#[test]
fn test_mode_b_regex_capture_groups() {
    let (tmp, filename, path) = create_temp_file("func getData() {}\nfunc setData() {}\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": r"func (\w+)\(\)", "replace": "fn $1()" }
        ],
        "regex": true
    }));

    assert!(!result.is_error, "Regex capture groups should work: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("fn getData()"), "Capture group $1 should be substituted");
    assert!(content.contains("fn setData()"), "Second match should also be substituted");
    assert!(!content.contains("func"), "Original 'func' should be replaced");
}

#[test]
fn test_mode_a_insert_at_end_of_file() {
    let (tmp, filename, path) = create_temp_file("line1\nline2\n");
    let ctx = make_ctx(tmp.path());

    // For "line1\nline2\n", `count_lines` returns 2 (the trailing `\n` is a
    // terminator, not a line — same convention as `xray_definitions` /
    // `xray_grep` and the response's `originalLineCount` / `newLineCount`).
    // INSERT at end of file = `startLine: count_lines + 1`, `endLine: count_lines`
    // → here startLine=3, endLine=2.
    //
    // Previously this test passed `startLine: 4, endLine: 3` because Mode A
    // counted `split('\n')` elements directly (the trailing-newline sentinel
    // inflated the count by one). That phantom slot has been removed so Mode A
    // line numbers agree with every other surface; see the carve-out comment in
    // `apply_line_operations` for details.
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 3, "endLine": 2, "content": "appended" }
        ]
    }));

    assert!(!result.is_error, "Insert at end should work: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("appended"), "Content should be appended");
}

#[test]
fn test_mode_a_replace_last_line() {
    let (tmp, filename, path) = create_temp_file("first\nsecond\nthird");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 3, "endLine": 3, "content": "LAST" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "first\nsecond\nLAST");
}

#[test]
fn test_mode_b_no_changes_when_same_text() {
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "hello", "replace": "hello" }
        ]
    }));

    assert!(!result.is_error);
    let text = &result.content[0].text;
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(parsed["diff"], "(no changes)", "Same text should produce no diff");
}

#[test]
fn test_byte_identical_edit_rejects_concurrent_modification() {
    let (tmp, filename, path) = create_temp_file("same\n");
    let ctx = make_ctx(tmp.path());
    let path_for_hook = path.clone();
    let _hook_guard = set_before_write_validation_hook(move || {
        std::fs::write(path_for_hook, b"outside\n").unwrap();
    });

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "same", "replace": "same" }]
    }));

    assert!(result.is_error, "concurrent no-op edit must fail");
    assert!(result.content[0].text.contains("Concurrent modification"));
    assert_eq!(std::fs::read(&path).unwrap(), b"outside\n");
    let leaked_staging_files: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".xray_tmp") || name.contains(".xray_backup"))
        .collect();
    assert!(leaked_staging_files.is_empty(), "staging artifacts leaked: {leaked_staging_files:?}");
}

#[cfg(windows)]
#[test]
fn test_byte_identical_edit_preserves_windows_identity_and_skips_reindex() {
    let (tmp, filename, path) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());
    let metadata_before = std::fs::metadata(&path).unwrap();
    let created_before = metadata_before.created().unwrap();
    let modified_before = metadata_before.modified().unwrap();
    let attributes_before = get_windows_file_attributes(&path).unwrap();
    let (_, identity_before) = windows_file_identity(&std::fs::File::open(&path).unwrap()).unwrap();

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "hello", "replace": "hello" }]
    }));

    assert!(!result.is_error, "no-op edit should succeed: {}", result.content[0].text);
    let metadata_after = std::fs::metadata(&path).unwrap();
    let (_, identity_after) = windows_file_identity(&std::fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(identity_after, identity_before, "byte-identical edit replaced the file");
    assert_eq!(metadata_after.created().unwrap(), created_before);
    assert_eq!(metadata_after.modified().unwrap(), modified_before);
    assert_eq!(get_windows_file_attributes(&path).unwrap(), attributes_before);
    assert_eq!(std::fs::read(&path).unwrap(), b"hello world\n");

    let parsed: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(parsed["applied"], 1);
    assert_eq!(parsed["editResults"][0]["matchCount"], 1);
    assert_eq!(parsed["sourceHash"], parsed["resultHash"]);
    assert_eq!(parsed["writeStatus"], "unchanged");
    assert_eq!(parsed["reindexStatus"], "skipped");
    assert_eq!(parsed["reindexSkipReason"], "contentUnchanged");
    assert_eq!(parsed["contentIndexUpdated"], false);
    assert_eq!(parsed["defIndexUpdated"], false);
    assert_eq!(parsed["fileListInvalidated"], false);
}

#[test]
fn test_empty_content_still_creates_a_missing_file() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("empty.txt");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "empty.txt",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "" }]
    }));

    assert!(!result.is_error, "empty file creation failed: {}", result.content[0].text);
    assert!(path.is_file());
    assert_eq!(std::fs::read(&path).unwrap(), b"");
    let parsed: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(parsed["writeStatus"], "committed");
    assert_eq!(parsed["fileCreated"], true);
}

#[test]
fn test_byte_identical_mode_a_preserves_exact_line_endings() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    for (name, bytes) in [
        ("same-lf.txt", b"alpha\n".as_slice()),
        ("same-crlf.txt", b"alpha\r\n".as_slice()),
        ("same-no-final-newline.txt", b"alpha".as_slice()),
    ] {
        let path = tmp.path().join(name);
        std::fs::write(&path, bytes).unwrap();

        let result = handle_xray_edit(&ctx, &json!({
            "path": name,
            "operations": [{ "startLine": 1, "endLine": 1, "content": "alpha" }]
        }));

        assert!(!result.is_error, "Mode A no-op failed for {name}: {}", result.content[0].text);
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "bytes changed for {name}");
        let parsed: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(parsed["writeStatus"], "unchanged", "unexpected status for {name}");
        assert_eq!(parsed["reindexSkipReason"], "contentUnchanged");
    }
}

#[test]
fn test_multi_file_byte_identical_edit_rejects_concurrent_modification() {
    let tmp = tempfile::tempdir().unwrap();
    let first_path = tmp.path().join("first.txt");
    let second_path = tmp.path().join("second.txt");
    std::fs::write(&first_path, b"same\n").unwrap();
    std::fs::write(&second_path, b"same\n").unwrap();
    let second_path_for_hook = second_path.clone();
    let _hook_guard = set_before_write_validation_hook(move || {
        std::fs::write(second_path_for_hook, b"outside\n").unwrap();
    });
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["first.txt", "second.txt"],
        "edits": [{ "search": "same", "replace": "same" }]
    }));

    assert!(result.is_error, "concurrent no-op batch must fail");
    assert!(result.content[0].text.contains("Concurrent modification"));
    assert_eq!(std::fs::read(&first_path).unwrap(), b"same\n");
    assert_eq!(std::fs::read(&second_path).unwrap(), b"outside\n");
    let leaked_staging_files: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".xray_tmp") || name.contains(".xray_backup"))
        .collect();
    assert!(leaked_staging_files.is_empty(), "staging artifacts leaked: {leaked_staging_files:?}");
}

#[test]
fn test_multi_file_all_unchanged_skips_batch_reindex() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("first.txt"), b"same\n").unwrap();
    std::fs::write(tmp.path().join("second.txt"), b"same\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["first.txt", "second.txt"],
        "edits": [{ "search": "same", "replace": "same" }]
    }));

    assert!(!result.is_error, "all-no-op batch failed: {}", result.content[0].text);
    let parsed: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(parsed["summary"].get("reindexElapsedMs").is_none());
    for file_result in parsed["results"].as_array().unwrap() {
        assert_eq!(file_result["writeStatus"], "unchanged");
        assert_eq!(file_result["reindexStatus"], "skipped");
        assert_eq!(file_result["reindexSkipReason"], "contentUnchanged");
    }
    assert_eq!(std::fs::read(tmp.path().join("first.txt")).unwrap(), b"same\n");
    assert_eq!(std::fs::read(tmp.path().join("second.txt")).unwrap(), b"same\n");
}

#[cfg(windows)]
#[test]
fn test_multi_file_edit_stages_only_changed_files() {
    let tmp = tempfile::tempdir().unwrap();
    let unchanged_path = tmp.path().join("unchanged.txt");
    let changed_path = tmp.path().join("changed.txt");
    std::fs::write(&unchanged_path, b"hello\n").unwrap();
    std::fs::write(&changed_path, b"world\n").unwrap();
    let unchanged_metadata = std::fs::metadata(&unchanged_path).unwrap();
    let unchanged_created = unchanged_metadata.created().unwrap();
    let unchanged_modified = unchanged_metadata.modified().unwrap();
    let (_, unchanged_identity) =
        windows_file_identity(&std::fs::File::open(&unchanged_path).unwrap()).unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["unchanged.txt", "changed.txt"],
        "edits": [
            { "search": "hello", "replace": "hello", "skipIfNotFound": true },
            { "search": "world", "replace": "changed", "skipIfNotFound": true }
        ]
    }));

    assert!(!result.is_error, "mixed batch failed: {}", result.content[0].text);
    let (_, unchanged_identity_after) =
        windows_file_identity(&std::fs::File::open(&unchanged_path).unwrap()).unwrap();
    let unchanged_metadata_after = std::fs::metadata(&unchanged_path).unwrap();
    assert_eq!(unchanged_identity_after, unchanged_identity);
    assert_eq!(unchanged_metadata_after.created().unwrap(), unchanged_created);
    assert_eq!(unchanged_metadata_after.modified().unwrap(), unchanged_modified);
    assert_eq!(std::fs::read(&unchanged_path).unwrap(), b"hello\n");
    assert_eq!(std::fs::read(&changed_path).unwrap(), b"changed\n");

    let parsed: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(parsed["results"][0]["writeStatus"], "unchanged");
    assert_eq!(parsed["results"][0]["reindexStatus"], "skipped");
    assert_eq!(parsed["results"][0]["reindexSkipReason"], "contentUnchanged");
    assert_eq!(parsed["results"][0]["contentIndexUpdated"], false);
    assert_eq!(parsed["results"][0]["defIndexUpdated"], false);
    assert_eq!(parsed["results"][0]["fileListInvalidated"], false);
    assert_eq!(parsed["results"][1]["writeStatus"], "committed");

    let leaked_staging_files: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".xray_tmp") || name.contains(".xray_backup"))
        .collect();
    assert!(leaked_staging_files.is_empty(), "staging artifacts leaked: {leaked_staging_files:?}");
}

#[test]
fn test_mode_b_multiline_search_replace() {
    let (tmp, filename, path) = create_temp_file("start\nold_line1\nold_line2\nend\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "old_line1\nold_line2", "replace": "new_block" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("new_block"), "Multi-line search should be replaced");
    assert!(!content.contains("old_line1"), "Old content should be gone");
    assert!(content.contains("start\n"), "Content before should be preserved");
    assert!(content.contains("end\n"), "Content after should be preserved");
}

#[test]
fn test_large_file_smoke() {
    let mut content = String::new();
    for i in 1..=200 {
        content.push_str(&format!("line {}\n", i));
    }
    let (tmp, filename, path) = create_temp_file(&content);
    let ctx = make_ctx(tmp.path());

    // Replace line 100 and line 150 (bottom-up)
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 100, "endLine": 100, "content": "REPLACED_100" },
            { "startLine": 150, "endLine": 150, "content": "REPLACED_150" }
        ]
    }));

    assert!(!result.is_error);
    let result_content = std::fs::read_to_string(&path).unwrap();
    assert!(result_content.contains("REPLACED_100"), "Line 100 should be replaced");
    assert!(result_content.contains("REPLACED_150"), "Line 150 should be replaced");
    assert!(result_content.contains("line 99\n"), "Line 99 should be preserved");
    assert!(result_content.contains("line 101\n"), "Line 101 should be preserved");
}

#[test]
fn test_mode_a_expected_line_count_match() {
    let (tmp, filename, path) = create_temp_file("a\nb\nc\n");
    let ctx = make_ctx(tmp.path());

    // "a\nb\nc\n" has 3 contentful lines (trailing '\n' is a terminator,
    // not an extra empty line) — same convention as `xray_definitions` /
    // `xray_grep` line numbers, which is what LLMs actually see.
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 2, "content": "B" }
        ],
        "expectedLineCount": 3
    }));

    assert!(!result.is_error, "Correct expectedLineCount should pass");
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("B"), "Edit should be applied");
}

/// Regression: `expectedLineCount` must abort Mode B (text-match) edits too.
/// Previously the safety check lived inside the Mode A arm only and the
/// parameter was silently ignored for Mode B (reported 2026-04-23).
#[test]
fn test_mode_b_expected_line_count_mismatch() {
    let (tmp, filename, path) = create_temp_file("foo\nbar\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "foo", "replace": "qux" }],
        "expectedLineCount": 99999,
    }));

    assert!(result.is_error, "Mode B should honor expectedLineCount");
    let text = &result.content[0].text;
    assert!(
        text.contains("Expected 99999 lines"),
        "Error should mention expected count, got: {}",
        text
    );
    // File must not have been mutated.
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "foo\nbar\n", "File must be untouched on mismatch");
}

#[test]
fn test_mode_b_expected_line_count_match() {
    let (tmp, filename, path) = create_temp_file("foo\nbar\n");
    let ctx = make_ctx(tmp.path());

    // 2 contentful lines (human/editor count, matches xray_definitions).
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "foo", "replace": "qux" }],
        "expectedLineCount": 2,
    }));

    assert!(
        !result.is_error,
        "Correct expectedLineCount should pass, got: {:?}",
        result
    );
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("qux"), "Edit should be applied");
}

/// Pin down the line-counting convention: matches what editors and
/// `xray_definitions`/`xray_grep` report (1-based, trailing '\n' = terminator).
#[test]
fn test_expected_line_count_human_semantics() {
    let (tmp, filename, _) = create_temp_file("a\nb\nc\n");
    let ctx = make_ctx(tmp.path());

    // Off-by-one (counting the trailing newline as a separate line) must fail.
    let bad = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "a", "replace": "A" }],
        "expectedLineCount": 4,
        "dryRun": true,
    }));
    assert!(
        bad.is_error,
        "expectedLineCount=4 must NOT match a 3-line file ('a\\nb\\nc\\n')"
    );

    // Human count (3) must succeed.
    let ok = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "a", "replace": "A" }],
        "expectedLineCount": 3,
        "dryRun": true,
    }));
    assert!(
        !ok.is_error,
        "expectedLineCount=3 must match a 3-line file, got: {:?}",
        ok
    );
}

#[test]
fn test_mode_b_empty_search_error() {
    let (tmp, filename, _) = create_temp_file("hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "", "replace": "x" }
        ]
    }));

    assert!(result.is_error, "Empty search string should fail");
    let text = &result.content[0].text;
    assert!(text.contains("empty"), "Error should mention empty search");
}

// ═══════════════════════════════════════════════════════════════════════
// Multi-file tests (Phase 1)
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn test_multi_file_all_succeed() {
    let tmp = tempfile::tempdir().unwrap();
    let path1 = create_named_temp_file(tmp.path(), "file1.txt", "old text here\n");
    let path2 = create_named_temp_file(tmp.path(), "file2.txt", "old text there\n");
    let path3 = create_named_temp_file(tmp.path(), "file3.txt", "old text everywhere\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["file1.txt", "file2.txt", "file3.txt"],
        "edits": [
            { "search": "old", "replace": "new" }
        ]
    }));

    assert!(!result.is_error, "Multi-file edit should succeed: {:?}", result);

    // All files should be modified
    assert_eq!(std::fs::read_to_string(&path1).unwrap(), "new text here\n");
    assert_eq!(std::fs::read_to_string(&path2).unwrap(), "new text there\n");
    assert_eq!(std::fs::read_to_string(&path3).unwrap(), "new text everywhere\n");

    // Response should have results array and summary
    let text = &result.content[0].text;
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(parsed["summary"]["filesEdited"], 3);
    assert_eq!(parsed["summary"]["totalApplied"], 3);
    assert_eq!(parsed["results"].as_array().unwrap().len(), 3);
}

#[test]
fn test_multi_file_one_fails_aborts_all() {
    let tmp = tempfile::tempdir().unwrap();
    let path1 = create_named_temp_file(tmp.path(), "good1.txt", "old text\n");
    let _path2 = create_named_temp_file(tmp.path(), "good2.txt", "no match here\n");
    let ctx = make_ctx(tmp.path());

    // file2 doesn't contain "old" → edit fails → ALL files should be unchanged
    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["good1.txt", "good2.txt"],
        "edits": [
            { "search": "old", "replace": "new" }
        ]
    }));

    assert!(result.is_error, "Should fail when one file has no match");

    // CRITICAL: file1 should NOT be modified (transactional abort)
    assert_eq!(std::fs::read_to_string(&path1).unwrap(), "old text\n",
        "File1 should be unchanged after transactional abort");
}

#[test]
fn test_multi_file_dry_run() {
    let tmp = tempfile::tempdir().unwrap();
    let path1 = create_named_temp_file(tmp.path(), "dry1.txt", "hello world\n");
    let path2 = create_named_temp_file(tmp.path(), "dry2.txt", "hello there\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["dry1.txt", "dry2.txt"],
        "edits": [
            { "search": "hello", "replace": "goodbye" }
        ],
        "dryRun": true
    }));

    assert!(!result.is_error, "dryRun should succeed: {:?}", result);

    // Files should NOT be modified
    assert_eq!(std::fs::read_to_string(&path1).unwrap(), "hello world\n");
    assert_eq!(std::fs::read_to_string(&path2).unwrap(), "hello there\n");

    // Response should have dryRun = true and per-file source/result hashes.
    let text = &result.content[0].text;
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(parsed["summary"]["dryRun"], true);
    for file in parsed["results"].as_array().unwrap() {
        assert!(file["sourceHash"].as_str().unwrap().starts_with("sha256:"));
        assert!(file["resultHash"].as_str().unwrap().starts_with("sha256:"));
    }
}

#[test]
fn test_multi_file_max_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    // Create 21 paths (over the 20 limit)
    let paths: Vec<String> = (0..21).map(|i| format!("file{}.txt", i)).collect();

    let result = handle_xray_edit(&ctx, &json!({
        "paths": paths,
        "edits": [
            { "search": "x", "replace": "y" }
        ]
    }));

    assert!(result.is_error, "Should fail with >20 files");
    let text = &result.content[0].text;
    assert!(text.contains("maximum"), "Error should mention maximum");
}

#[test]
fn test_multi_file_mutual_exclusive_with_path() {
    let (tmp, filename, _) = create_temp_file("hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "paths": [filename],
        "edits": [
            { "search": "hello", "replace": "bye" }
        ]
    }));

    assert!(result.is_error, "path + paths should fail");
    let text = &result.content[0].text;
    assert!(text.contains("not both"), "Error should mention mutual exclusivity");
}

#[test]
fn test_multi_file_empty_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": [],
        "edits": [
            { "search": "x", "replace": "y" }
        ]
    }));

    assert!(result.is_error, "Empty paths array should fail");
    let text = &result.content[0].text;
    assert!(text.contains("empty"), "Error should mention empty");
}

#[test]
fn test_multi_file_file_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    create_named_temp_file(tmp.path(), "exists.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["exists.txt", "missing.txt"],
        "edits": [
            { "search": "hello", "replace": "bye" }
        ]
    }));

    assert!(result.is_error, "Missing file in paths should fail");
    let text = &result.content[0].text;
    assert!(text.contains("not found"), "Error should mention not found");
}

// ═══════════════════════════════════════════════════════════════════════
// Insert after/before tests (Phase 2)
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn test_insert_after_found() {
    let (tmp, filename, path) = create_temp_file("using System;\nusing System.IO;\n\nclass Foo {}\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "insertAfter": "using System.IO;",
                "content": "using System.Linq;"
            }
        ]
    }));

    assert!(!result.is_error, "Insert after should succeed: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.split('\n').collect();
    assert_eq!(lines[0], "using System;");
    assert_eq!(lines[1], "using System.IO;");
    assert_eq!(lines[2], "using System.Linq;");
    assert_eq!(lines[3], "");
    assert_eq!(lines[4], "class Foo {}");
}

#[test]
fn test_insert_before_found() {
    let (tmp, filename, path) = create_temp_file("line1\nline2\nline3\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "insertBefore": "line2",
                "content": "inserted_before"
            }
        ]
    }));

    assert!(!result.is_error, "Insert before should succeed: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.split('\n').collect();
    assert_eq!(lines[0], "line1");
    assert_eq!(lines[1], "inserted_before");
    assert_eq!(lines[2], "line2");
    assert_eq!(lines[3], "line3");
}

#[test]
fn test_insert_after_not_found() {
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "insertAfter": "nonexistent anchor",
                "content": "new line"
            }
        ]
    }));

    assert!(result.is_error, "Insert after non-existent anchor should fail");
    let text = &result.content[0].text;
    assert!(text.contains("not found"), "Error should mention not found");
}

#[test]
fn test_insert_after_specific_occurrence() {
    let (tmp, filename, path) = create_temp_file("marker\nother\nmarker\nend\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "insertAfter": "marker",
                "content": "INSERTED",
                "occurrence": 2
            }
        ]
    }));

    assert!(!result.is_error, "Insert after 2nd occurrence should succeed: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.split('\n').collect();
    // First "marker" should NOT have insertion after it
    assert_eq!(lines[0], "marker");
    assert_eq!(lines[1], "other");
    // Second "marker" should have insertion after it
    assert_eq!(lines[2], "marker");
    assert_eq!(lines[3], "INSERTED");
    assert_eq!(lines[4], "end");
}

#[test]
fn test_insert_after_with_search_replace_error() {
    let (tmp, filename, _) = create_temp_file("hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "hello",
                "replace": "bye",
                "insertAfter": "hello",
                "content": "new"
            }
        ]
    }));

    assert!(result.is_error, "search/replace + insertAfter should fail");
    let text = &result.content[0].text;
    assert!(text.contains("mutually exclusive"), "Error should mention mutual exclusivity");
}

#[test]
fn test_insert_after_missing_content_error() {
    let (tmp, filename, _) = create_temp_file("hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "insertAfter": "hello"
            }
        ]
    }));

    assert!(result.is_error, "insertAfter without content should fail");
    let text = &result.content[0].text;
    assert!(text.contains("content"), "Error should mention missing content");
}

#[test]
fn test_insert_before_and_after_error() {
    let (tmp, filename, _) = create_temp_file("hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "insertBefore": "hello",
                "insertAfter": "hello",
                "content": "new"
            }
        ]
    }));

    assert!(result.is_error, "insertBefore + insertAfter should fail");
    let text = &result.content[0].text;
    assert!(text.contains("mutually exclusive"), "Error should mention mutual exclusivity");
}

#[test]
fn test_insert_after_at_last_line() {
    let (tmp, filename, path) = create_temp_file("first\nlast");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "insertAfter": "last",
                "content": "appended"
            }
        ]
    }));

    assert!(!result.is_error, "Insert after last line should succeed: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("last\nappended"), "Content should be appended after last line");
}

#[test]
fn test_insert_before_at_first_line() {
    let (tmp, filename, path) = create_temp_file("first line\nsecond line\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "insertBefore": "first line",
                "content": "header"
            }
        ]
    }));

    assert!(!result.is_error, "Insert before first line should succeed: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.split('\n').collect();
    assert_eq!(lines[0], "header");
    assert_eq!(lines[1], "first line");
    assert_eq!(lines[2], "second line");
}

// ═══════════════════════════════════════════════════════════════════════
// expectedContext tests (Phase 3)
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn test_expected_context_match() {
    let (tmp, filename, path) = create_temp_file("var semaphore = new SemaphoreSlim(10);\nDoWork();\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "SemaphoreSlim(10)",
                "replace": "SemaphoreSlim(30)",
                "expectedContext": "var semaphore = new"
            }
        ]
    }));

    assert!(!result.is_error, "expectedContext match should succeed: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("SemaphoreSlim(30)"), "Edit should be applied");
}

#[test]
fn test_expected_context_mismatch() {
    let (tmp, filename, _) = create_temp_file("var semaphore = new SemaphoreSlim(10);\nDoWork();\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "SemaphoreSlim(10)",
                "replace": "SemaphoreSlim(30)",
                "expectedContext": "this context does not exist"
            }
        ]
    }));

    assert!(result.is_error, "expectedContext mismatch should fail");
    let text = &result.content[0].text;
    assert!(text.contains("Expected context"), "Error should mention expected context");
}

#[test]
fn test_expected_context_optional() {
    let (tmp, filename, path) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    // No expectedContext → should work as before
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "hello",
                "replace": "goodbye"
            }
        ]
    }));

    assert!(!result.is_error, "Without expectedContext should work normally");
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "goodbye world\n");
}

// ─── expectedContext + occurrence: validate the *targeted* match ─────────

#[test]
fn test_expected_context_validates_targeted_occurrence_not_first() {
    // Pre-fix: `check_expected_context` was always called against
    // `positions[0]` (the FIRST match), even when `occurrence: 2` explicitly
    // targeted the second match. A caller passing context that disambiguates
    // the second occurrence from the first would see the gate fail on the
    // first match's surroundings and never reach their intended replacement.
    //
    // The window is ±5 lines so the two `Foo` matches must be more than 5
    // lines apart for the disambiguation to be observable.
    let body = "// alpha section\nFoo\nL1\nL2\nL3\nL4\nL5\nL6\nL7\nL8\n// beta section\nFoo\n";
    let (tmp, filename, path) = create_temp_file(body);
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "Foo",
                "replace": "Bar",
                "occurrence": 2,
                "expectedContext": "// beta section"
            }
        ]
    }));

    assert!(
        !result.is_error,
        "expectedContext on the targeted (2nd) occurrence must succeed, got: {}",
        result.content[0].text
    );
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(
        content.contains("// alpha section\nFoo\n"),
        "First `Foo` must remain untouched, got: {:?}", content
    );
    assert!(
        content.contains("// beta section\nBar\n"),
        "Second `Foo` (matching the beta-section context) must be replaced, got: {:?}", content
    );
}

#[test]
fn test_expected_context_rejects_targeted_occurrence_with_wrong_context() {
    // Symmetric guard: if the user targets `occurrence: 2` but supplies the
    // FIRST match's context, the gate must reject — pre-fix this would have
    // PASSED (because the gate only ever looked at the first match), then
    // silently replaced the second match against the wrong-context contract.
    //
    // Spacing matches the test above: >5 lines between matches so each
    // context is OUTSIDE the other's ±5-line window.
    let body = "// alpha section\nFoo\nL1\nL2\nL3\nL4\nL5\nL6\nL7\nL8\n// beta section\nFoo\n";
    let (tmp, filename, path) = create_temp_file(body);
    let ctx = make_ctx(tmp.path());

    let original = std::fs::read_to_string(&path).unwrap();

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "Foo",
                "replace": "Bar",
                "occurrence": 2,
                // Context belongs to the FIRST match — must NOT validate the 2nd.
                "expectedContext": "// alpha section"
            }
        ]
    }));

    assert!(
        result.is_error,
        "expectedContext targeting 2nd occurrence with 1st-match context must fail, got success: {}",
        result.content[0].text
    );
    let after = std::fs::read_to_string(&path).unwrap();
    assert_eq!(after, original, "File must not be modified when context check rejects");
}

#[test]
fn test_expected_context_occurrence_zero_replace_all_uses_first_match_context() {
    // Back-compat guard: `occurrence: 0` (replace-all, the default) preserves
    // the historical behaviour of validating against the first match's
    // context. The gate's contract for replace-all is "the user-supplied
    // context must surround at least one of the matches we're about to
    // touch", and matching against the first preserves both the historical
    // error message and the all-or-nothing semantics.
    let (tmp, filename, path) = create_temp_file(
        "// alpha section\nFoo\n// beta section\nFoo\n",
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "Foo",
                "replace": "Bar",
                // occurrence: 0 (default) — replace-all
                "expectedContext": "// alpha section"
            }
        ]
    }));

    assert!(
        !result.is_error,
        "Replace-all with first-match context must succeed: {}",
        result.content[0].text
    );
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        content, "// alpha section\nBar\n// beta section\nBar\n",
        "Replace-all replaces both matches"
    );
}

/// Regression for `user-stories/xray-edit-expected-context-masks-occurrence-out-of-range.md`.
/// When `occurrence > count`, the canonical "Occurrence N requested but text
/// … found only M time(s)" diagnostic must fire BEFORE `expectedContext`
/// validation — otherwise an out-of-range request whose `expectedContext`
/// happens to mismatch the first match surfaces "Expected context …" and
/// hides the more fundamental "you targeted a non-existent occurrence" error.
#[test]
fn test_occurrence_out_of_range_reported_before_expected_context_mismatch() {
    let body = "// alpha section\nFoo\nL1\nL2\nL3\nL4\nL5\nL6\nL7\nL8\n// beta section\nFoo\n";
    let (tmp, filename, path) = create_temp_file(body);
    let ctx = make_ctx(tmp.path());

    let original = std::fs::read_to_string(&path).unwrap();

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "Foo",
                "replace": "Bar",
                "occurrence": 99,
                // Wrong context for first match — pre-fix this would surface
                // "Expected context not found" and hide the canonical
                // "found only 2 time(s)" error.
                "expectedContext": "context that does not exist anywhere"
            }
        ]
    }));

    assert!(result.is_error, "occurrence 99 against 2 matches must error");
    let text = &result.content[0].text;
    assert!(
        text.contains("Occurrence 99 requested") && text.contains("found only 2 time(s)"),
        "must surface the canonical occurrence-out-of-range diagnostic, NOT \
         `Expected context …` (which would mask it). Got: {text}"
    );
    assert!(
        !text.contains("Expected context"),
        "expectedContext mismatch must not leak through when occurrence is out of range; got: {text}"
    );
    let after = std::fs::read_to_string(&path).unwrap();
    assert_eq!(after, original, "file must remain untouched on out-of-range error");
}

#[test]
fn test_expected_context_with_insert_after() {
    let (tmp, filename, path) = create_temp_file("using System;\nusing System.IO;\n\nclass Foo {}\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "insertAfter": "using System.IO;",
                "content": "using System.Linq;",
                "expectedContext": "using System;"
            }
        ]
    }));

    assert!(!result.is_error, "expectedContext with insertAfter should succeed: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("using System.Linq;"), "Insert should work with context check");
}

#[test]
fn test_expected_context_with_insert_after_mismatch() {
    let (tmp, filename, _) = create_temp_file("using System;\nusing System.IO;\n\nclass Foo {}\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "insertAfter": "using System.IO;",
                "content": "using System.Linq;",
                "expectedContext": "wrong context text"
            }
        ]
    }));

    assert!(result.is_error, "expectedContext mismatch with insertAfter should fail");
}


// ═══════════════════════════════════════════════════════════════════════
// skipIfNotFound tests
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn test_skip_if_not_found_single_file() {
    let (tmp, filename, path) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    // Text not found, but skipIfNotFound=true → should succeed without changing file
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "nonexistent", "replace": "x", "skipIfNotFound": true }
        ]
    }));

    assert!(!result.is_error, "skipIfNotFound should not error: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "hello world\n", "File should be unchanged");
}

#[test]
fn test_skip_if_not_found_false_still_errors() {
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    // skipIfNotFound=false (default) → should error
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "nonexistent", "replace": "x", "skipIfNotFound": false }
        ]
    }));

    assert!(result.is_error, "skipIfNotFound=false should error");
}

#[test]
fn test_skip_if_not_found_default_is_false() {
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    // No skipIfNotFound → default is false → should error
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "nonexistent", "replace": "x" }
        ]
    }));

    assert!(result.is_error, "Default (no skipIfNotFound) should error");
}

#[test]
fn test_skip_if_not_found_multi_file_partial_match() {
    let tmp = tempfile::tempdir().unwrap();
    let path1 = create_named_temp_file(tmp.path(), "has_it.txt", "old text here\n");
    let path2 = create_named_temp_file(tmp.path(), "no_it.txt", "different content\n");
    let ctx = make_ctx(tmp.path());

    // file1 has "old", file2 doesn't → with skipIfNotFound=true, both should succeed
    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["has_it.txt", "no_it.txt"],
        "edits": [
            { "search": "old", "replace": "new", "skipIfNotFound": true }
        ]
    }));

    assert!(!result.is_error, "skipIfNotFound multi-file should succeed: {:?}", result);

    // file1 should be modified
    assert_eq!(std::fs::read_to_string(&path1).unwrap(), "new text here\n");
    // file2 should be unchanged
    assert_eq!(std::fs::read_to_string(&path2).unwrap(), "different content\n");
}

#[test]
fn test_skip_if_not_found_multi_file_without_flag_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let path1 = create_named_temp_file(tmp.path(), "has_it.txt", "old text here\n");
    let _path2 = create_named_temp_file(tmp.path(), "no_it.txt", "different content\n");
    let ctx = make_ctx(tmp.path());

    // file2 doesn't have "old" → without skipIfNotFound, should fail (transactional abort)
    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["has_it.txt", "no_it.txt"],
        "edits": [
            { "search": "old", "replace": "new" }
        ]
    }));

    assert!(result.is_error, "Without skipIfNotFound, multi-file should fail");
    // file1 should NOT be modified (transactional abort)
    assert_eq!(std::fs::read_to_string(&path1).unwrap(), "old text here\n");
}

#[test]
fn test_skip_if_not_found_insert_after_anchor_missing() {
    let (tmp, filename, path) = create_temp_file("line1\nline2\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "insertAfter": "nonexistent anchor", "content": "new line", "skipIfNotFound": true }
        ]
    }));

    assert!(!result.is_error, "skipIfNotFound with insertAfter should not error: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "line1\nline2\n", "File should be unchanged");
}

#[test]
fn test_skip_if_not_found_regex_pattern_missing() {
    let (tmp, filename, path) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "nonexistent\\d+", "replace": "x", "skipIfNotFound": true }
        ],
        "regex": true
    }));

    assert!(!result.is_error, "skipIfNotFound with regex should not error: {:?}", result);
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "hello world\n", "File should be unchanged");
}


#[test]
fn test_skip_if_not_found_response_contains_skipped_edits_field() {
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "nonexistent", "replace": "x", "skipIfNotFound": true }
        ]
    }));

    assert!(!result.is_error, "Should succeed: {:?}", result);
    let text = &result.content[0].text;
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(parsed["skippedEdits"], 1, "Response should contain skippedEdits: 1");
    assert_eq!(parsed["diff"], "(no changes)", "Diff should show no changes");
}

#[test]
fn test_skip_if_not_found_multi_file_response_shows_skipped_per_file() {
    let tmp = tempfile::tempdir().unwrap();
    let _path1 = create_named_temp_file(tmp.path(), "has_it.txt", "old text here\n");
    let _path2 = create_named_temp_file(tmp.path(), "no_it.txt", "different content\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["has_it.txt", "no_it.txt"],
        "edits": [
            { "search": "old", "replace": "new", "skipIfNotFound": true }
        ]
    }));

    assert!(!result.is_error, "Should succeed: {:?}", result);
    let text = &result.content[0].text;
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();

    // File that had the text → no skippedEdits field
    let results = parsed["results"].as_array().unwrap();
    let file1 = &results[0];
    assert!(file1.get("skippedEdits").is_none() || file1["skippedEdits"] == 0,
        "File with match should not have skippedEdits");

    // File that didn't have the text → skippedEdits: 1
    let file2 = &results[1];
    assert_eq!(file2["skippedEdits"], 1, "File without match should have skippedEdits: 1");
    assert_eq!(file2["diff"], "(no changes)", "Skipped file should show no changes");
}


// ═══════════════════════════════════════════════════════════════════════
// Nearest match hint tests
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn test_nearest_match_hint_different_quotes() {
    // File has «quotes» but search uses "quotes" — should show nearest match
    let (tmp, filename, _) = create_temp_file("line one\nДевять «израильтян» погибли\nline three\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "Девять \"израильтян\" погибли", "replace": "replaced" }
        ]
    }));

    assert!(result.is_error, "Should fail when text not found");
    let text = &result.content[0].text;
    assert!(text.contains("Nearest match"), "Error should contain nearest match hint");
    assert!(text.contains("line 2"), "Hint should show correct line number");
    assert!(text.contains("similarity"), "Hint should show similarity percentage");
}

#[test]
fn test_nearest_match_hint_partial_overlap() {
    let (tmp, filename, _) = create_temp_file("function processData() {\n    return data;\n}\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "function processdata() {", "replace": "fn processData() {" }
        ]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    // Should find the similar line (case difference)
    assert!(text.contains("Nearest match"), "Should show nearest match for near-miss");
}

#[test]
fn test_nearest_match_hint_no_good_match() {
    let (tmp, filename, _) = create_temp_file("abc\ndef\nghi\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "zzzzzzzzzzzzzzzzz completely different", "replace": "x" }
        ]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    // Similarity should be too low → no hint
    assert!(!text.contains("Nearest match"), "Should NOT show hint for very low similarity");
}

#[test]
fn test_nearest_match_hint_multiline_search() {
    let (tmp, filename, _) = create_temp_file("line1\nfunction oldName() {\n    return 42;\n}\nline5\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "function oldname() {\n    return 42;\n}", "replace": "replaced" }
        ]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    // Multi-line sliding window should find the matching block
    assert!(text.contains("Nearest match"), "Should find nearest match for multiline search");
    assert!(text.contains("line 2"), "Should identify the correct starting line");
}

#[test]
fn test_nearest_match_hint_anchor_not_found() {
    let (tmp, filename, _) = create_temp_file("using System;\nusing System.IO;\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "insertAfter": "using System.Io;", "content": "using System.Linq;" }
        ]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    // "System.Io" vs "System.IO" — should find nearest match
    assert!(text.contains("Nearest match"), "Anchor not found should show nearest match hint");
}

#[test]
fn test_nearest_match_hint_regex_not_found() {
    let (tmp, filename, _) = create_temp_file("int count = 10;\nmax = 20;\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "xyzzy\\d+", "replace": "0" }
        ],
        "regex": true
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    // regex "xyzzy\d+" won't match, but nearest_match_hint uses it as literal text
    // The hint may or may not fire depending on similarity, but the error should contain "Pattern not found"
    assert!(text.contains("Pattern not found"), "Should say pattern not found");
}

// ═══════════════════════════════════════════════════════════════════════
// find_nearest_match work-budget regression tests (bug #1, bug #2)
// 2026-05-03: docs/bug-reports/bug-report_xray-unbounded-work-hot-paths_2026-05-03.md
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn test_find_nearest_match_multiline_budget_caps_runtime_on_large_file() {
    // Bug #1 reproduction: a multi-thousand-line file with a multi-KB stale
    // multi-line `search` used to spend ~5 minutes inside Myers DP because
    // the only guard was `content.len() > NEAREST_MATCH_MAX_FILE_SIZE`.
    //
    // Setup is sized below the 500 KB file guard but well above the work-cell
    // budget: 200 KB / ~8000 lines (multi-line search ~50 lines × ~24 bytes).
    // Without the fix this test would not return within the timeout.
    let line = "fn foo() { /* lorem ipsum */ }\n"; // 32 bytes incl. newline
    let large = line.repeat(8_000); // ~256 KB across ~8000 lines
    let absent_search: String = std::iter::once("fn nonexistent_helper() {")
        .chain(std::iter::repeat_n("  call_some_function();", 49))
        .collect::<Vec<_>>()
        .join("\n"); // 50-line search, ~1.2 KB

    let (tmp, filename, _) = create_temp_file(&large);
    let ctx = make_ctx(tmp.path());

    let start = std::time::Instant::now();
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": absent_search, "replace": "x" }
        ]
    }));
    let elapsed = start.elapsed();

    assert!(result.is_error, "absent search must produce an error");
    // SLA is generous to absorb Windows-debug parallel-test contention.
    // Solo runs are ~200–400 ms; the full --no-fail-fast suite (~2 500 tests
    // running in parallel under the Win debug allocator) inflates per-call
    // wall-clock by ~5×. Production / release wall-clock is sub-second per
    // docs/bug-reports/bug-report_xray-unbounded-work-hot-paths_2026-05-03.md.
    // Pre-fix this would have been ~5 minutes.
    assert!(
        elapsed < std::time::Duration::from_secs(15),
        "find_nearest_match must respect the work budget; took {:?}",
        elapsed
    );
    let text = &result.content[0].text;
    // No spurious hint should fire when the budget is exhausted before any
    // candidate crosses NEAREST_MATCH_MIN_SIMILARITY (0.40).
    assert!(
        !text.contains("Nearest match"),
        "unrelated stale block must not surface a near-match hint, got: {text}"
    );
}

#[test]
fn test_find_nearest_match_singleline_budget_caps_runtime_on_giant_line() {
    // Bug #2: single-line branch is the same DP shape — one window can already
    // exceed the budget if the file is one giant minified line.
    //
    // 100 KB single-line file (one line, no newlines) × 1 KB single-line
    // search with high byte-bag overlap (so prefilter does NOT short-circuit)
    // would have cost ~10^8 Myers cells without the budget.
    let giant_line = "x".repeat(100_000); // 100 KB single line, no \n
    let absent_search = "x".repeat(1024); // single-line, 1 KB

    let (tmp, filename, _) = create_temp_file(&giant_line);
    let ctx = make_ctx(tmp.path());

    let start = std::time::Instant::now();
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": absent_search, "replace": "y" }
        ]
    }));
    let elapsed = start.elapsed();

    // Note: search "x".repeat(1024) IS literally a substring of the file, so
    // the edit may actually succeed — the test contract is the runtime
    // guarantee, not the success/failure branch. Both outcomes are valid.
    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "single-line find_nearest_match must respect the work budget; took {:?}",
        elapsed
    );
    let _ = result;
}

#[test]
fn test_find_nearest_match_singleline_unrelated_text_returns_quickly() {
    // Same shape as bug #2 but the search shares zero bytes with the file —
    // exercises the prefilter (intersection = 0 < prefilter_min) instead of
    // the budget. Runtime must still be bounded.
    let giant_line = "a".repeat(100_000);
    let absent_search = "z".repeat(1024);

    let (tmp, filename, _) = create_temp_file(&giant_line);
    let ctx = make_ctx(tmp.path());

    let start = std::time::Instant::now();
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": absent_search, "replace": "y" }
        ]
    }));
    let elapsed = start.elapsed();

    assert!(result.is_error, "absent search must produce an error");
    assert!(
        elapsed < std::time::Duration::from_secs(1),
        "prefilter must short-circuit zero-overlap searches; took {:?}",
        elapsed
    );
    let text = &result.content[0].text;
    // Prefilter discards every window before Myers — best stays at 0 → no hint.
    assert!(
        !text.contains("Nearest match"),
        "zero-overlap search must not surface a near-match hint, got: {text}"
    );
}

#[test]
fn test_find_nearest_match_prefilter_keeps_useful_hint_on_small_file() {
    // Sanity check that the prefilter does NOT drop a window that would have
    // produced a useful similarity hint on a realistic small file. Mirrors
    // existing test_nearest_match_hint_partial_overlap shape but locked in as
    // a regression for the prefilter change.
    let (tmp, filename, _) = create_temp_file(
        "function processData() {\n    return data;\n}\n"
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "function processdata() {", "replace": "fn processData() {" }
        ]
    }));

    assert!(result.is_error, "case-different search must fail");
    let text = &result.content[0].text;
    assert!(
        text.contains("Nearest match"),
        "prefilter must keep the case-typo near-match visible, got: {text}"
    );
}

#[test]
fn test_find_nearest_match_prefilter_keeps_short_window_in_long_search() {
    // Regression for code-review finding #2 (length-skewed prefilter).
    //
    // Pre-fix the prefilter required `intersection >= search_text.len() * 0.40`,
    // which silently dropped a short-but-fully-overlapping window inside a long
    // `search_text`: `similar::TextDiff::from_chars` would have rated it at
    // `2 * matches / (search_len + window_len)` = exactly the reporting floor.
    //
    // Construct a 100-char search and a small file whose only line is the
    // first 25 chars of search. Without the fix the hint is suppressed; with
    // the corrected length-aware threshold the hint is preserved.
    let needle: String = (b'a'..=b'z').cycle().take(100).map(char::from).collect();
    let short_match: String = needle.chars().take(25).collect();
    let file_body = format!("{}\nunrelated trailing line\n", short_match);

    let (tmp, filename, _) = create_temp_file(&file_body);
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": needle, "replace": "REPLACED" }
        ]
    }));

    assert!(result.is_error, "long search must fail (no full-length occurrence in file)");
    let text = &result.content[0].text;
    assert!(
        text.contains("Nearest match"),
        "length-aware prefilter must keep the short-but-overlapping near-match \
         visible (this exact case was suppressed by the pre-fix `search.len()`-only \
         threshold). Got: {text}"
    );
}

#[test]
fn test_find_nearest_match_prefilter_handles_non_ascii_search() {
    // Regression for code-review re-review finding (byte-vs-char unit mismatch).
    //
    // Pre-fix the per-pair prefilter used BYTE lengths in the formula but
    // compared against a byte-histogram intersection. For non-ASCII input the
    // two units diverge: a multi-byte char contributes 2–4 to byte length but
    // only 1 to char count. This caused valid hints to be silently dropped.
    //
    // Reviewer's exact counterexample: search = "aaaa" + 6 emojis → 10 chars,
    // 28 bytes. window/file-line = "aaaabbbbbb" → 10 chars, 10 bytes.
    // similar::TextDiff::from_chars ratio = 2*4 / (10+10) = 0.40, equal to
    // NEAREST_MATCH_MIN_SIMILARITY. The hint floor is `< 0.4` (strict), so
    // 0.40 must surface.
    //
    // The fixed formula uses chars().count() everywhere; the prefilter
    // threshold becomes ((10+10)*40)/200 = 4, intersection is 4 ('a' × 4),
    // so the candidate passes the prefilter and Myers fires.
    let needle: String = std::iter::once('a').cycle().take(4)
        .chain(std::iter::repeat_n('😀', 6))
        .collect();
    let file_body = "aaaabbbbbb\nunrelated trailing line\n";

    let (tmp, filename, _) = create_temp_file(file_body);
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": needle, "replace": "REPLACED" }
        ]
    }));

    assert!(result.is_error, "non-ASCII needle has no occurrence in ASCII file");
    let text = &result.content[0].text;
    assert!(
        text.contains("Nearest match"),
        "char-aware prefilter must keep the multi-byte/ASCII boundary case \
         visible (regression test for re-review finding on byte-vs-char \
         units). Got: {text}"
    );
}

// ═══════════════════════════════════════════════════════════════════════
// skippedDetails tests
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn test_skipped_details_contains_edit_info() {
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "nonexistent_text", "replace": "x", "skipIfNotFound": true }
        ]
    }));

    assert!(!result.is_error, "Should succeed: {:?}", result);
    let text = &result.content[0].text;
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();

    // skippedEdits count should be 1
    assert_eq!(parsed["skippedEdits"], 1);

    // skippedDetails should be an array with 1 entry
    let details = parsed["skippedDetails"].as_array()
        .expect("skippedDetails should be an array");
    assert_eq!(details.len(), 1);

    let detail = &details[0];
    assert_eq!(detail["editIndex"], 0, "editIndex should be 0");
    assert_eq!(detail["search"], "nonexistent_text", "search text should be preserved");
    assert_eq!(detail["reason"], "text not found", "reason should describe the issue");
}

#[test]
fn test_skipped_details_multiple_skips() {
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "missing_one", "replace": "x", "skipIfNotFound": true },
            { "search": "hello", "replace": "goodbye" },
            { "search": "missing_two", "replace": "y", "skipIfNotFound": true },
            { "insertAfter": "missing_anchor", "content": "new", "skipIfNotFound": true }
        ]
    }));

    assert!(!result.is_error, "Should succeed with skipped edits: {:?}", result);
    let text = &result.content[0].text;
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();

    // 3 edits skipped (indexes 0, 2, 3), 1 applied (index 1)
    assert_eq!(parsed["skippedEdits"], 3, "Should report 3 skipped edits");

    let details = parsed["skippedDetails"].as_array()
        .expect("skippedDetails should be an array");
    assert_eq!(details.len(), 3);

    // Check each skipped edit
    assert_eq!(details[0]["editIndex"], 0);
    assert_eq!(details[0]["search"], "missing_one");
    assert_eq!(details[0]["reason"], "text not found");

    assert_eq!(details[1]["editIndex"], 2);
    assert_eq!(details[1]["search"], "missing_two");
    assert_eq!(details[1]["reason"], "text not found");

    assert_eq!(details[2]["editIndex"], 3);
    assert_eq!(details[2]["search"], "missing_anchor");
    assert_eq!(details[2]["reason"], "anchor text not found");
}

#[test]
fn test_skipped_details_multi_file_per_file() {
    let tmp = tempfile::tempdir().unwrap();
    let _path1 = create_named_temp_file(tmp.path(), "has_it.txt", "old text here\n");
    let _path2 = create_named_temp_file(tmp.path(), "no_it.txt", "different content\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["has_it.txt", "no_it.txt"],
        "edits": [
            { "search": "old", "replace": "new", "skipIfNotFound": true }
        ]
    }));

    assert!(!result.is_error, "Should succeed: {:?}", result);
    let text = &result.content[0].text;
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();

    let results = parsed["results"].as_array().unwrap();

    // File1: text found, no skipped details
    let file1 = &results[0];
    assert!(file1.get("skippedDetails").is_none(),
        "File with match should not have skippedDetails");

    // File2: text not found, skipped details present
    let file2 = &results[1];
    assert_eq!(file2["skippedEdits"], 1);
    let details = file2["skippedDetails"].as_array().unwrap();
    assert_eq!(details.len(), 1);
    assert_eq!(details[0]["editIndex"], 0);
    assert_eq!(details[0]["search"], "old");
    assert_eq!(details[0]["reason"], "text not found");
}

#[test]
fn test_skipped_details_regex_skip() {
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "nonexistent\\d+", "replace": "x", "skipIfNotFound": true }
        ],
        "regex": true
    }));

    assert!(!result.is_error, "Should succeed: {:?}", result);
    let text = &result.content[0].text;
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();

    let details = parsed["skippedDetails"].as_array().unwrap();
    assert_eq!(details.len(), 1);
    assert_eq!(details[0]["reason"], "regex pattern not found");
}

// ═══════════════════════════════════════════════════════════════════════
// Sequential edit occurrence hint tests
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn test_sequential_edit_hint_when_previous_edit_reduces_occurrences() {
    let (tmp, filename, _) = create_temp_file("foo bar foo baz foo\n");
    let ctx = make_ctx(tmp.path());

    // First edit replaces first "foo" with "qux", leaving 2 "foo"s.
    // Second edit requests occurrence=3 of "foo" — only 2 remain.
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "foo", "replace": "qux", "occurrence": 1 },
            { "search": "foo", "replace": "qux", "occurrence": 3 }
        ]
    }));

    assert!(result.is_error, "Should fail when occurrence exceeds count after prior edits");
    let text = &result.content[0].text;
    assert!(text.contains("sequentially"),
        "Error should mention sequential application when edit_index > 0. Got: {}", text);
}

#[test]
fn test_no_sequential_hint_for_first_edit() {
    let (tmp, filename, _) = create_temp_file("foo bar\n");
    let ctx = make_ctx(tmp.path());

    // First edit (index 0) requests occurrence=5 but only 1 exists.
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "foo", "replace": "qux", "occurrence": 5 }
        ]
    }));

    assert!(result.is_error, "Should fail when occurrence exceeds count");
    let text = &result.content[0].text;
    assert!(!text.contains("sequentially"),
        "Error should NOT mention sequential when edit_index == 0. Got: {}", text);
}


// ─── Part A: CRLF normalization in search text ──────────────────────

#[test]
fn test_crlf_in_search_text_is_normalized() {
    // File has LF line endings (normalized by read_and_validate_file)
    let (tmp, filename, _) = create_temp_file("line one\nline two\nline three\n");
    let ctx = make_ctx(tmp.path());

    // Search text uses CRLF — should still match after normalization
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "line one\r\nline two", "replace": "LINE ONE\nLINE TWO" }
        ]
    }));

    assert!(!result.is_error, "CRLF in search text should be normalized to match LF file. Error: {:?}",
        result.content.first().map(|c| &c.text));
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("LINE ONE\nLINE TWO"), "Replacement should have been applied");
}

#[test]
fn test_crlf_in_anchor_text_is_normalized() {
    let (tmp, filename, _) = create_temp_file("using System;\nusing System.IO;\n");
    let ctx = make_ctx(tmp.path());

    // Anchor uses CRLF — should still match
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "insertAfter": "using System;\r\n", "content": "using System.Linq;" }
        ]
    }));

    // Note: the anchor "using System;\r\n" after CRLF normalization becomes "using System;\n"
    // which should find "using System;\n" in the file content
    assert!(!result.is_error, "CRLF in anchor should be normalized. Error: {:?}",
        result.content.first().map(|c| &c.text));
}

#[test]
fn test_crlf_in_replace_text_is_normalized() {
    let (tmp, filename, _) = create_temp_file("old text\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "old text", "replace": "new\r\ntext" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    // Replace text CRLF should be normalized to LF
    assert!(content.contains("new\ntext"), "Replace CRLF should be normalized to LF");
}

// ─── Part B (REMOVED): trailing-WS auto-retry was a silent fallback ────
//
// PR #1 removed Step 2 (strip trailing whitespace) from `find_with_retry`.
// Trailing-WS drift now surfaces as `Text not found` with a categorised
// `Nearest match` hint instead of being silently fixed. Tests below are
// inverted accordingly. The `..._no_warning` and `..._both_sides_no_retry_needed`
// tests still pass unchanged because they exercise the exact-match path.

#[test]
fn test_no_silent_match_trailing_whitespace_in_search() {
    // Was test_trailing_whitespace_in_search_auto_retry — inverted.
    let (tmp, filename, _) = create_temp_file("function hello() {\n    return 42;\n}\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "function hello() {  \n    return 42;  \n}", "replace": "function hello() {\n    return 43;\n}" }
        ]
    }));

    assert!(result.is_error, "Trailing-WS drift must NOT silently match");
    let text = &result.content[0].text;
    assert!(text.contains("Text not found"), "Got: {}", text);
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("return 42;"), "File must be unchanged");
    assert!(!content.contains("return 43;"), "No replacement must occur");
}

#[test]
fn test_no_silent_match_trailing_whitespace_in_anchor() {
    // Was test_trailing_whitespace_in_anchor_auto_retry — inverted.
    let (tmp, filename, _) = create_temp_file("line one\nline two\nline three\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "insertAfter": "line one  ", "content": "inserted line" }
        ]
    }));

    assert!(result.is_error, "Anchor trailing-WS drift must NOT silently match");
    let text = &result.content[0].text;
    assert!(text.contains("Anchor text not found"), "Got: {}", text);
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(!content.contains("inserted line"), "No insert must occur");
}

#[test]
fn test_no_trailing_whitespace_no_warning() {
    // When there's no trailing whitespace issue, no warning should appear
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "hello world", "replace": "goodbye world" }
        ]
    }));

    assert!(!result.is_error);
    let text = &result.content[0].text;
    assert!(!text.contains("warnings"), "No warnings when exact match succeeds");
}

#[test]
fn test_trailing_whitespace_both_sides_no_retry_needed() {
    // File HAS trailing whitespace and search text matches exactly
    let (tmp, filename, _) = create_temp_file("hello world  \n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "hello world  ", "replace": "goodbye world" }
        ]
    }));

    assert!(!result.is_error);
    let text = &result.content[0].text;
    assert!(!text.contains("warnings"), "No warnings when exact match succeeds (both have trailing spaces)");
}

#[test]
fn test_trailing_whitespace_retry_fails_gracefully() {
    // File has completely different content — retry shouldn't help
    let (tmp, filename, _) = create_temp_file("alpha beta gamma\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "totally different text  ", "replace": "x" }
        ]
    }));

    assert!(result.is_error, "Should still fail when text is truly not found");
}

#[test]
fn test_no_silent_match_skip_if_not_found_does_not_resurrect_match() {
    // Was test_trailing_whitespace_skip_if_not_found_with_retry — inverted.
    // Before PR #1: Step 2 trimmed search to "hello world" and matched
    // even with skipIfNotFound=false. After PR #1 the trim is gone, so the
    // search must surface as Text not found.
    let (tmp, filename, path) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "hello world  ", "replace": "goodbye", "skipIfNotFound": false }
        ]
    }));

    assert!(result.is_error, "Trailing-WS drift must NOT silently match");
    let content = std::fs::read_to_string(&path).unwrap();
    assert_eq!(content, "hello world\n", "File must be unchanged");
}

// ─── Part C: Hex diff diagnostics at ≥99% similarity ────────────────

#[test]
fn test_byte_diff_hint_trailing_space() {
    // Test byte-level diff diagnostic when similarity is very high.
    // Use non-whitespace difference (hyphen vs underscore) since flex-space
    // auto-retry now handles tab-vs-space differences.
    let (tmp, filename, _) = create_temp_file("hello_world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "hello-world", "replace": "x" }
        ]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    // Should show nearest match with byte diff since similarity is very high
    assert!(text.contains("Nearest match"), "Should show nearest match hint");
    // The hint should show byte difference (hyphen vs underscore)
    assert!(text.contains("First difference") || text.contains("similarity"),
        "Should show byte-level diff or high similarity. Got: {}", text);
}

#[test]
fn test_byte_diff_hint_length_difference() {
    // Test where search is longer than file content at that line
    let (tmp, filename, _) = create_temp_file("abc\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "abcd", "replace": "x" }
        ]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    // "abc" vs "abcd" — similarity should be high enough for a hint
    assert!(text.contains("Nearest match"), "Should show nearest match for near-miss. Got: {}", text);
}

#[test]
fn test_describe_byte_common_whitespace() {
    // Unit test for describe_byte helper
    assert!(super::describe_byte(b' ').contains("space"));
    assert!(super::describe_byte(b'\t').contains("tab"));
    assert!(super::describe_byte(b'\n').contains("newline"));
    assert!(super::describe_byte(b'\r').contains("carriage return"));
    assert!(super::describe_byte(b'A').contains("'A'"));
}

#[test]
fn test_normalize_crlf() {
    assert_eq!(super::normalize_crlf("hello\r\nworld"), "hello\nworld");
    assert_eq!(super::normalize_crlf("no crlf here"), "no crlf here");
    assert_eq!(super::normalize_crlf("a\r\nb\r\nc"), "a\nb\nc");
}

#[test]
fn test_byte_level_diff_hint_different_bytes() {
    let hint = super::byte_level_diff_hint("hello world", "hello\tworld");
    assert!(hint.contains("First difference at byte 5"), "Got: {}", hint);
    assert!(hint.contains("space"), "Should describe space");
    assert!(hint.contains("tab"), "Should describe tab");
}

#[test]
fn test_byte_level_diff_hint_length_difference() {
    let hint = super::byte_level_diff_hint("hello world!", "hello world");
    assert!(hint.contains("Search text is 1 byte(s) longer"), "Got: {}", hint);

    let hint2 = super::byte_level_diff_hint("hello", "hello world");
    assert!(hint2.contains("File text is 6 byte(s) longer"), "Got: {}", hint2);
}

#[test]
fn test_byte_level_diff_hint_identical() {
    let hint = super::byte_level_diff_hint("same", "same");
    assert!(hint.is_empty(), "Should be empty for identical strings");
}


// ─── Self-review regression tests ───────────────────────────────────

#[test]
fn test_all_whitespace_search_does_not_panic() {
    // Regression: search text "  " after trim becomes "", which would cause
    // result.matches("").count() to return huge number. Should gracefully fail.
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "  ", "replace": "x" }
        ]
    }));

    // "  " (two spaces) is not in the file, and after trim becomes "" which should NOT match anything
    assert!(result.is_error, "All-whitespace search that doesn't match should error");
}

// ─── Step 3 (REMOVED): blank-line trim was a silent fallback ────────
//
// The Step 3 retry that trimmed leading/trailing blank lines from the search
// text was removed in PR #1 (cleanup-magic). It silently rewrote the search
// text and could match a semantically different block. After removal, the same
// inputs surface as `Text not found` errors — see the
// `test_no_silent_match_*` tests below.

#[test]
fn test_no_silent_match_search_leading_newline() {
    // Was test_blank_line_trim_search_leading_newline — inverted.
    // Before PR #1: silent Step 3 trimmed the leading \n and matched.
    // After PR #1: must surface as Text not found.
    let (tmp, filename, _) = create_temp_file("## Heading\n\nSome text\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "\n## Heading", "replace": "## New Heading" }
        ]
    }));

    assert!(result.is_error,
        "Search with leading \\n must NOT silently match after PR #1. Got: {:?}",
        result.content.first().map(|c| &c.text));
    let text = &result.content[0].text;
    assert!(text.contains("Text not found"),
        "Error should be 'Text not found': {}", text);
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert_eq!(content, "## Heading\n\nSome text\n",
        "File must be unchanged after error");
}

#[test]
fn test_no_silent_match_search_trailing_newlines() {
    // Was test_blank_line_trim_search_trailing_newlines — inverted.
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "hello world\n\n", "replace": "goodbye world" }
        ]
    }));

    assert!(result.is_error,
        "Search with trailing \\n\\n must NOT silently match after PR #1. Got: {:?}",
        result.content.first().map(|c| &c.text));
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert_eq!(content, "hello world\n", "File must be unchanged after error");
}

#[test]
fn test_no_silent_match_anchor_leading_newline() {
    // Was test_blank_line_trim_anchor_leading_newline — inverted.
    let (tmp, filename, _) = create_temp_file("line one\nline two\nline three\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "insertAfter": "\nline one", "content": "inserted line" }
        ]
    }));

    assert!(result.is_error,
        "Anchor with leading \\n must NOT silently match after PR #1. Got: {:?}",
        result.content.first().map(|c| &c.text));
    let text = &result.content[0].text;
    assert!(text.contains("Anchor text not found"),
        "Error should be 'Anchor text not found': {}", text);
}

#[test]
fn test_blank_line_trim_no_change_needed() {
    // Search text has no leading/trailing blank lines — exact match should work, no warning
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "hello world", "replace": "goodbye world" }
        ]
    }));

    assert!(!result.is_error);
    let text = &result.content[0].text;
    assert!(!text.contains("warnings"), "No warnings for exact match");
}

// ─── Step 4: Flex-space matching ─────────────────────────────────────

#[test]
fn test_flex_space_table_padding() {
    // File has padded markdown table, search has compact version
    let (tmp, filename, _) = create_temp_file(
        "| Issue       | Count     | Action              |\n|---|---|---|\n| Bug 1       | 5         | Fix it              |\n"
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "| Bug 1 | 5 | Fix it |", "replace": "| Bug 2 | 10 | Done |", "expectedContext": "Bug 1" }
        ]
    }));

    assert!(!result.is_error, "Should match with flex-space. Error: {:?}",
        result.content.first().map(|c| &c.text));
    let text = &result.content[0].text;
    assert!(text.contains("warnings"), "Should have flex-space warning");
    assert!(text.contains("flexible whitespace"), "Warning should mention flexible whitespace");
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("Bug 2"), "Replacement should have been applied");
}

#[test]
fn test_flex_space_multiline_table() {
    let (tmp, filename, _) = create_temp_file(
        "| A       | B     |\n|---|---|\n| 1       | 2     |\n"
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "| A | B |\n|---|---|\n| 1 | 2 |", "replace": "| X | Y |\n|---|---|\n| 3 | 4 |", "expectedContext": "| 1" }
        ]
    }));

    assert!(!result.is_error, "Should match multiline flex-space. Error: {:?}",
        result.content.first().map(|c| &c.text));
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("| X | Y |"), "Replacement should have been applied");
}

#[test]
fn test_flex_space_exact_match_preferred() {
    // File has exact match — should use exact, no warnings
    let (tmp, filename, _) = create_temp_file("| A | B |\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "| A | B |", "replace": "| X | Y |" }
        ]
    }));

    assert!(!result.is_error);
    let text = &result.content[0].text;
    assert!(!text.contains("warnings"), "Exact match should not produce warnings");
}

#[test]
fn test_flex_space_anchor_insert_after() {
    let (tmp, filename, _) = create_temp_file(
        "| Issue       | Count     |\n|---|---|\n| Bug 1       | 5         |\n"
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "insertAfter": "| Bug 1 | 5 |", "content": "| Bug 2 | 10 |", "expectedContext": "Bug 1" }
        ]
    }));

    assert!(!result.is_error, "Should match anchor with flex-space. Error: {:?}",
        result.content.first().map(|c| &c.text));
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("Bug 2"), "Insert should have been applied");
}

#[test]
fn test_flex_space_anchor_insert_before() {
    let (tmp, filename, _) = create_temp_file(
        "| Issue       | Count     |\n|---|---|\n| Bug 1       | 5         |\n"
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "insertBefore": "| Bug 1 | 5 |", "content": "| Bug 0 | 0 |", "expectedContext": "Bug 1" }
        ]
    }));

    assert!(!result.is_error, "Should match anchor with flex-space for insertBefore. Error: {:?}",
        result.content.first().map(|c| &c.text));
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("Bug 0"), "Insert should have been applied");
}

#[test]
fn test_flex_space_with_occurrence() {
    let (tmp, filename, _) = create_temp_file(
        "| A       |\n| A       |\n| A       |\n"
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "| A |", "replace": "| B |", "occurrence": 2, "expectedContext": "| A" }
        ]
    }));

    assert!(!result.is_error, "Should match occurrence 2 with flex-space. Error: {:?}",
        result.content.first().map(|c| &c.text));
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    // Line 0 should still be | A       |
    assert!(lines[0].contains("A"), "First line should be unchanged");
    // Line 1 should be replaced with | B |
    assert!(lines[1].contains("B"), "Second line should be replaced");
    // Line 2 should still be | A       |
    assert!(lines[2].contains("A"), "Third line should be unchanged");
}

#[test]
fn test_flex_space_not_used_for_regex_mode() {
    // is_regex=true should not use flex-space fallback
    let (tmp, filename, _) = create_temp_file("| A       | B     |\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "regex": true,
        "edits": [
            { "search": "\\| A \\| B \\|", "replace": "| X | Y |" }
        ]
    }));

    // Regex mode should NOT flex-match — the regex "\| A \| B \|" doesn't match "| A       | B     |"
    assert!(result.is_error, "Regex mode should not use flex-space fallback");
}

#[test]
fn test_flex_space_replacement_dollar_sign_safety() {
    // Replacement text with $ should be treated literally (NoExpand)
    let (tmp, filename, _) = create_temp_file("| Price       |\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "| Price |", "replace": "| $100 |", "expectedContext": "Price" }
        ]
    }));

    assert!(!result.is_error, "Should match with flex-space. Error: {:?}",
        result.content.first().map(|c| &c.text));
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("$100"), "Replacement with $ should be literal");
}

#[test]
fn test_flex_space_markdown_separator_dash_count_mismatch() {
    // Regression: LLM sends table with |---|---| but file has |---------|-------------|
    // This is the exact scenario that caused the original xray_edit failure.
    let (tmp, filename, _) = create_temp_file(
        "## Overview\n\n| Cluster | Status |\n|---------|-------------|\n| East | OK |\n"
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "| Cluster | Status |\n|---|---|\n| East | OK |", "replace": "| Cluster | Status |\n|---|---|\n| West | FAIL |", "expectedContext": "East" }
        ]
    }));

    assert!(!result.is_error, "Should match with flex separator dashes. Error: {:?}",
        result.content.first().map(|c| &c.text));
    let text = &result.content[0].text;
    assert!(text.contains("warnings"), "Should have flex-space warning");
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("West"), "Replacement should have been applied");
    assert!(content.contains("FAIL"), "Replacement should have been applied");
}

#[test]
fn test_flex_space_markdown_separator_with_alignment() {
    // File has alignment colons in separator, search has plain dashes
    let (tmp, filename, _) = create_temp_file(
        "| Name | Value |\n|:---------|----------:|\n| foo | 42 |\n"
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "| Name | Value |\n|---|---|\n| foo | 42 |", "replace": "| Name | Value |\n|---|---|\n| bar | 99 |", "expectedContext": "foo" }
        ]
    }));

    assert!(!result.is_error, "Should match separator with colons via flex. Error: {:?}",
        result.content.first().map(|c| &c.text));
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("bar"), "Replacement should have been applied");
}

#[test]
fn test_flex_space_markdown_separator_anchor_insert() {
    // Insert after a table row where the separator has different dash count
    let (tmp, filename, _) = create_temp_file(
        "| Name | Value |\n|---------|-------------|\n| foo | 42 |\n"
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "insertAfter": "|---|---|", "content": "| bar | 99 |", "expectedContext": "Name" }
        ]
    }));

    assert!(!result.is_error, "Should match separator anchor via flex. Error: {:?}",
        result.content.first().map(|c| &c.text));
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("bar"), "Insert should have been applied");
}


// ─── Step 5: expectedContext flex-space ──────────────────────────────

#[test]
fn test_expected_context_flex_space() {
    // File has padded table, expectedContext uses compact version
    let (tmp, filename, _) = create_temp_file(
        "header\n| Issue       | Count     |\nfooter\n"
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "header", "replace": "HEADER", "expectedContext": "| Issue | Count |" }
        ]
    }));

    assert!(!result.is_error, "expectedContext should match with collapsed whitespace. Error: {:?}",
        result.content.first().map(|c| &c.text));
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("HEADER"), "Edit should have been applied");
}

// ─── Step 6: Flex-space opt-in (requires expectedContext) ────────────

#[test]
fn test_flex_space_disabled_without_expected_context() {
    // Without expectedContext, flex-space fallback is disabled — exact match
    // fails, strip-ws/trim-blank fails, and regex step is skipped. Error
    // should hint at passing expectedContext to enable the fallback.
    let (tmp, filename, _) = create_temp_file(
        "| Issue       | Count     |\n| Bug 1       | 5         |\n",
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "| Bug 1 | 5 |", "replace": "| Bug 2 | 10 |" }
        ]
    }));

    assert!(result.is_error, "Flex-space must NOT match without expectedContext");
    let text = &result.content[0].text;
    assert!(
        text.contains("Text not found"),
        "Expected 'Text not found' error, got: {}",
        text
    );
    assert!(
        text.contains("expectedContext"),
        "Error should hint at passing expectedContext to enable flex fallback, got: {}",
        text
    );
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("Bug 1"), "File must remain unchanged");
}

#[test]
fn test_flex_space_enabled_with_expected_context_marker() {
    // With expectedContext, flex-space fallback is enabled and the warning
    // carries a stable [fallbackApplied:flexWhitespace] marker that clients
    // can detect deterministically.
    let (tmp, filename, _) = create_temp_file(
        "header\n| Bug 1       | 5         |\nfooter\n",
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "| Bug 1 | 5 |",
                "replace": "| Bug 2 | 10 |",
                "expectedContext": "Bug 1"
            }
        ]
    }));

    assert!(
        !result.is_error,
        "Flex-space must match with expectedContext present. Error: {:?}",
        result.content.first().map(|c| &c.text)
    );
    let text = &result.content[0].text;
    assert!(
        text.contains("[fallbackApplied:flexWhitespace]"),
        "Warning must include stable fallbackApplied marker, got: {}",
        text
    );
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("Bug 2"), "Replacement should have been applied");
}

#[test]
fn test_flex_space_rejected_when_expected_context_mismatches() {
    // Regression guard: flex-space match must still be rejected if
    // expectedContext does not match near the flex-matched position.
    // (i.e. order is flex-match -> check_expected_context, not the other way.)
    let (tmp, filename, _) = create_temp_file(
        "header\n| Bug 1       | 5         |\nfooter\n",
    );
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "| Bug 1 | 5 |",
                "replace": "| Bug 2 | 10 |",
                "expectedContext": "this context does not exist anywhere"
            }
        ]
    }));

    assert!(
        result.is_error,
        "Flex match with wrong expectedContext must be rejected"
    );
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("Bug 1"), "File must remain unchanged");
}


#[test]
fn test_expected_context_exact_match_still_works() {
    // Exact expectedContext match should work as before
    let (tmp, filename, _) = create_temp_file("line1\nline2\nline3\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "line2", "replace": "LINE2", "expectedContext": "line1" }
        ]
    }));

    assert!(!result.is_error);
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert!(content.contains("LINE2"));
}

#[test]
fn test_expected_context_wrong_context_still_fails() {
    // Wrong context should still fail even with flex-space
    let (tmp, filename, _) = create_temp_file("line1\nline2\nline3\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "line2", "replace": "LINE2", "expectedContext": "completely wrong" }
        ]
    }));

    assert!(result.is_error, "Wrong expectedContext should still fail");
}

// ─── Helper function unit tests ──────────────────────────────────────

#[test]
fn test_collapse_spaces() {
    assert_eq!(collapse_spaces("| A       | B     |"), "| A | B |");
    assert_eq!(collapse_spaces("  hello   world  "), "hello world");
    assert_eq!(collapse_spaces("no  change"), "no change");
    assert_eq!(collapse_spaces("line1\n  line2  \nline3"), "line1\nline2\nline3");
}

#[test]
fn test_search_to_flex_pattern() {
    // Basic table pattern
    let p = search_to_flex_pattern("| A | B |").unwrap();
    let re = regex::Regex::new(&p).unwrap();
    assert!(re.is_match("| A       | B     |"));
    assert!(re.is_match("| A | B |"));
    assert!(re.is_match("  | A  | B |  "));

    // Multi-line
    let p = search_to_flex_pattern("| A |\n|---|\n| 1 |").unwrap();
    let re = regex::Regex::new(&p).unwrap();
    assert!(re.is_match("| A       |\n|---|\n| 1       |"));

    // All-whitespace returns None
    assert!(search_to_flex_pattern("   ").is_none());
    assert!(search_to_flex_pattern("").is_none());

    // Should not match when non-whitespace differs
    let p = search_to_flex_pattern("| A |").unwrap();
    let re = regex::Regex::new(&p).unwrap();
    assert!(!re.is_match("| B |"));

    // Markdown table separator: flex dash counts
    let p = search_to_flex_pattern("|---|---|").unwrap();
    let re = regex::Regex::new(&p).unwrap();
    assert!(re.is_match("|---|---|"), "Exact separator should match");
    assert!(re.is_match("|---------|-------------|------------|-----------|")
        , "Separator with more dashes should match");
    assert!(re.is_match("|--|--|"), "Separator with fewer dashes should match");
    assert!(re.is_match("|:---|---:|"), "Separator with colons should match");
    assert!(re.is_match("|:---:|:---:|"), "Center-aligned separator should match");
    assert!(re.is_match("| --- | --- |"), "Separator with spaces should match");

    // Separator preserves column count (number of pipes)
    let p = search_to_flex_pattern("|---|---|---|").unwrap();
    let re = regex::Regex::new(&p).unwrap();
    assert!(re.is_match("|---------|-------------|------------|"), "3-col separator should match 3-col");
    assert!(!re.is_match("|---|---|"), "3-col separator should NOT match 2-col");

    // Multi-line with separator: search has short dashes, file has long dashes
    let p = search_to_flex_pattern("| A | B |\n|---|---|\n| 1 | 2 |").unwrap();
    let re = regex::Regex::new(&p).unwrap();
    assert!(re.is_match("| A       | B     |\n|---------|-------------|\n| 1       | 2     |"),
        "Multi-line with different dash counts should match");

    // Non-separator line that happens to have dashes should NOT use separator flex
    // (it has 'a' which is not in the separator char set)
    let p = search_to_flex_pattern("a-b|c-d").unwrap();
    let re = regex::Regex::new(&p).unwrap();
    assert!(!re.is_match("a---b|c---d"), "Non-separator line should use normal flex, not separator flex");

    // En dash (–) and em dash (—) should also be recognized
    let p = search_to_flex_pattern("|–––|–––|").unwrap();
    let re = regex::Regex::new(&p).unwrap();
    assert!(re.is_match("|---|---|"), "En dash separator should match hyphen-minus separator");
    assert!(re.is_match("|---------|-------------|"), "En dash separator should match long dashes");

    let p = search_to_flex_pattern("|———|———|").unwrap();
    let re = regex::Regex::new(&p).unwrap();
    assert!(re.is_match("|---|---|"), "Em dash separator should match hyphen-minus separator");
}

#[test]
fn test_expected_context_crlf_normalized() {
    // Regression: expectedContext was not CRLF-normalized, so CRLF in expectedContext
    // would never match LF-normalized file content
    let (tmp, filename, _) = create_temp_file("line one\nline two\nline three\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "line two",
                "replace": "LINE TWO",
                "expectedContext": "line one\r\nline two"
            }
        ]
    }));

    assert!(!result.is_error, "CRLF in expectedContext should be normalized. Error: {:?}",
        result.content.first().map(|c| &c.text));
}


// ═══════════════════════════════════════════════════════════════════════
// Auto-create file tests
// ═══════════════════════════════════════════════════════════════════════

#[test]
fn test_auto_create_file_via_mode_a_insert() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "brand_new_file.txt",
        "operations": [
            { "startLine": 1, "endLine": 0, "content": "hello world\nsecond line" }
        ]
    }));

    assert!(!result.is_error, "Auto-create with insert should succeed: {}", result.content[0].text);
    let text = &result.content[0].text;
    let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(parsed["fileCreated"], true, "Response should have fileCreated: true");
    assert_eq!(parsed["sourceHash"], serde_json::Value::Null);
    assert!(parsed["resultHash"].as_str().unwrap().starts_with("sha256:"));
    assert_eq!(parsed["applied"], 1);

    // Verify file exists with correct content
    let file_path = tmp.path().join("brand_new_file.txt");
    assert!(file_path.exists(), "File should have been created");
    let content = std::fs::read_to_string(&file_path).unwrap();
    assert!(content.contains("hello world"), "File should contain inserted text");
    assert!(content.contains("second line"), "File should contain second line");
}

#[test]
fn test_auto_create_file_in_nested_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "deep/nested/dir/new_file.rs",
        "operations": [
            { "startLine": 1, "endLine": 0, "content": "fn main() {}" }
        ]
    }));

    assert!(!result.is_error, "Auto-create with nested dirs should succeed: {}", result.content[0].text);
    let file_path = tmp.path().join("deep/nested/dir/new_file.rs");
    assert!(file_path.exists(), "File should have been created in nested directory");
    let content = std::fs::read_to_string(&file_path).unwrap();
    assert!(content.contains("fn main() {}"), "File should contain inserted text");
}

#[test]
fn test_auto_create_mode_b_search_fails_gracefully() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "nonexistent.txt",
        "edits": [
            { "search": "some text", "replace": "other text" }
        ]
    }));

    assert!(result.is_error, "Search/replace on auto-created empty file should fail");
    let text = &result.content[0].text;
    assert!(text.contains("not found"), "Error should mention text not found: {}", text);
}

#[test]
fn test_auto_create_mode_a_replace_on_nonexistent_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    // Replace lines 5-10 in a nonexistent file (treated as empty / 0 lines —
    // see `apply_line_operations` empty-file carve-out). Returns an explicit
    // empty-file error suggesting INSERT mode rather than the generic
    // out-of-range message.
    let result = handle_xray_edit(&ctx, &json!({
        "path": "nonexistent.txt",
        "operations": [
            { "startLine": 5, "endLine": 10, "content": "new content" }
        ]
    }));

    assert!(result.is_error, "Replace on nonexistent file should fail (empty file → INSERT-only)");
}

#[test]
fn test_auto_create_file_dry_run_does_not_create() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "dry_run_file.txt",
        "dryRun": true,
        "operations": [
            { "startLine": 1, "endLine": 0, "content": "hello" }
        ]
    }));

    assert!(!result.is_error, "Dry run should succeed");
    let file_path = tmp.path().join("dry_run_file.txt");
    assert!(!file_path.exists(), "File should NOT be created during dry run");
}

#[test]
fn test_auto_create_multi_file_mixed_existing_and_new() {
    let tmp = tempfile::tempdir().unwrap();
    create_named_temp_file(tmp.path(), "existing.txt", "line1\nline2\n");
    let ctx = make_ctx(tmp.path());

    // Insert into both existing and new file
    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["existing.txt", "new_file.txt"],
        "operations": [
            { "startLine": 1, "endLine": 0, "content": "inserted" }
        ]
    }));

    assert!(!result.is_error, "Multi-file with mix of existing and new should succeed: {}", result.content[0].text);
    // Both files should exist
    assert!(tmp.path().join("existing.txt").exists());
    assert!(tmp.path().join("new_file.txt").exists());
    // New file should have the inserted content
    let new_content = std::fs::read_to_string(tmp.path().join("new_file.txt")).unwrap();
    assert!(new_content.contains("inserted"), "New file should contain inserted text");
}
// ═══════════════════════════════════════════════════════════════════════
// Regression tests for audit-2026-03-14 fixes
// ═══════════════════════════════════════════════════════════════════════

/// Regression: regex capture group cascade bug.
/// When $0 (full match) expansion contains "$1" as literal text,
/// the old manual sequential replacement would double-substitute.
/// Fix: use caps.expand() which handles this correctly.
#[cfg(test)]
mod audit_regression_tests {
    use super::*;
    use std::sync::{Arc, RwLock};
    use crate::mcp::handlers::WorkspaceBinding;
    use serde_json::json;

    fn make_ctx(dir: &std::path::Path) -> super::HandlerContext {
        super::HandlerContext {
            workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(dir.to_string_lossy().to_string()))),
            ..super::HandlerContext::default()
        }
    }

    #[test]
    fn test_regex_capture_group_no_cascade_when_match_contains_dollar_sign() {
        // Content: "price: $100" — the $0 expansion is "price: $100"
        // which contains "$1". Old code would replace "$1" again.
        // With caps.expand(), only the explicit capture groups in the replacement are expanded.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.txt");
        std::fs::write(&path, "price: $100\nprice: $200\n").unwrap();

        let ctx = make_ctx(tmp.path());
        let result = handle_xray_edit(&ctx, &json!({
            "path": "test.txt",
            "edits": [
                { "search": r"price: (\$\d+)", "replace": "cost: $1", "occurrence": 1 }
            ],
            "regex": true
        }));

        assert!(!result.is_error, "Should succeed: {:?}", result.content[0].text);
        let content = std::fs::read_to_string(&path).unwrap();
        // First occurrence should be replaced: "price: $100" → "cost: $100"
        assert!(content.contains("cost: $100"), "First should be replaced to 'cost: $100', got: {}", content);
        // Second should be unchanged
        assert!(content.contains("price: $200"), "Second should remain unchanged, got: {}", content);
    }

    #[test]
    fn test_multi_file_temp_files_cleaned_up_on_write_failure() {
        // Test that temp files (.xray_tmp) are cleaned up even when writing succeeds.
        // After successful multi-file edit, no .xray_tmp files should remain.
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.txt"), "hello\n").unwrap();
        std::fs::write(tmp.path().join("b.txt"), "hello\n").unwrap();

        let ctx = make_ctx(tmp.path());
        let result = handle_xray_edit(&ctx, &json!({
            "paths": ["a.txt", "b.txt"],
            "edits": [
                { "search": "hello", "replace": "world" }
            ]
        }));

        assert!(!result.is_error, "Should succeed: {:?}", result.content[0].text);

        // Verify no .xray_tmp files remain
        let tmp_files: Vec<_> = std::fs::read_dir(tmp.path()).unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".xray_tmp"))
            .collect();
        assert!(tmp_files.is_empty(),
            "No .xray_tmp files should remain after successful edit, found: {:?}",
            tmp_files.iter().map(|e| e.file_name()).collect::<Vec<_>>());

        // Verify files were actually modified
        assert_eq!(std::fs::read_to_string(tmp.path().join("a.txt")).unwrap(), "world\n");
        assert_eq!(std::fs::read_to_string(tmp.path().join("b.txt")).unwrap(), "world\n");
    }

    #[test]
    fn test_temp_path_for_generates_correct_path() {
        use std::path::PathBuf;
        let target = PathBuf::from("/some/dir/myfile.rs");
        let temp = super::temp_path_for(&target);
        // EDIT-005: temp filename now embeds PID + nanos + counter for concurrency
        // safety. Verify structure rather than exact string: same parent dir,
        // dot-prefix + original-name + `.xray_tmp.` infix.
        assert_eq!(temp.parent(), Some(PathBuf::from("/some/dir").as_path()));
        let name = temp.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with(".myfile.rs.xray_tmp."), "got: {}", name);
        // Ensure two consecutive calls produce distinct names.
        let temp2 = super::temp_path_for(&target);
        assert_ne!(temp, temp2, "two consecutive temp paths must be unique");
    }

    // ─── MAJOR-12: atomic write via temp + rename ─────────────────────────

    #[test]
    fn test_write_file_with_endings_is_atomic_no_leftover_temp() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("file.txt");
        std::fs::write(&target, "original\n").unwrap();
        let ctx = make_ctx(tmp.path());

        let result = handle_xray_edit(&ctx, &json!({
            "path": "file.txt",
            "edits": [ { "search": "original", "replace": "updated" } ]
        }));
        assert!(!result.is_error, "edit should succeed: {:?}", result);

        // Target rewritten.
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "updated\n");

        // No `.file.txt.xray_tmp.*` (or any *.xray_tmp.*) left behind on success.
        for entry in std::fs::read_dir(tmp.path()).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().to_string();
            assert!(
                !name.contains(".xray_tmp"),
                "unexpected leftover temp file after atomic write: {}",
                name
            );
        }
    }


    #[cfg(windows)]
    fn windows_path(path: &std::path::Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    #[cfg(windows)]
    fn get_windows_attributes(path: &std::path::Path) -> u32 {
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileAttributesW,
            INVALID_FILE_ATTRIBUTES,
        };
        let path = windows_path(path);
        // SAFETY: `path` is a NUL-terminated UTF-16 buffer valid for the call.
        let attributes = unsafe { GetFileAttributesW(path.as_ptr()) };
        assert_ne!(attributes, INVALID_FILE_ATTRIBUTES);
        attributes
    }

    #[cfg(windows)]
    fn set_windows_attributes(path: &std::path::Path, attributes: u32) {
        use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;
        let path = windows_path(path);
        // SAFETY: `path` is a NUL-terminated UTF-16 buffer valid for the call.
        assert_ne!(unsafe { SetFileAttributesW(path.as_ptr(), attributes) }, 0);
    }

    #[cfg(windows)]
    #[test]
    fn test_single_edit_preserves_windows_file_attributes() {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_ARCHIVE,
            FILE_ATTRIBUTE_HIDDEN,
            FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
            FILE_ATTRIBUTE_READONLY,
            FILE_ATTRIBUTE_SYSTEM,
        };

        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let target = root.join("attributes.txt");
        std::fs::write(&target, "before\n").unwrap();
        let original = get_windows_attributes(&target);
        let mask = FILE_ATTRIBUTE_ARCHIVE
            | FILE_ATTRIBUTE_HIDDEN
            | FILE_ATTRIBUTE_SYSTEM
            | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
        let expected = (original | mask) & !FILE_ATTRIBUTE_READONLY;
        set_windows_attributes(&target, expected);
        let ctx = make_ctx(&root);

        let result = handle_xray_edit(&ctx, &json!({
            "path": "attributes.txt",
            "edits": [{ "search": "before", "replace": "after" }],
        }));
        let attributes_after = get_windows_attributes(&target);
        set_windows_attributes(&target, original & !FILE_ATTRIBUTE_READONLY);

        assert!(!result.is_error, "edit should succeed: {}", result.content[0].text);
        assert_eq!(attributes_after & mask, expected & mask);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "after\n");
    }


    #[cfg(windows)]
    #[test]
    fn test_ntfs_alternate_data_stream_is_rejected_without_artifacts() {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let target = root.join("base.txt");
        let stream = std::path::PathBuf::from(format!("{}:xraystream", target.display()));
        let artifact = root.join(".base.txt");
        std::fs::write(&target, b"main\n").unwrap();
        std::fs::write(&stream, b"stream\n").unwrap();
        let ctx = make_ctx(&root);

        for request in [
            json!({
                "path": "base.txt:xraystream",
                "operations": [{ "startLine": 1, "endLine": 1, "content": "changed" }],
            }),
            json!({
                "paths": ["base.txt", "base.txt:xraystream"],
                "operations": [{ "startLine": 1, "endLine": 1, "content": "changed" }],
            }),
        ] {
            let result = handle_xray_edit(&ctx, &request);
            assert!(result.is_error, "ADS edit must be rejected");
            assert!(
                result.content[0]
                    .text
                    .contains("NTFS alternate data streams are not supported"),
                "unexpected error: {}",
                result.content[0].text
            );
            assert_eq!(std::fs::read(&target).unwrap(), b"main\n");
            assert_eq!(std::fs::read(&stream).unwrap(), b"stream\n");
            assert!(!artifact.exists(), "failed ADS edit leaked {}", artifact.display());
            let leaked_staging_files: Vec<_> = std::fs::read_dir(&root)
                .unwrap()
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.contains(".xray_tmp") || name.contains(".xray_backup"))
                .collect();
            assert!(
                leaked_staging_files.is_empty(),
                "failed ADS edit leaked staging files: {leaked_staging_files:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn test_base_file_with_ntfs_alternate_data_streams_is_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let target = root.join("base-with-streams.txt");
        let binary_stream = std::path::PathBuf::from(format!("{}:binary", target.display()));
        let empty_stream = std::path::PathBuf::from(format!("{}:empty", target.display()));
        let zone_stream =
            std::path::PathBuf::from(format!("{}:Zone.Identifier", target.display()));
        let unicode_stream = std::path::PathBuf::from(format!(
            "{}:\u{6d41}\u{8bd5}",
            target.display()
        ));
        let large_stream = std::path::PathBuf::from(format!("{}:large", target.display()));
        let peer = root.join("peer.txt");
        let binary_bytes = b"stream\0payload";
        let zone_bytes = b"[ZoneTransfer]\r\nZoneId=3\r\n";
        let unicode_bytes = b"unicode-name";
        let large_bytes = vec![0xa5; 128 * 1024 + 17];
        std::fs::write(&target, b"main\n").unwrap();
        std::fs::write(&binary_stream, binary_bytes).unwrap();
        std::fs::write(&empty_stream, b"").unwrap();
        std::fs::write(&zone_stream, zone_bytes).unwrap();
        std::fs::write(&unicode_stream, unicode_bytes).unwrap();
        std::fs::write(&large_stream, &large_bytes).unwrap();
        std::fs::write(&peer, b"peer\n").unwrap();
        let ctx = make_ctx(&root);

        let dry_run = handle_xray_edit(
            &ctx,
            &json!({
                "path": "base-with-streams.txt",
                "dryRun": true,
                "edits": [{ "search": "main", "replace": "changed" }],
            }),
        );
        assert!(!dry_run.is_error, "unexpected dry-run error: {}", dry_run.content[0].text);
        assert_eq!(std::fs::read(&target).unwrap(), b"main\n");
        assert_eq!(std::fs::read(&binary_stream).unwrap(), binary_bytes);
        assert_eq!(std::fs::read(&empty_stream).unwrap(), b"");
        assert_eq!(std::fs::read(&zone_stream).unwrap(), zone_bytes);
        assert_eq!(std::fs::read(&unicode_stream).unwrap(), unicode_bytes);
        assert_eq!(std::fs::read(&large_stream).unwrap(), large_bytes);

        let result = handle_xray_edit(
            &ctx,
            &json!({
                "path": "base-with-streams.txt",
                "edits": [{ "search": "main", "replace": "changed" }],
            }),
        );
        assert!(!result.is_error, "unexpected edit error: {}", result.content[0].text);
        assert_eq!(std::fs::read(&target).unwrap(), b"changed\n");
        assert_eq!(std::fs::read(&binary_stream).unwrap(), binary_bytes);
        assert_eq!(std::fs::read(&empty_stream).unwrap(), b"");
        assert_eq!(std::fs::read(&zone_stream).unwrap(), zone_bytes);
        assert_eq!(std::fs::read(&unicode_stream).unwrap(), unicode_bytes);
        assert_eq!(std::fs::read(&large_stream).unwrap(), large_bytes);

        let batch_result = handle_xray_edit(
            &ctx,
            &json!({
                "paths": ["peer.txt", "base-with-streams.txt"],
                "operations": [{ "startLine": 1, "endLine": 1, "content": "batch" }],
            }),
        );
        assert!(
            !batch_result.is_error,
            "unexpected multi-file edit error: {}",
            batch_result.content[0].text
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"batch\n");
        assert_eq!(std::fs::read(&peer).unwrap(), b"batch\n");
        assert_eq!(std::fs::read(&binary_stream).unwrap(), binary_bytes);
        assert_eq!(std::fs::read(&empty_stream).unwrap(), b"");
        assert_eq!(std::fs::read(&zone_stream).unwrap(), zone_bytes);
        assert_eq!(std::fs::read(&unicode_stream).unwrap(), unicode_bytes);
        assert_eq!(std::fs::read(&large_stream).unwrap(), large_bytes);

        let leaked_staging_files: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".xray_tmp") || name.contains(".xray_backup"))
            .collect();
        assert!(
            leaked_staging_files.is_empty(),
            "successful ADS edit leaked staging files: {leaked_staging_files:?}"
        );
    }


    #[cfg(windows)]
    #[test]
    fn test_windows_backup_restore_preserves_content_and_streams() {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let target = root.join("rollback-target.txt");
        let staged = root.join("rollback-staged.txt");
        let stream = std::path::PathBuf::from(format!("{}:xray", target.display()));
        let stream_bytes = b"stream\0payload";
        std::fs::write(&target, b"before\n").unwrap();
        std::fs::write(&stream, stream_bytes).unwrap();
        std::fs::write(&staged, b"after\n").unwrap();

        let backup = rename_replace_windows(&staged, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"after\n");
        assert_eq!(std::fs::read(&stream).unwrap(), stream_bytes);

        restore_windows_backup(&backup, &target, &staged).unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), b"before\n");
        assert_eq!(std::fs::read(&stream).unwrap(), stream_bytes);
        assert_eq!(std::fs::read(&staged).unwrap(), b"after\n");
        assert!(!backup.exists());
    }

    #[cfg(windows)]
    #[test]
    fn test_single_edit_supports_windows_long_path_and_max_length_filename() {
        use std::os::windows::ffi::OsStrExt;

        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let file_name = format!("{}.txt", "x".repeat(246));
        assert_eq!(file_name.encode_utf16().count(), 250);
        let target = root.join(&file_name);
        assert!(target.as_os_str().encode_wide().count() > 260);

        let target_windows = target.to_string_lossy().replace('/', "\\");
        let verbatim_target = std::path::PathBuf::from(format!(r"\\?\{target_windows}"));
        std::fs::write(&verbatim_target, "before\n").unwrap();
        let ctx = make_ctx(&root);

        let result = handle_xray_edit(&ctx, &json!({
            "path": file_name,
            "edits": [{ "search": "before", "replace": "after" }],
        }));

        assert!(!result.is_error, "long-path edit failed: {}", result.content[0].text);
        assert_eq!(std::fs::read_to_string(&verbatim_target).unwrap(), "after\n");
        let leaked_staging_files: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".xray_tmp") || name.contains(".xray_backup"))
            .collect();
        assert!(
            leaked_staging_files.is_empty(),
            "long-path edit leaked staging files: {leaked_staging_files:?}"
        );
    }


    #[cfg(windows)]
    #[test]
    fn test_single_edit_supports_deep_windows_long_path() {
        use std::os::windows::ffi::OsStrExt;

        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let relative_parent = ["a".repeat(70), "b".repeat(70), "c".repeat(70)].join("/");
        let relative_path = format!("{relative_parent}/deep.txt");
        let target = root.join(&relative_path);
        assert!(target.as_os_str().encode_wide().count() > 260);

        let target_windows = target.to_string_lossy().replace('/', "\\");
        let verbatim_target = std::path::PathBuf::from(format!(r"\\?\{target_windows}"));
        std::fs::create_dir_all(verbatim_target.parent().unwrap()).unwrap();
        std::fs::write(&verbatim_target, "before\n").unwrap();
        let ctx = make_ctx(&root);

        let result = handle_xray_edit(&ctx, &json!({
            "path": relative_path,
            "edits": [{ "search": "before", "replace": "after" }],
        }));

        assert!(!result.is_error, "deep long-path edit failed: {}", result.content[0].text);
        assert_eq!(std::fs::read_to_string(&verbatim_target).unwrap(), "after\n");
    }


    #[cfg(windows)]
    #[test]
    fn test_multi_file_edit_supports_windows_long_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let long_name = format!("{}.txt", "x".repeat(246));
        let long_target = root.join(&long_name);
        let long_target_windows = long_target.to_string_lossy().replace('/', "\\");
        let verbatim_long_target =
            std::path::PathBuf::from(format!(r"\\?\{long_target_windows}"));
        let short_target = root.join("short.txt");
        std::fs::write(&verbatim_long_target, "before\n").unwrap();
        std::fs::write(&short_target, "before\n").unwrap();
        let ctx = make_ctx(&root);

        let result = handle_xray_edit(&ctx, &json!({
            "paths": [long_name, "short.txt"],
            "edits": [{ "search": "before", "replace": "after" }],
        }));

        assert!(!result.is_error, "multi-file long-path edit failed: {}", result.content[0].text);
        assert_eq!(std::fs::read_to_string(&verbatim_long_target).unwrap(), "after\n");
        assert_eq!(std::fs::read_to_string(&short_target).unwrap(), "after\n");
        let leaked_staging_files: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".xray_tmp") || name.contains(".xray_backup"))
            .collect();
        assert!(
            leaked_staging_files.is_empty(),
            "multi-file long-path edit leaked staging files: {leaked_staging_files:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn test_windows_path_uses_verbatim_drive_and_unc_prefixes() {
        fn decode(path: &std::path::Path) -> String {
            let wide = super::windows_path(path).expect("convert Windows path");
            String::from_utf16(&wide[..wide.len() - 1]).unwrap()
        }

        assert_eq!(decode(std::path::Path::new(r"C:\folder/file.txt")), r"\\?\C:\folder\file.txt");
        assert_eq!(
            decode(std::path::Path::new(r"C:\folder\nested\..\file.txt")),
            r"\\?\C:\folder\file.txt"
        );
        assert_eq!(
            decode(std::path::Path::new(r"\\server\share\folder\file.txt")),
            r"\\?\UNC\server\share\folder\file.txt"
        );
        assert_eq!(
            decode(std::path::Path::new(r"\\?\C:\folder\file.txt")),
            r"\\?\C:\folder\file.txt"
        );
        assert_eq!(
            decode(std::path::Path::new(r"\\.\pipe\xray")),
            r"\\.\pipe\xray"
        );
    }

    #[cfg(windows)]
    #[test]
    fn test_windows_path_rejects_interior_nul() {
        let error = super::windows_path(std::path::Path::new("C:\\folder\0file.txt"))
            .expect_err("interior NUL must be rejected");

        assert_eq!(error, "Windows path contains an interior NUL character");
    }

    #[cfg(windows)]
    #[test]
    fn test_staging_paths_fit_windows_component_limit() {
        use std::os::windows::ffi::OsStrExt;

        let target = std::path::PathBuf::from(format!("{}.txt", "x".repeat(246)));
        for staged in [super::temp_path_for(&target), super::backup_path_for(&target)] {
            let component_len = staged.file_name().unwrap().encode_wide().count();
            assert!(
                component_len <= 255,
                "staging component exceeds Windows limit ({component_len}): {}",
                staged.display()
            );
        }
    }


    #[cfg(windows)]
    #[test]
    fn test_symlink_edit_preserves_target_windows_attributes() {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN,
            FILE_ATTRIBUTE_READONLY,
            FILE_ATTRIBUTE_SYSTEM,
        };

        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let target = root.join("target.txt");
        let link = root.join("alias.txt");
        std::fs::write(&target, "before\n").unwrap();
        if !create_test_file_symlink(&target, &link) {
            return;
        }
        let original = get_windows_attributes(&target);
        let mask = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;
        set_windows_attributes(&target, (original | mask) & !FILE_ATTRIBUTE_READONLY);
        let ctx = make_ctx(&root);

        let result = handle_xray_edit(&ctx, &json!({
            "path": "alias.txt",
            "edits": [{ "search": "before", "replace": "after" }],
        }));
        let attributes_after = get_windows_attributes(&target);
        set_windows_attributes(&target, original & !FILE_ATTRIBUTE_READONLY);

        assert!(!result.is_error, "symlink edit should succeed: {}", result.content[0].text);
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(attributes_after & mask, mask);
    }

    #[cfg(windows)]
    #[test]
    fn test_single_edit_preserves_readonly_attribute() {
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_READONLY;

        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let target = root.join("readonly.txt");
        std::fs::write(&target, "before\n").unwrap();
        let original = get_windows_attributes(&target);
        set_windows_attributes(&target, original | FILE_ATTRIBUTE_READONLY);
        let ctx = make_ctx(&root);

        let result = handle_xray_edit(&ctx, &json!({
            "path": "readonly.txt",
            "edits": [{ "search": "before", "replace": "after" }],
        }));
        let attributes_after = get_windows_attributes(&target);
        set_windows_attributes(&target, original & !FILE_ATTRIBUTE_READONLY);

        assert!(!result.is_error, "readonly edit should succeed: {}", result.content[0].text);
        assert_ne!(attributes_after & FILE_ATTRIBUTE_READONLY, 0);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "after\n");
    }


    #[cfg(windows)]
    #[test]
    fn test_best_effort_cleanup_removes_readonly_temp() {
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_READONLY;

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("readonly.tmp");
        std::fs::write(&path, "staged").unwrap();
        let attributes = get_windows_attributes(&path);
        set_windows_attributes(&path, attributes | FILE_ATTRIBUTE_READONLY);

        remove_file_best_effort(&path);

        assert!(!path.exists());
    }


    #[cfg(windows)]
    #[test]
    fn test_readonly_destination_metadata_can_be_restored() {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN,
            FILE_ATTRIBUTE_READONLY,
            FILE_ATTRIBUTE_SYSTEM,
        };

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("readonly.txt");
        std::fs::write(&path, "before\n").unwrap();
        let original = get_windows_attributes(&path);
        let expected = original
            | FILE_ATTRIBUTE_HIDDEN
            | FILE_ATTRIBUTE_SYSTEM
            | FILE_ATTRIBUTE_READONLY;
        set_windows_attributes(&path, expected);
        let metadata = std::fs::metadata(&path).unwrap();
        let snapshot = FileMetadataSnapshot::capture(&path, &metadata).unwrap();

        assert!(snapshot.prepare_destination_for_replace(&path).unwrap());
        let prepared = get_windows_attributes(&path);
        assert_eq!(prepared & FILE_ATTRIBUTE_READONLY, 0);
        assert_ne!(prepared & FILE_ATTRIBUTE_HIDDEN, 0);
        assert_ne!(prepared & FILE_ATTRIBUTE_SYSTEM, 0);

        snapshot.apply_to_staged_file(&path).unwrap();
        let restored = get_windows_attributes(&path);
        set_windows_attributes(&path, original & !FILE_ATTRIBUTE_READONLY);
        assert_eq!(restored & WINDOWS_PRESERVED_ATTRIBUTES, expected & WINDOWS_PRESERVED_ATTRIBUTES);
    }


    #[cfg(windows)]
    #[test]
    fn test_commit_rejects_external_windows_attribute_change() {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN,
            FILE_ATTRIBUTE_READONLY,
        };

        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let path = root.join("attributes.txt");
        std::fs::write(&path, "before\n").unwrap();
        let original = get_windows_attributes(&path);
        let target = read_and_validate_file(&root.to_string_lossy(), "attributes.txt", false, false).unwrap();
        let staged = temp_path_for(&target.write_path);
        stage_file_with_endings(
            &staged,
            "after\n",
            target.line_ending,
            false,
            target.metadata.as_ref(),
        ).unwrap();
        set_windows_attributes(&path, (original | FILE_ATTRIBUTE_HIDDEN) & !FILE_ATTRIBUTE_READONLY);

        let result = commit_staged_file(&target, &staged);
        let attributes_after = get_windows_attributes(&path);
        set_windows_attributes(&path, original & !FILE_ATTRIBUTE_READONLY);
        remove_file_best_effort(&staged);

        assert!(result.is_err());
        assert!(result.unwrap_err().contains("metadata changed"));
        assert_ne!(attributes_after & FILE_ATTRIBUTE_HIDDEN, 0);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\n");
    }

    #[cfg(windows)]
    #[test]
    fn test_multi_file_edit_preserves_windows_file_attributes() {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN,
            FILE_ATTRIBUTE_READONLY,
            FILE_ATTRIBUTE_SYSTEM,
        };

        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let first = root.join("first.txt");
        let second = root.join("second.txt");
        std::fs::write(&first, "before\n").unwrap();
        std::fs::write(&second, "before\n").unwrap();
        let first_original = get_windows_attributes(&first);
        let second_original = get_windows_attributes(&second);
        set_windows_attributes(&first, first_original | FILE_ATTRIBUTE_HIDDEN);
        set_windows_attributes(
            &second,
            second_original | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_READONLY,
        );
        let ctx = make_ctx(&root);

        let result = handle_xray_edit(&ctx, &json!({
            "paths": ["first.txt", "second.txt"],
            "edits": [{ "search": "before", "replace": "after" }],
        }));
        let first_after = get_windows_attributes(&first);
        let second_after = get_windows_attributes(&second);
        set_windows_attributes(&first, first_original & !FILE_ATTRIBUTE_READONLY);
        set_windows_attributes(&second, second_original & !FILE_ATTRIBUTE_READONLY);

        assert!(!result.is_error, "multi-file edit should succeed: {}", result.content[0].text);
        assert_ne!(first_after & FILE_ATTRIBUTE_HIDDEN, 0);
        assert_ne!(second_after & FILE_ATTRIBUTE_SYSTEM, 0);
        assert_ne!(second_after & FILE_ATTRIBUTE_READONLY, 0);
    }

    #[cfg(unix)]
    #[test]
    fn test_single_edit_preserves_unix_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let target = root.join("script.sh");
        std::fs::write(&target, "before\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o751)).unwrap();
        let ctx = make_ctx(&root);

        let result = handle_xray_edit(&ctx, &json!({
            "path": "script.sh",
            "edits": [{ "search": "before", "replace": "after" }],
        }));

        assert!(!result.is_error, "edit should succeed: {}", result.content[0].text);
        assert_eq!(std::fs::metadata(&target).unwrap().mode() & 0o7777, 0o751);
    }


    #[cfg(unix)]
    #[test]
    fn test_commit_rejects_external_unix_mode_change() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let path = root.join("script.sh");
        std::fs::write(&path, "before\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o750)).unwrap();
        let target = read_and_validate_file(&root.to_string_lossy(), "script.sh", false, false).unwrap();
        let staged = temp_path_for(&target.write_path);
        stage_file_with_endings(
            &staged,
            "after\n",
            target.line_ending,
            false,
            target.metadata.as_ref(),
        ).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();

        let result = commit_staged_file(&target, &staged);

        assert!(result.is_err());
        assert!(result.unwrap_err().contains("metadata changed"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\n");
        remove_file_best_effort(&staged);
    }


    #[cfg(unix)]
    #[test]
    fn test_symlink_edit_preserves_target_unix_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let target = root.join("target.sh");
        let link = root.join("alias.sh");
        std::fs::write(&target, "before\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o751)).unwrap();
        assert!(create_test_file_symlink(&target, &link));
        let ctx = make_ctx(&root);

        let result = handle_xray_edit(&ctx, &json!({
            "path": "alias.sh",
            "edits": [{ "search": "before", "replace": "after" }],
        }));

        assert!(!result.is_error, "symlink edit should succeed: {}", result.content[0].text);
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::metadata(&target).unwrap().mode() & 0o7777, 0o751);
    }

    #[cfg(unix)]
    #[test]
    fn test_multi_file_edit_preserves_unix_modes() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let first = root.join("first.sh");
        let second = root.join("second.sh");
        std::fs::write(&first, "before\n").unwrap();
        std::fs::write(&second, "before\n").unwrap();
        std::fs::set_permissions(&first, std::fs::Permissions::from_mode(0o750)).unwrap();
        std::fs::set_permissions(&second, std::fs::Permissions::from_mode(0o640)).unwrap();
        let ctx = make_ctx(&root);

        let result = handle_xray_edit(&ctx, &json!({
            "paths": ["first.sh", "second.sh"],
            "edits": [{ "search": "before", "replace": "after" }],
        }));

        assert!(!result.is_error, "multi-file edit should succeed: {}", result.content[0].text);
        assert_eq!(std::fs::metadata(&first).unwrap().mode() & 0o7777, 0o750);
        assert_eq!(std::fs::metadata(&second).unwrap().mode() & 0o7777, 0o640);
    }

    #[test]
    fn test_write_file_with_endings_succeeds_even_if_stale_temp_exists() {
        // Simulates recovery from a previous crash that left a stale
        // `.file.txt.xray_tmp.*` behind. EDIT-005: per-call unique temp names
        // mean the new write does NOT collide with the stale one. The edit must
        // succeed and the target must hold the new content; the orphaned stale
        // temp is harmless and not our problem to clean up.
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("file.txt");
        let stale = tmp.path().join(".file.txt.xray_tmp.0.0.0");
        std::fs::write(&target, "original\n").unwrap();
        std::fs::write(&stale, "garbage from a previous crash").unwrap();
        let ctx = make_ctx(tmp.path());

        let result = handle_xray_edit(&ctx, &json!({
            "path": "file.txt",
            "edits": [ { "search": "original", "replace": "recovered" } ]
        }));
        assert!(!result.is_error, "edit should succeed despite stale temp: {:?}", result);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "recovered\n");
    }

    #[test]
    fn test_write_file_with_endings_preserves_original_on_dryrun() {
        // dryRun must not even create the temp file (no atomic-write side-effects).
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("file.txt");
        std::fs::write(&target, "original\n").unwrap();
        let ctx = make_ctx(tmp.path());

        let result = handle_xray_edit(&ctx, &json!({
            "path": "file.txt",
            "dryRun": true,
            "edits": [ { "search": "original", "replace": "never-written" } ]
        }));
        assert!(!result.is_error, "dryRun edit should succeed: {:?}", result);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "original\n");
        // dryRun must not stage any *.xray_tmp.* temp file.
        for entry in std::fs::read_dir(tmp.path()).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().to_string();
            assert!(!name.contains(".xray_tmp"), "dryRun must not stage a temp file, found: {}", name);
        }
    }

    // ─── A1: Multi-file path dedup ───────────────────────────────────────

    #[test]
    fn test_multi_file_duplicate_path_relative_variants() {
        let tmp = tempfile::tempdir().unwrap();
        create_named_temp_file(tmp.path(), "file.txt", "hello\n");
        let ctx = make_ctx(tmp.path());

        let result = handle_xray_edit(&ctx, &json!({
            "paths": ["./file.txt", "file.txt"],
            "edits": [
                { "search": "hello", "replace": "world" }
            ]
        }));

        assert!(result.is_error, "Should reject duplicate paths");
        let text = &result.content[0].text;
        assert!(text.contains("Duplicate path"), "Error should mention duplicate: {}", text);
    }

    #[test]
    fn test_multi_file_duplicate_path_different_files_succeeds() {
        let tmp = tempfile::tempdir().unwrap();
        create_named_temp_file(tmp.path(), "a.txt", "hello\n");
        create_named_temp_file(tmp.path(), "b.txt", "hello\n");
        let ctx = make_ctx(tmp.path());

        let result = handle_xray_edit(&ctx, &json!({
            "paths": ["a.txt", "b.txt"],
            "edits": [
                { "search": "hello", "replace": "world" }
            ]
        }));
        assert!(!result.is_error, "Different files should succeed: {:?}", result);
    }

    // ─── B1: CRLF normalization in Mode A ────────────────────────────────

    #[test]
    fn test_mode_a_crlf_content_no_double_cr() {
        let tmp = tempfile::tempdir().unwrap();
        let file_path = tmp.path().join("crlf.txt");
        std::fs::write(&file_path, "line1\r\nline2\r\nline3\r\n").unwrap();
        let ctx = make_ctx(tmp.path());

        // Mode A insert with CRLF content
        let result = handle_xray_edit(&ctx, &json!({
            "path": "crlf.txt",
            "operations": [
                { "startLine": 2, "endLine": 1, "content": "inserted\r\nline" }
            ]
        }));

        assert!(!result.is_error, "Mode A insert should succeed: {:?}", result);
        let content = std::fs::read(&file_path).unwrap();
        let text = String::from_utf8_lossy(&content);
        // Should have CRLF line endings but NO \r\r\n
        assert!(!text.contains("\r\r\n"), "Should not have double CR: {:?}", text);
        assert!(text.contains("inserted\r\nline"), "Should contain inserted content");
    }
}

/// Regression tests for the apply_text_edits retry-cascade refactoring.
///
/// Cascade stages (find_with_retry) — PR #1 cleanup-magic edition:
///   1. Exact literal match
///   2. Flex-space regex (collapse whitespace) — OPT-IN via expectedContext
///
/// Stages 2 (strip trailing WS) and 3 (trim blank lines) were REMOVED in PR #1.
/// They silently rewrote the search text and could match a semantically different
/// block. Their inputs now surface as `Text not found` errors with a categorised
/// `Nearest match` hint. The former "happy-path" tests for those stages are
/// inverted below to assert the new diagnose-first behaviour.
///
/// Each test isolates a single behaviour and asserts that:
///   - The match is found at the right offset.
///   - effective_search / matched bytes are correct (so occurrence math, error
///     messages, and expectedContext keep working).
///   - The literal replacement is byte-for-byte preserved (file ends up correct).
#[cfg(test)]
mod retry_cascade_tests {
    use super::*;
    use std::sync::{Arc, RwLock};
    use crate::mcp::handlers::WorkspaceBinding;
    use serde_json::json;

    fn make_ctx(dir: &std::path::Path) -> super::HandlerContext {
        super::HandlerContext {
            workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(dir.to_string_lossy().to_string()))),
            ..super::HandlerContext::default()
        }
    }

    // ─── A1: Step 2 — strip trailing whitespace ──────────────────────────
    //
    // search has trailing spaces. File has the same line WITHOUT trailing spaces.
    // Step 1 (exact) fails; step 2 strips trailing WS from search and matches.
    // Critical: effective_search becomes the trimmed form, so the literal
    // replacement targets exactly what's in the file (no over-write of context).
    #[test]
    fn test_no_silent_match_trailing_ws_cascade() {
        let tmp = tempfile::tempdir().unwrap();
        let filename = "a1.txt";
        let path = tmp.path().join(filename);
        // File has NO trailing whitespace on "foo"
        std::fs::write(&path, "foo\nbar\n").unwrap();

        let ctx = make_ctx(tmp.path());
        let result = handle_xray_edit(&ctx, &json!({
            "path": filename,
            "edits": [
                // search HAS trailing whitespace — used to silently match via Step 2
                { "search": "foo   ", "replace": "FOO" }
            ]
        }));

        // Inverted (PR #1): Step 2 was removed. Trailing-WS drift must surface
        // as Text not found instead of being silently fixed.
        assert!(result.is_error,
            "trailing-WS drift must NOT silently match after PR #1: {}",
            result.content[0].text);

        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(content, "foo\nbar\n",
            "File must be unchanged after Text not found error");
    }

    // ─── A2: Step 3 — trim leading/trailing blank lines ──────────────────
    //
    // search has leading and trailing blank lines. File has the same content
    // packed without those blank lines. Step 1 (exact) fails, step 2 (strip
    // trailing WS) doesn't help, step 3 trims blank lines and matches.
    #[test]
    fn test_no_silent_match_blank_lines_cascade() {
        let tmp = tempfile::tempdir().unwrap();
        let filename = "a2.txt";
        let path = tmp.path().join(filename);
        // File: "prefix\nfoo\nbar\nsuffix\n" — no blank lines around foo/bar
        std::fs::write(&path, "prefix\nfoo\nbar\nsuffix\n").unwrap();

        let ctx = make_ctx(tmp.path());
        let result = handle_xray_edit(&ctx, &json!({
            "path": filename,
            "edits": [
                // search HAS leading/trailing blank lines — used to silently match via Step 3
                { "search": "\n\nfoo\nbar\n\n", "replace": "FOO_BAR" }
            ]
        }));

        // Inverted (PR #1): Step 3 was removed. Blank-line drift must surface
        // as Text not found instead of being silently fixed.
        assert!(result.is_error,
            "blank-line drift must NOT silently match after PR #1: {}",
            result.content[0].text);

        let content = std::fs::read_to_string(&path).unwrap();
        assert_eq!(content, "prefix\nfoo\nbar\nsuffix\n",
            "File must be unchanged after Text not found error");
    }

    // ─── A3: Step 4 — flex-space regex ⚠️ HIGHEST RISK ───────────────────
    //
    // search has single spaces between tokens. File has tabs and multiple
    // spaces. Only the flex-regex stage matches. Critical guarantees:
    //   - flex_re is set, so apply_literal_replace uses regex::NoExpand path
    //     (NOT effective_search-based String::replace).
    //   - matched bytes preserved verbatim except for the surgical replacement.
    //   - effective_search remains the ORIGINAL search (so error messages and
    //     occurrence math reference what the LLM actually sent).
    #[test]
    fn test_retry_cascade_flex_regex() {
        let tmp = tempfile::tempdir().unwrap();
        let filename = "a3.txt";
        let path = tmp.path().join(filename);
        // "foo" + 2 spaces + tab + 2 spaces + "bar" — neither exact nor strip-ws
        // nor blank-line trim will match. Only flex regex with [ \t]+ between
        // tokens succeeds.
        std::fs::write(&path, "foo  \t  bar\n").unwrap();

        let ctx = make_ctx(tmp.path());
        let result = handle_xray_edit(&ctx, &json!({
            "path": filename,
            "edits": [
                { "search": "foo bar", "replace": "FOO_BAR", "expectedContext": "foo" }
            ]
        }));

        assert!(!result.is_error,
            "flex-regex cascade should succeed: {}", result.content[0].text);

        let content = std::fs::read_to_string(&path).unwrap();
        // Whole "foo  \t  bar" run is collapsed by NoExpand replacement.
        assert_eq!(content, "FOO_BAR\n",
            "flex-regex must replace the entire matched run, not just \"foo bar\" substring");

        let parsed: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
        let warnings = parsed["warnings"].as_array().expect("response must include warnings array");
        assert!(warnings.iter().any(|w| w.as_str().unwrap_or("").contains("flexible whitespace")),
            "Step 4 must record a flex-whitespace warning. Got: {:?}", warnings);
    }

    // ─── A4: Error message format per cascade branch ────────────────────
    //
    // Documents the CURRENT contract:
    //   - When NO branch finds the search text, the error mentions the
    //     original search (truncated). This is what nearest_match_hint and
    //     the user see.
    //   - When step-2/3 find a match but occurrence overflows, the error
    //     mentions effective_search (the trimmed form).
    //
    // If we change either branch's wording, this test will fail and force a
    // conscious decision rather than a silent contract drift.
    #[test]
    fn test_error_message_literal_vs_flex() {
        let tmp = tempfile::tempdir().unwrap();
        let filename = "a4.txt";
        let path = tmp.path().join(filename);
        std::fs::write(&path, "alpha\nbeta\n").unwrap();

        let ctx = make_ctx(tmp.path());

        // Scenario 1: search not found anywhere — error references the
        // ORIGINAL search (truncated form), not any cascade-internal trimming.
        let r_not_found = handle_xray_edit(&ctx, &json!({
            "path": filename,
            "edits": [
                { "search": "nonexistent_token_xyz", "replace": "Z" }
            ]
        }));
        assert!(r_not_found.is_error, "missing search should error");
        let err1 = &r_not_found.content[0].text;
        assert!(err1.contains("nonexistent_token_xyz"),
            "error must echo the original search. Got: {}", err1);

        // Scenario 2: search not found, but with extra trailing whitespace
        // that PR #1's removed Step 2 used to silently strip. Error must
        // still echo the ORIGINAL (untrimmed) search — the cascade no longer
        // produces an effective_search divergent from the input.
        let r_overflow = handle_xray_edit(&ctx, &json!({
            "path": filename,
            "edits": [
                {
                    "search": "alpha   ",   // pre-PR#1: stripped to "alpha" → silent match
                    "replace": "A"
                }
            ]
        }));
        assert!(r_overflow.is_error, "trailing-WS search must NOT silently match after PR #1");
        let err2 = &r_overflow.content[0].text;
        assert!(err2.contains("Text not found"),
            "error must be Text not found. Got: {}", err2);
        assert!(err2.contains("alpha"),
            "error must echo the original search. Got: {}", err2);
    }

    // ─── A5: expectedContext after a flex-cascade match ─────────────────
    //
    // expectedContext validates against ±5 lines around the matched
    // POSITION (not against the search string). After a flex match,
    // search_result.positions[0] points to the actual byte in the file —
    // expectedContext should still find context that lives near that byte.
    #[test]
    fn test_expected_context_after_flex_match() {
        let tmp = tempfile::tempdir().unwrap();
        let filename = "a5.txt";
        let path = tmp.path().join(filename);
        // "foo  bar" matches via flex regex. "// MARKER" is on the same line
        // and within ±5 lines of the match position.
        std::fs::write(&path, "line0\nfoo  bar // MARKER\nline2\n").unwrap();

        let ctx = make_ctx(tmp.path());
        let result = handle_xray_edit(&ctx, &json!({
            "path": filename,
            "edits": [
                {
                    "search": "foo bar",       // single space — needs flex
                    "replace": "FOO_BAR",
                    "expectedContext": "MARKER"
                }
            ]
        }));

        assert!(!result.is_error,
            "expectedContext should validate against the matched POSITION, not the search string. Error: {}",
            result.content[0].text);

        let content = std::fs::read_to_string(&path).unwrap();
        // Note: flex pattern is `[ \t]*foo[ \t]+bar[ \t]*`, so trailing space
        // before "// MARKER" is part of the match and gets consumed by the
        // replacement. // MARKER itself is preserved.
        assert_eq!(content, "line0\nFOO_BAR// MARKER\nline2\n",
            "flex match + expectedContext must replace the (greedy) run while preserving // MARKER");

        // Negative half: a wrong context must still reject the edit even on
        // the flex branch (regression guard).
        std::fs::write(&path, "line0\nfoo  bar // MARKER\nline2\n").unwrap();
        let bad = handle_xray_edit(&ctx, &json!({
            "path": filename,
            "edits": [
                {
                    "search": "foo bar",
                    "replace": "FOO_BAR",
                    "expectedContext": "NOT_PRESENT_TOKEN"
                }
            ]
        }));
        assert!(bad.is_error,
            "flex match must still respect expectedContext. Result: {}", bad.content[0].text);
        let unchanged = std::fs::read_to_string(&path).unwrap();
        assert_eq!(unchanged, "line0\nfoo  bar // MARKER\nline2\n",
            "file must NOT be modified when expectedContext fails on the flex branch");
    }
}

// ─────────────────────────────────────────────────────────────────────
// Synchronous-reindex tests (xray_edit → xray_grep race elimination).
// Verifies the integration of `reindex_paths_sync` from watcher into edit handlers.
// See `docs/user-stories/todo_approved_2026-04-19_xray-edit-sync-reindex.md`.
// ─────────────────────────────────────────────────────────────────────

/// Helper: make a HandlerContext bound to `dir` with `server_ext` set so
/// `classify_for_sync_reindex` does NOT auto-skip files. Also seeds an empty
/// ContentIndex with `path_to_id: Some(...)` so sync reindex can perform purges.
fn make_ctx_with_ext(dir: &std::path::Path, ext: &str) -> HandlerContext {
    use std::collections::HashMap;
    use crate::ContentIndex;
    let dir = crate::canonicalize_test_root(dir);
    let extensions: Vec<String> = ext.split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let content = ContentIndex {
        root: dir.to_string_lossy().to_string(),
        extensions: extensions.clone(),
        path_to_id: Some(HashMap::new()),
        ..Default::default()
    };
    HandlerContext {
        index: Arc::new(RwLock::new(content)),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(dir.to_string_lossy().to_string()))),
        server_ext: ext.to_string(),
        def_extensions: extensions,
        ..HandlerContext::default()
    }
}

#[test]
fn test_sync_reindex_response_includes_fields_on_real_write() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("file.cs");
    std::fs::write(&path, "class A {}\n").unwrap();

    let ctx = make_ctx_with_ext(tmp.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "path": "file.cs",
        "edits": [{"search": "class A", "replace": "class BeauChanZ"}],
    }));
    assert!(!result.is_error, "edit should succeed: {}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(v["contentIndexUpdated"], json!(true),
        "contentIndexUpdated must be true after a real write to an in-scope file");
    assert_eq!(v["defIndexUpdated"], json!(false),
        "defIndexUpdated must be false when ctx has no def_index");
    assert!(v["reindexElapsedMs"].is_string(),
        "reindexElapsedMs must be present (string with 2 decimals)");
    // Verify the index actually contains the new token.
    let idx = ctx.index.read().unwrap();
    assert!(idx.index.contains_key("beauchanz"),
        "sync reindex must populate inverted index with new tokens");
}

#[cfg(feature = "lang-typescript")]
#[test]
fn test_sync_reindex_updates_excluded_owned_angular_template_outside_server_extensions() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::create_dir_all(root.join(".git/info")).unwrap();
    std::fs::write(root.join(".git/info/exclude"), "external.html\n").unwrap();
    std::fs::write(
        root.join("components.ts"),
        r#"@Component({ selector: 'app-old' })
export class OldComponent {}
@Component({ selector: 'app-new' })
export class NewComponent {}
@Component({ selector: 'app-parent', templateUrl: './external.html' })
export class ParentComponent {}"#,
    )
    .unwrap();
    std::fs::write(root.join("external.html"), "<app-old></app-old>").unwrap();

    let definition_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    let parent = definition_index
        .definitions
        .iter()
        .position(|definition| definition.name == "ParentComponent")
        .unwrap() as u32;
    let generation = definition_index.definition_generation;

    let mut ctx = make_ctx_with_ext(&root, "ts");
    ctx.respect_git_exclude = true;
    ctx.def_index = Some(Arc::new(RwLock::new(definition_index)));
    let result = handle_xray_edit(&ctx, &json!({
        "path": "external.html",
        "edits": [{"search": "app-old", "replace": "app-new"}],
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["reindexStatus"], "completed", "{response}");
    assert_eq!(response["contentIndexUpdated"], false, "{response}");
    assert_eq!(response["defIndexUpdated"], true, "{response}");
    assert_eq!(response["definitionGeneration"], generation + 1, "{response}");

    let definition_index = ctx.def_index.as_ref().unwrap().read().unwrap();
    assert_eq!(definition_index.definition_generation, generation + 1);
    assert_eq!(definition_index.template_children[&parent], vec!["app-new"]);
    assert!(!definition_index.template_parents.contains_key("app-old"));
    assert_eq!(definition_index.template_parents["app-new"], vec![parent]);
}

#[cfg(feature = "lang-typescript")]
#[test]
fn test_sync_reindex_updates_unowned_htm_host_when_definition_index_includes_htm() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(
        root.join("widget.ts"),
        "@Component({ selector: 'app-widget' }) export class WidgetComponent {}\n",
    )
    .unwrap();
    std::fs::write(root.join("page.htm"), "<main>\n  <app-other></app-other>\n</main>\n").unwrap();
    let definition_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts,htm".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    assert!(definition_index.typescript_import_graph().hosts_by_selector.contains_key("app-other"));
    let generation = definition_index.definition_generation;

    let mut ctx = make_ctx_with_ext(&root, "ts,htm");
    ctx.def_extensions = vec!["ts".to_string()];
    ctx.def_index = Some(Arc::new(RwLock::new(definition_index)));
    let result = handle_xray_edit(&ctx, &json!({
        "path": "page.htm",
        "edits": [{"search": "app-other", "replace": "app-widget"}],
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["contentIndexUpdated"], true, "{response}");
    assert_eq!(response["defIndexUpdated"], true, "{response}");
    assert_eq!(response["definitionGeneration"], generation + 1, "{response}");
    let definition_index = ctx.def_index.as_ref().unwrap().read().unwrap();
    let graph = definition_index.typescript_import_graph();
    assert!(!graph.hosts_by_selector.contains_key("app-other"));
    assert_eq!(graph.hosts_by_selector["app-widget"].iter().map(|&(_, line)| line).collect::<Vec<_>>(), vec![2]);
}

#[cfg(feature = "lang-typescript")]
#[test]
fn test_sync_reindex_reports_pending_after_two_definition_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let path = root.join("component.ts");
    std::fs::write(
        &path,
        "@Component({ selector: 'app-old' }) export class Component {}",
    )
    .unwrap();
    let definition_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    let generation = definition_index.definition_generation;
    let definition_index = Arc::new(RwLock::new(definition_index));
    let input_key = crate::definitions::definition_input_key(&path);
    let hook_index = Arc::clone(&definition_index);
    let on_release: Arc<dyn Fn(usize) + Send + Sync> = Arc::new(move |round| {
        let mut index = hook_index.write().unwrap();
        let fingerprint = index.input_fingerprints.get_mut(&input_key).unwrap();
        fingerprint.modified_nanos = fingerprint
            .modified_nanos
            .saturating_add(round as u128 + 1);
    });
    let hook = Arc::new(
        crate::mcp::watcher::DefinitionUpdateBeforeWriteHook::with_action(
            &path,
            vec![1, 1],
            on_release,
        ),
    );
    crate::mcp::watcher::install_definition_update_before_write_hook(hook);

    let mut ctx = make_ctx_with_ext(&root, "ts");
    ctx.def_index = Some(Arc::clone(&definition_index));
    let result = handle_xray_edit(&ctx, &json!({
        "path": "component.ts",
        "edits": [{"search": "app-old", "replace": "app-new"}],
    }));
    crate::mcp::watcher::remove_definition_update_before_write_hook(&path);

    assert!(!result.is_error, "{}", result.content[0].text);
    let response: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["reindexStatus"], "pending", "{response}");
    assert_eq!(response["contentIndexUpdated"], true, "{response}");
    assert_eq!(response["defIndexUpdated"], false, "{response}");
    assert_eq!(response["definitionGeneration"], generation, "{response}");
    assert!(response["reindexWarning"]
        .as_str()
        .is_some_and(|warning| warning.contains("changed during both sync attempts")));

    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.definition_generation, generation);
    assert!(definition_index.selector_index.contains_key("app-old"));
    assert!(!definition_index.selector_index.contains_key("app-new"));
    assert!(std::fs::read_to_string(path).unwrap().contains("app-new"));
}

#[cfg(feature = "lang-typescript")]
#[test]
fn test_multi_sync_reindex_applies_stable_peer_after_two_definition_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let busy_path = root.join("busy.ts");
    let stable_path = root.join("stable.ts");
    std::fs::write(
        &busy_path,
        "@Component({ selector: 'app-busy-old' }) export class Busy {}",
    )
    .unwrap();
    std::fs::write(
        &stable_path,
        "@Component({ selector: 'app-stable-old' }) export class Stable {}",
    )
    .unwrap();
    let definition_index = Arc::new(RwLock::new(
        crate::definitions::build_definition_index(
            &crate::definitions::DefIndexArgs {
                dir: root.to_string_lossy().to_string(),
                ext: "ts".to_string(),
                threads: 1,
                respect_git_exclude: false,
            },
        ),
    ));
    let generation = definition_index.read().unwrap().definition_generation;
    let input_key = crate::definitions::definition_input_key(&busy_path);
    let hook_index = Arc::clone(&definition_index);
    let on_release: Arc<dyn Fn(usize) + Send + Sync> = Arc::new(move |round| {
        let mut index = hook_index.write().unwrap();
        let fingerprint = index.input_fingerprints.get_mut(&input_key).unwrap();
        fingerprint.modified_nanos = fingerprint
            .modified_nanos
            .saturating_add(round as u128 + 1);
    });
    let hook = Arc::new(
        crate::mcp::watcher::DefinitionUpdateBeforeWriteHook::with_action(
            &busy_path,
            vec![1, 1],
            on_release,
        ),
    );
    crate::mcp::watcher::install_definition_update_before_write_hook(hook);
    let mut ctx = make_ctx_with_ext(&root, "ts");
    ctx.def_index = Some(Arc::clone(&definition_index));

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["busy.ts", "stable.ts"],
        "edits": [{"search": "-old", "replace": "-new"}],
    }));
    crate::mcp::watcher::remove_definition_update_before_write_hook(&busy_path);

    assert!(!result.is_error, "{}", result.content[0].text);
    let response: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    let results = response["results"].as_array().unwrap();
    assert_eq!(results[0]["path"], "busy.ts");
    assert_eq!(results[0]["reindexStatus"], "pending", "{response}");
    assert_eq!(results[0]["defIndexUpdated"], false, "{response}");
    assert_eq!(results[1]["path"], "stable.ts");
    assert_eq!(results[1]["reindexStatus"], "completed", "{response}");
    assert_eq!(results[1]["defIndexUpdated"], true, "{response}");
    assert_eq!(
        response["summary"]["definitionGeneration"],
        generation + 1
    );
    assert!(response["summary"]["reindexWarning"]
        .as_str()
        .is_some_and(|warning| warning.contains("changed during both sync attempts")));

    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.definition_generation, generation + 1);
    assert!(definition_index.selector_index.contains_key("app-busy-old"));
    assert!(!definition_index.selector_index.contains_key("app-busy-new"));
    assert!(!definition_index.selector_index.contains_key("app-stable-old"));
    assert!(definition_index.selector_index.contains_key("app-stable-new"));
}

#[cfg(feature = "lang-typescript")]
#[test]
fn test_multi_sync_reindex_reports_stable_and_pending_definition_paths_separately() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let busy_path = root.join("busy.ts");
    let stable_path = root.join("stable.ts");
    std::fs::write(
        &busy_path,
        "@Component({ selector: 'app-busy-old' }) export class Busy {}",
    )
    .unwrap();
    std::fs::write(
        &stable_path,
        "@Component({ selector: 'app-stable-old' }) export class Stable {}",
    )
    .unwrap();
    let definition_index = Arc::new(RwLock::new(
        crate::definitions::build_definition_index(
            &crate::definitions::DefIndexArgs {
                dir: root.to_string_lossy().to_string(),
                ext: "ts".to_string(),
                threads: 1,
                respect_git_exclude: false,
            },
        ),
    ));
    let generation = definition_index.read().unwrap().definition_generation;
    crate::definitions::install_definition_source_read_error(
        &busy_path,
        std::io::ErrorKind::WouldBlock,
    );
    let mut ctx = make_ctx_with_ext(&root, "ts");
    ctx.def_index = Some(Arc::clone(&definition_index));

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["busy.ts", "stable.ts"],
        "edits": [{"search": "-old", "replace": "-new"}],
    }));
    crate::definitions::remove_definition_source_read_error(&busy_path);

    assert!(!result.is_error, "{}", result.content[0].text);
    let response: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    let results = response["results"].as_array().unwrap();
    assert_eq!(results[0]["path"], "busy.ts");
    assert_eq!(results[0]["reindexStatus"], "pending", "{response}");
    assert_eq!(results[0]["defIndexUpdated"], false, "{response}");
    assert_eq!(results[1]["path"], "stable.ts");
    assert_eq!(results[1]["reindexStatus"], "completed", "{response}");
    assert_eq!(results[1]["defIndexUpdated"], true, "{response}");
    assert_eq!(
        response["summary"]["definitionGeneration"],
        generation + 1
    );
    assert!(response["summary"]["reindexWarning"]
        .as_str()
        .is_some_and(|warning| warning.contains("changed during both sync attempts")));

    let definition_index = definition_index.read().unwrap();
    assert_eq!(definition_index.definition_generation, generation + 1);
    assert!(definition_index.selector_index.contains_key("app-busy-old"));
    assert!(!definition_index.selector_index.contains_key("app-busy-new"));
    assert!(!definition_index.selector_index.contains_key("app-stable-old"));
    assert!(definition_index.selector_index.contains_key("app-stable-new"));
}
#[test]
fn test_sync_reindex_dry_run_omits_reindex_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("file.cs");
    std::fs::write(&path, "class DryRunFoo {}\n").unwrap();

    let ctx = make_ctx_with_ext(tmp.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "path": "file.cs",
        "dryRun": true,
        "edits": [{"search": "DryRunFoo", "replace": "DryRunBar"}],
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert!(v.get("contentIndexUpdated").is_none(),
        "dryRun must NOT add contentIndexUpdated");
    assert!(v.get("defIndexUpdated").is_none(),
        "dryRun must NOT add defIndexUpdated");
    assert!(v.get("fileListInvalidated").is_none(),
        "dryRun must NOT add fileListInvalidated");
    assert!(v.get("reindexElapsedMs").is_none(),
        "dryRun must NOT add reindexElapsedMs");
    assert!(v.get("skippedReason").is_none(),
        "dryRun must NOT add skippedReason");
    // And the file must not have been modified.
    let actual = std::fs::read_to_string(&path).unwrap();
    assert!(actual.contains("DryRunFoo"), "dryRun must not write to disk");
}

#[test]
fn test_sync_reindex_skips_gitignored_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::write(root.join(".gitignore"), "ignored/\n").unwrap();
    std::fs::create_dir(root.join("ignored")).unwrap();

    let mut ctx = make_ctx_with_ext(&root, "cs");
    ctx.def_index = Some(Arc::new(RwLock::new(
        crate::definitions::DefinitionIndex::default(),
    )));

    let result = handle_xray_edit(&ctx, &json!({
        "path": "ignored/fixture.cs",
        "operations": [{"startLine": 1, "endLine": 0, "content": "class IgnoredFixture {}\n"}],
    }));
    assert!(!result.is_error, "write failed: {}", result.content[0].text);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(response["writeStatus"], json!("committed"));
    assert_eq!(response["reindexStatus"], json!("skipped"));
    assert_eq!(response["reindexSkipReason"], json!("ignoredByIndexRules"));
    assert_eq!(response["contentIndexUpdated"], json!(false));
    assert_eq!(response["defIndexUpdated"], json!(false));
    assert_eq!(response["fileListInvalidated"], json!(false));
    assert!(root.join("ignored/fixture.cs").exists());
    assert_eq!(ctx.index.read().unwrap().live_file_count(), 0);
    assert_eq!(ctx.def_index.as_ref().unwrap().read().unwrap().live_file_count(), 0);
}


#[test]
fn test_sync_reindex_hidden_file_updates_definitions_only() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::create_dir(root.join(".generated")).unwrap();

    let mut ctx = make_ctx_with_ext(&root, "cs");
    ctx.def_index = Some(Arc::new(RwLock::new(
        crate::definitions::DefinitionIndex::default(),
    )));

    let result = handle_xray_edit(&ctx, &json!({
        "path": ".generated/fixture.cs",
        "operations": [{"startLine": 1, "endLine": 0, "content": "class HiddenDefinition {}\n"}],
    }));
    assert!(!result.is_error, "write failed: {}", result.content[0].text);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(response["reindexStatus"], json!("completed"));
    assert_eq!(response["contentIndexUpdated"], json!(false));
    assert_eq!(response["defIndexUpdated"], json!(true));
    assert_eq!(response["fileListInvalidated"], json!(false));
    assert_eq!(ctx.index.read().unwrap().live_file_count(), 0);
    let definitions = ctx.def_index.as_ref().unwrap().read().unwrap();
    assert_eq!(definitions.live_file_count(), 1);
    assert!(definitions.name_index.contains_key("hiddendefinition"));
}

#[test]
fn test_sync_reindex_honors_gitignore_negation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::write(root.join(".gitignore"), "*.cs\n!keep.cs\n").unwrap();

    let ctx = make_ctx_with_ext(&root, "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "path": "keep.cs",
        "operations": [{"startLine": 1, "endLine": 0, "content": "class KeptByNegation {}\n"}],
    }));
    assert!(!result.is_error, "write failed: {}", result.content[0].text);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(response["reindexStatus"], json!("completed"));
    assert_eq!(response["contentIndexUpdated"], json!(true));
    assert_eq!(response["fileListInvalidated"], json!(true));
    assert_eq!(ctx.index.read().unwrap().live_file_count(), 1);
}


#[test]
fn test_sync_reindex_respects_git_exclude_setting() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::create_dir_all(root.join(".git/info")).unwrap();
    std::fs::write(root.join(".git/info/exclude"), "excluded-*.cs\n").unwrap();

    let included_ctx = make_ctx_with_ext(&root, "cs");
    let included = handle_xray_edit(&included_ctx, &json!({
        "path": "excluded-off.cs",
        "operations": [{"startLine": 1, "endLine": 0, "content": "class IncludedByDefault {}\n"}],
    }));
    assert!(!included.is_error);
    let included_response: serde_json::Value =
        serde_json::from_str(&included.content[0].text).unwrap();
    assert_eq!(included_response["reindexStatus"], json!("completed"));
    assert_eq!(included_ctx.index.read().unwrap().live_file_count(), 1);

    let mut excluded_ctx = make_ctx_with_ext(&root, "cs");
    excluded_ctx.respect_git_exclude = true;
    let excluded = handle_xray_edit(&excluded_ctx, &json!({
        "path": "excluded-on.cs",
        "operations": [{"startLine": 1, "endLine": 0, "content": "class ExcludedWhenEnabled {}\n"}],
    }));
    assert!(!excluded.is_error);
    let excluded_response: serde_json::Value =
        serde_json::from_str(&excluded.content[0].text).unwrap();
    assert_eq!(excluded_response["reindexStatus"], json!("skipped"));
    assert_eq!(excluded_response["reindexSkipReason"], json!("ignoredByIndexRules"));
    assert_eq!(excluded_ctx.index.read().unwrap().live_file_count(), 0);
}


#[test]
fn test_sync_reindex_file_created_invalidates_file_list() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx_with_ext(tmp.path(), "cs");

    // HandlerContext::default() initializes file_index_dirty=true (means "needs initial scan").
    // Reset to false so we can observe whether the edit handler explicitly sets it back to true.
    ctx.file_index_dirty.store(false, std::sync::atomic::Ordering::Relaxed);

    // Edit a non-existent file — handler treats this as create.
    let result = handle_xray_edit(&ctx, &json!({
        "path": "new_file.cs",
        "operations": [{"startLine": 1, "endLine": 0, "content": "class CreatedZ {}\n"}],
    }));
    assert!(!result.is_error, "create-via-edit should succeed: {}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(v["fileCreated"], json!(true), "fileCreated must be true for new files");
    assert_eq!(v["fileListInvalidated"], json!(true),
        "fileListInvalidated must be true when a new file is created");
    assert!(ctx.file_index_dirty.load(std::sync::atomic::Ordering::Relaxed),
        "file_index_dirty atomic flag must be set to true");
}

#[cfg(windows)]
#[test]
fn test_sync_reindex_case_variant_path_reuses_and_removes_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let mut ctx = make_ctx_with_ext(&root, "cs");
    ctx.def_index = Some(Arc::new(RwLock::new(
        crate::definitions::DefinitionIndex::default(),
    )));

    let path = root.join("CaseVariant.cs");
    let create = handle_xray_edit(&ctx, &json!({
        "path": path,
        "operations": [{
            "startLine": 1,
            "endLine": 0,
            "content": "class OriginalCaseVariant {}\n"
        }],
    }));
    assert!(!create.is_error, "create failed: {}", create.content[0].text);

    let case_variant = std::path::PathBuf::from(path.to_string_lossy().to_ascii_lowercase());
    let update = handle_xray_edit(&ctx, &json!({
        "path": case_variant,
        "edits": [{"search": "OriginalCaseVariant", "replace": "ChangedCaseVariant"}],
    }));
    assert!(!update.is_error, "update failed: {}", update.content[0].text);

    {
        let content = ctx.index.read().unwrap();
        assert_eq!(content.live_file_count(), 1);
        assert_eq!(content.files.iter().filter(|path| !path.is_empty()).count(), 1);
        assert!(content.index.contains_key("changedcasevariant"));
        assert!(!content.index.contains_key("originalcasevariant"));
    }
    {
        let definitions = ctx.def_index.as_ref().unwrap().read().unwrap();
        assert_eq!(definitions.live_file_count(), 1);
        assert!(definitions.name_index.contains_key("changedcasevariant"));
        assert!(!definitions.name_index.contains_key("originalcasevariant"));
    }

    std::fs::remove_file(&path).unwrap();
    crate::mcp::watcher::reindex_paths_sync(
        &ctx.index,
        &ctx.def_index,
        &[],
        &[path],
        &["cs".to_string()],
    );

    assert_eq!(ctx.index.read().unwrap().live_file_count(), 0);
    let definitions = ctx.def_index.as_ref().unwrap().read().unwrap();
    assert_eq!(definitions.live_file_count(), 0);
    assert!(!definitions.name_index.contains_key("changedcasevariant"));
}


#[test]
fn test_sync_reindex_existing_file_does_not_invalidate_file_list() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("existing.cs");
    std::fs::write(&path, "class ExistingY {}\n").unwrap();

    let ctx = make_ctx_with_ext(tmp.path(), "cs");
    // Reset to false — see comment in test_sync_reindex_file_created_invalidates_file_list.
    ctx.file_index_dirty.store(false, std::sync::atomic::Ordering::Relaxed);
    let result = handle_xray_edit(&ctx, &json!({
        "path": "existing.cs",
        "edits": [{"search": "ExistingY", "replace": "ChangedY"}],
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert!(v.get("fileCreated").is_none(),
        "fileCreated must NOT be present for existing files");
    assert_eq!(v["fileListInvalidated"], json!(false),
        "fileListInvalidated must be false when only existing files are modified");
    assert!(!ctx.file_index_dirty.load(std::sync::atomic::Ordering::Relaxed),
        "file_index_dirty must NOT be set for pure-edit (no creation)");
}

#[test]
fn test_sync_reindex_extension_not_indexed_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("notes.txt");
    std::fs::write(&path, "plain text\n").unwrap();

    // server_ext=cs but we're editing a .txt file — must skip with extensionNotIndexed.
    let ctx = make_ctx_with_ext(tmp.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "path": "notes.txt",
        "edits": [{"search": "plain", "replace": "updated"}],
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(v["contentIndexUpdated"], json!(false));
    assert_eq!(v["defIndexUpdated"], json!(false));
    assert_eq!(v["skippedReason"], json!("extensionNotIndexed"));
    // And the index must remain empty (no token leakage from out-of-scope files).
    let idx = ctx.index.read().unwrap();
    assert!(idx.index.is_empty(), "index must remain empty for extensionNotIndexed file");
    // But the file MUST still be written (edit should succeed).
    let actual = std::fs::read_to_string(&path).unwrap();
    assert_eq!(actual, "updated text\n", "the edit itself must still apply");
}

#[cfg(feature = "lang-typescript")]
#[test]
fn test_sync_reindex_unowned_html_reports_extension_not_indexed() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("unowned.html");
    std::fs::write(&path, "<app-old></app-old>\n").unwrap();

    let mut ctx = make_ctx_with_ext(temp.path(), "ts");
    ctx.def_index = Some(Arc::new(RwLock::new(
        crate::definitions::DefinitionIndex::default(),
    )));
    let result = handle_xray_edit(&ctx, &json!({
        "path": "unowned.html",
        "edits": [{"search": "app-old", "replace": "app-new"}],
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    let response: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["reindexStatus"], "skipped", "{response}");
    assert_eq!(response["reindexSkipReason"], "extensionNotIndexed", "{response}");
    assert_eq!(response["contentIndexUpdated"], false, "{response}");
    assert_eq!(response["defIndexUpdated"], false, "{response}");
    assert!(ctx
        .def_index
        .as_ref()
        .unwrap()
        .read()
        .unwrap()
        .template_owners
        .is_empty());
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "<app-new></app-new>\n"
    );
}

#[cfg(feature = "lang-typescript")]
#[test]
fn test_sync_reindex_excluded_unowned_html_reports_extension_not_indexed() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::create_dir_all(root.join(".git/info")).unwrap();
    std::fs::write(root.join(".git/info/exclude"), "unowned.html\n").unwrap();
    let path = root.join("unowned.html");
    std::fs::write(&path, "<app-old></app-old>\n").unwrap();

    let mut ctx = make_ctx_with_ext(&root, "ts");
    ctx.respect_git_exclude = true;
    ctx.def_index = Some(Arc::new(RwLock::new(
        crate::definitions::DefinitionIndex::default(),
    )));
    let result = handle_xray_edit(&ctx, &json!({
        "path": "unowned.html",
        "edits": [{"search": "app-old", "replace": "app-new"}],
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    let response: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["reindexStatus"], "skipped", "{response}");
    assert_eq!(response["reindexSkipReason"], "extensionNotIndexed", "{response}");
    assert_eq!(response["contentIndexUpdated"], false, "{response}");
    assert_eq!(response["defIndexUpdated"], false, "{response}");
}

#[cfg(feature = "lang-typescript")]
#[test]
fn test_sync_reindex_owned_html_with_poisoned_def_index_reports_warning() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(
        root.join("component.ts"),
        "@Component({ selector: 'app-parent', templateUrl: './external.html' }) export class Component {}",
    )
    .unwrap();
    std::fs::write(root.join("external.html"), "<app-old></app-old>").unwrap();
    let definition_index = Arc::new(RwLock::new(
        crate::definitions::build_definition_index(
            &crate::definitions::DefIndexArgs {
                dir: root.to_string_lossy().to_string(),
                ext: "ts".to_string(),
                threads: 1,
                respect_git_exclude: false,
            },
        ),
    ));
    let poison_index = Arc::clone(&definition_index);
    let _ = std::thread::spawn(move || {
        let _guard = poison_index.write().unwrap();
        panic!("poison definition index for response contract test");
    })
    .join();

    let mut ctx = make_ctx_with_ext(&root, "ts");
    ctx.def_index = Some(definition_index);
    let result = handle_xray_edit(&ctx, &json!({
        "path": "external.html",
        "edits": [{"search": "app-old", "replace": "app-new"}],
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    let response: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["reindexStatus"], "completed", "{response}");
    assert_eq!(response["contentIndexUpdated"], false, "{response}");
    assert_eq!(response["defIndexUpdated"], false, "{response}");
    assert!(response.get("reindexSkipReason").is_none(), "{response}");
    assert!(response["reindexWarning"]
        .as_str()
        .is_some_and(|warning| warning.contains("poisoned")));
}

#[test]
fn test_sync_reindex_outside_server_dir_is_skipped() {
    let server_root = tempfile::tempdir().unwrap();
    let outside_root = tempfile::tempdir().unwrap();
    let outside_path = outside_root.path().join("alien.cs");
    std::fs::write(&outside_path, "class AlienZ {}\n").unwrap();

    // server_ext matches BUT file lives outside server_dir — must skip with outsideServerDir.
    let ctx = make_ctx_with_ext(server_root.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "path": outside_path.to_string_lossy(),
        "edits": [{"search": "AlienZ", "replace": "NeighborZ"}],
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(v["contentIndexUpdated"], json!(false));
    assert_eq!(v["skippedReason"], json!("outsideServerDir"),
        "files outside server --dir must NOT be sync-indexed (would pollute scope)");
    let idx = ctx.index.read().unwrap();
    assert!(idx.index.is_empty(), "server index must remain empty for outside-server-dir edits");
}

// ─── writeStatus + reindexStatus disambiguation (2026-05-06) ─────────
//
// These tests pin the contract that the new top-level fields cannot be
// confused for write-failure signals. They also lock in the backward-compat
// requirement: every place where the legacy `skippedReason` was previously
// emitted MUST still emit it (carrying the same value), so existing parsers
// continue to work unchanged. New parsers should consume
// `reindexStatus` + `reindexSkipReason` instead.

#[test]
fn test_write_status_committed_for_in_scope_edit() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("in_scope.cs");
    std::fs::write(&path, "class InScope {}\n").unwrap();

    let ctx = make_ctx_with_ext(tmp.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "path": "in_scope.cs",
        "edits": [{"search": "InScope", "replace": "Renamed"}],
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(v["writeStatus"], json!("committed"),
        "writeStatus must be 'committed' on a successful real write");
    assert_eq!(v["reindexStatus"], json!("completed"),
        "reindexStatus must be 'completed' when the file is in indexing scope");
    assert!(v.get("reindexSkipReason").is_none(),
        "reindexSkipReason must be ABSENT when reindexStatus='completed'");
    assert!(v.get("skippedReason").is_none(),
        "deprecated skippedReason must also be absent when reindex completed");
}

#[test]
fn test_write_status_committed_with_skipped_reindex_outside_server_dir() {
    let server_root = tempfile::tempdir().unwrap();
    let outside_root = tempfile::tempdir().unwrap();
    let outside_path = outside_root.path().join("alien.cs");
    std::fs::write(&outside_path, "class AlienW {}\n").unwrap();

    let ctx = make_ctx_with_ext(server_root.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "path": outside_path.to_string_lossy(),
        "edits": [{"search": "AlienW", "replace": "NeighborW"}],
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Write succeeded — this is the whole point: out-of-scope ≠ failed write.
    assert_eq!(v["writeStatus"], json!("committed"),
        "writeStatus MUST be 'committed' even when the file lives outside server --dir; \
         the bytes always landed on disk");
    assert_eq!(v["reindexStatus"], json!("skipped"),
        "reindexStatus must be 'skipped' for out-of-scope files");
    assert_eq!(v["reindexSkipReason"], json!("outsideServerDir"),
        "reindexSkipReason must mirror the classifier verdict");

    // Backward-compat: legacy alias still present, same value.
    assert_eq!(v["skippedReason"], json!("outsideServerDir"),
        "deprecated skippedReason alias must continue to be emitted with the same value \
         so existing consumers keep working");

    // And the file MUST still be on disk with the new content.
    let actual = std::fs::read_to_string(&outside_path).unwrap();
    assert_eq!(actual, "class NeighborW {}\n");
}

#[test]
fn test_write_status_omitted_on_dry_run() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("preview.cs");
    std::fs::write(&path, "class PreviewMe {}\n").unwrap();

    let ctx = make_ctx_with_ext(tmp.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "path": "preview.cs",
        "dryRun": true,
        "edits": [{"search": "PreviewMe", "replace": "NoOp"}],
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    // dryRun is a preview — there is no write to attest to.
    assert!(v.get("writeStatus").is_none(),
        "dryRun MUST NOT emit writeStatus (no write happened)");
    assert!(v.get("reindexStatus").is_none(),
        "dryRun MUST NOT emit reindexStatus (no reindex happened)");
    assert!(v.get("reindexSkipReason").is_none(),
        "dryRun MUST NOT emit reindexSkipReason");
    // Pre-existing contract preserved.
    assert!(v.get("skippedReason").is_none(),
        "dryRun MUST NOT emit deprecated skippedReason either");
}

#[test]
fn test_write_status_multi_file_mixed_per_file() {
    let tmp = tempfile::tempdir().unwrap();
    let cs_file = tmp.path().join("good.cs");
    let txt_file = tmp.path().join("bad.txt");
    std::fs::write(&cs_file, "class MixA {}\n").unwrap();
    std::fs::write(&txt_file, "plain mix\n").unwrap();

    let ctx = make_ctx_with_ext(tmp.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["good.cs", "bad.txt"],
        "edits": [
            {"search": "MixA", "replace": "BetterA", "skipIfNotFound": true},
            {"search": "plain mix", "replace": "fancy mix", "skipIfNotFound": true},
        ],
    }));
    assert!(!result.is_error, "mixed multi-file edit must succeed: {}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let results = v["results"].as_array().expect("results must be array");
    assert_eq!(results.len(), 2);

    let good = results.iter().find(|r| r["path"] == "good.cs").expect("good.cs in results");
    let bad  = results.iter().find(|r| r["path"] == "bad.txt").expect("bad.txt in results");

    // Both files were committed to disk.
    assert_eq!(good["writeStatus"], json!("committed"));
    assert_eq!(bad["writeStatus"], json!("committed"),
        "out-of-scope file in a multi-file batch must still report writeStatus='committed'");

    // But only the in-scope file got reindexed.
    assert_eq!(good["reindexStatus"], json!("completed"));
    assert!(good.get("reindexSkipReason").is_none(),
        "in-scope file must NOT carry reindexSkipReason");

    assert_eq!(bad["reindexStatus"], json!("skipped"));
    assert_eq!(bad["reindexSkipReason"], json!("extensionNotIndexed"));
    // Legacy alias preserved per-file, same value as the new field.
    assert_eq!(bad["skippedReason"], json!("extensionNotIndexed"),
        "deprecated skippedReason alias must still appear on the per-file entry");
}


#[test]
fn test_sync_reindex_multi_file_splits_hidden_definition_scope() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::create_dir(root.join(".generated")).unwrap();
    std::fs::write(root.join("visible.cs"), "class VisibleBefore {}\n").unwrap();
    std::fs::write(root.join(".generated/hidden.cs"), "class HiddenBefore {}\n").unwrap();
    std::fs::write(root.join("visible.json"), "{\"value\":\"Before\"}\n").unwrap();

    let mut ctx = make_ctx_with_ext(&root, "cs,json");
    ctx.def_extensions = vec!["cs".to_string()];
    ctx.def_index = Some(Arc::new(RwLock::new(
        crate::definitions::DefinitionIndex::default(),
    )));
    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["visible.cs", ".generated/hidden.cs", "visible.json"],
        "edits": [{"search": "Before", "replace": "After"}],
    }));
    assert!(!result.is_error, "multi-edit failed: {}", result.content[0].text);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let results = response["results"].as_array().unwrap();
    let visible = results.iter().find(|result| result["path"] == "visible.cs").unwrap();
    let hidden = results.iter().find(|result| result["path"] == ".generated/hidden.cs").unwrap();
    let content_only = results.iter().find(|result| result["path"] == "visible.json").unwrap();

    assert_eq!(visible["contentIndexUpdated"], json!(true));
    assert_eq!(visible["defIndexUpdated"], json!(true));
    assert_eq!(hidden["contentIndexUpdated"], json!(false));
    assert_eq!(hidden["defIndexUpdated"], json!(true));
    assert_eq!(hidden["fileListInvalidated"], json!(false));
    assert_eq!(content_only["contentIndexUpdated"], json!(true));
    assert_eq!(content_only["defIndexUpdated"], json!(false));
    assert_eq!(ctx.index.read().unwrap().live_file_count(), 2);
    let definitions = ctx.def_index.as_ref().unwrap().read().unwrap();
    assert_eq!(definitions.live_file_count(), 2);
    assert!(definitions.name_index.contains_key("visibleafter"));
    assert!(definitions.name_index.contains_key("hiddenafter"));
}


#[test]
fn test_sync_reindex_multi_file_summary_has_reindex_elapsed_ms() {
    let tmp = tempfile::tempdir().unwrap();
    let p1 = tmp.path().join("a.cs");
    let p2 = tmp.path().join("b.cs");
    std::fs::write(&p1, "class MultiA {}\n").unwrap();
    std::fs::write(&p2, "class MultiB {}\n").unwrap();

    let ctx = make_ctx_with_ext(tmp.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["a.cs", "b.cs"],
        "edits": [{"search": "Multi", "replace": "Renamed"}],
    }));
    assert!(!result.is_error, "multi-edit should succeed: {}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert!(v["summary"]["reindexElapsedMs"].is_string(),
        "summary.reindexElapsedMs must be present after a real multi-file write");
    let results = v["results"].as_array().expect("results must be array");
    assert_eq!(results.len(), 2);
    for r in results {
        assert_eq!(r["contentIndexUpdated"], json!(true),
            "each in-scope file must have contentIndexUpdated=true");
        assert_eq!(r["fileListInvalidated"], json!(false),
            "existing files don't invalidate the file list");
    }
    let idx = ctx.index.read().unwrap();
    assert!(idx.index.contains_key("renameda") || idx.index.contains_key("renamedb"),
        "multi-file sync reindex must add new tokens from BOTH files");
}

#[test]
fn test_sync_reindex_multi_file_mixed_skipped_reasons() {
    let tmp = tempfile::tempdir().unwrap();
    let cs_file = tmp.path().join("good.cs");
    let txt_file = tmp.path().join("bad.txt");
    std::fs::write(&cs_file, "class GoodA {}\n").unwrap();
    std::fs::write(&txt_file, "plain\n").unwrap();

    let ctx = make_ctx_with_ext(tmp.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["good.cs", "bad.txt"],
        // Both edits MUST have skipIfNotFound: each edit is applied to BOTH files in the batch,
        // so 'GoodA' isn't in bad.txt and 'plain' isn't in good.cs.
        "edits": [{"search": "GoodA", "replace": "BetterA", "skipIfNotFound": true}, {"search": "plain", "replace": "fancy", "skipIfNotFound": true}],
    }));
    assert!(!result.is_error, "mixed edit should succeed: {}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let results = v["results"].as_array().expect("results must be array");
    assert_eq!(results.len(), 2);

    // Find each file by path and check its outcome
    let good = results.iter().find(|r| r["path"] == "good.cs").expect("good.cs in results");
    let bad  = results.iter().find(|r| r["path"] == "bad.txt").expect("bad.txt in results");
    assert_eq!(good["contentIndexUpdated"], json!(true),
        "in-scope .cs file must be sync-indexed");
    assert_eq!(bad["contentIndexUpdated"], json!(false),
        "out-of-scope .txt file must NOT be sync-indexed");
    assert_eq!(bad["skippedReason"], json!("extensionNotIndexed"));
}

#[test]
fn test_sync_reindex_single_file_invalidates_epoch_when_content_lock_is_poisoned() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("a.cs"), "class A {}\n").unwrap();
    let ctx = make_ctx_with_ext(tmp.path(), "cs");

    let index_clone = ctx.index.clone();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = index_clone.write().unwrap();
        panic!("intentional panic to poison RwLock");
    }));
    assert!(ctx.index.write().is_err(), "Content lock must be poisoned");
    let epoch_before = ctx.index_epoch.load(std::sync::atomic::Ordering::Acquire);

    let result = handle_xray_edit(&ctx, &json!({
        "path": "a.cs",
        "edits": [{"search": "class", "replace": "struct"}],
    }));
    assert!(!result.is_error, "{}", result.content[0].text);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["reindexStatus"], "completed");
    assert_eq!(response["contentIndexUpdated"], false);
    assert!(response["reindexWarning"].is_string(), "{response}");
    assert!(
        ctx.index_epoch.load(std::sync::atomic::Ordering::Acquire) > epoch_before,
        "a successful write must invalidate continuation tokens even when reindexing cannot update the poisoned index",
    );
}

#[test]
fn test_sync_reindex_multi_file_poisoned_content_lock_reports_false() {
    // Pre-fix: `handle_multi_file_edit` set
    // `contentIndexUpdated = true` UNCONDITIONALLY for every non-skipped file
    // — even when the underlying `reindex_paths_sync` call returned
    // `content_lock_poisoned = true` and `content_updated = 0`. The
    // batch-level `summary.reindexWarning` told the caller "the index lock
    // was poisoned, FS watcher will reconcile" but the per-file
    // `contentIndexUpdated: true` told the opposite — caller-side staleness
    // checks (e.g. an immediate follow-up `xray_grep` looking for the new
    // symbol) would trust the per-file telemetry and ignore the warning.
    //
    // Post-fix: per-file `contentIndexUpdated` mirrors the single-file path
    // and is derived from `batch_stats.content_updated > 0`, which is `false`
    // when the lock was poisoned.
    let tmp = tempfile::tempdir().unwrap();
    let f1 = tmp.path().join("a.cs");
    let f2 = tmp.path().join("b.cs");
    std::fs::write(&f1, "class A {}\n").unwrap();
    std::fs::write(&f2, "class B {}\n").unwrap();

    let ctx = make_ctx_with_ext(tmp.path(), "cs");

    // Poison the content-index RwLock — same recipe as
    // `test_process_batch_returns_false_on_poisoned_content_lock` in
    // `watcher_tests.rs`.
    let index_clone = ctx.index.clone();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = index_clone.write().unwrap();
        panic!("intentional panic to poison RwLock");
    }));
    assert!(ctx.index.write().is_err(), "Content lock must be poisoned");
    let epoch_before = ctx.index_epoch.load(std::sync::atomic::Ordering::Acquire);

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["a.cs", "b.cs"],
        "edits": [{"search": "class", "replace": "struct"}],
    }));
    assert!(
        !result.is_error,
        "Multi-file edit must still return success even when index lock is poisoned (writes succeeded; only the post-write reindex failed): {}",
        result.content[0].text
    );
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Batch-level warning must surface the lock-poison condition.
    assert!(
        v["summary"]["reindexWarning"].is_string(),
        "summary.reindexWarning must be present when lock is poisoned, got: {}",
        v["summary"]
    );

    // Per-file telemetry must NOT lie about the index state.
    let results = v["results"].as_array().expect("results must be array");
    assert_eq!(results.len(), 2);
    for entry in results {
        assert_eq!(
            entry["contentIndexUpdated"], json!(false),
            "Poisoned content lock → per-file contentIndexUpdated must be false, got: {}",
            entry
        );
    }
    assert!(
        ctx.index_epoch.load(std::sync::atomic::Ordering::Acquire) > epoch_before,
        "a successful write batch must invalidate continuation tokens even when reindexing cannot update the poisoned index",
    );
}

#[test]
fn test_sync_reindex_multi_file_dry_run_omits_index_telemetry() {
    // Regression guard: the dry-run path doesn't touch the index, so per-file
    // `contentIndexUpdated` / `defIndexUpdated` / `fileListInvalidated` MUST
    // NOT be emitted at all (mirrors single-file dry-run behaviour). Pre-fix
    // this happened to work because the "always true" branch was inside
    // `if !dry_run`, but the new derived-from-batch logic must preserve it.
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("a.cs"), "class A {}\n").unwrap();
    std::fs::write(tmp.path().join("b.cs"), "class B {}\n").unwrap();

    let ctx = make_ctx_with_ext(tmp.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["a.cs", "b.cs"],
        "edits": [{"search": "class", "replace": "struct"}],
        "dryRun": true,
    }));
    assert!(!result.is_error, "dry-run must succeed: {}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let results = v["results"].as_array().expect("results array");
    for entry in results {
        assert!(
            entry.get("contentIndexUpdated").is_none(),
            "dry-run must NOT emit contentIndexUpdated, got: {}",
            entry
        );
        assert!(
            entry.get("defIndexUpdated").is_none(),
            "dry-run must NOT emit defIndexUpdated, got: {}",
            entry
        );
        // 2026-05-06 mutation guard: the new write/reindex status fields are
        // ALSO gated by `if !dry_run` in the multi-file path. If a future
        // refactor moves any of these assignments outside that gate, dry-run
        // would lie about a write that never happened. Pin the contract
        // per-file so the regression cannot pass review.
        assert!(
            entry.get("writeStatus").is_none(),
            "dry-run must NOT emit writeStatus per file, got: {}",
            entry
        );
        assert!(
            entry.get("reindexStatus").is_none(),
            "dry-run must NOT emit reindexStatus per file, got: {}",
            entry
        );
        assert!(
            entry.get("reindexSkipReason").is_none(),
            "dry-run must NOT emit reindexSkipReason per file, got: {}",
            entry
        );
        assert!(
            entry.get("skippedReason").is_none(),
            "dry-run must NOT emit deprecated skippedReason per file, got: {}",
            entry
        );
    }
}

#[test]
fn test_sync_reindex_concurrent_edit_and_grep_no_deadlock() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("hot.cs");
    std::fs::write(&path, "class HotZeroX {}\n").unwrap();

    let ctx = Arc::new(make_ctx_with_ext(tmp.path(), "cs"));

    // First call to populate the index.
    let warmup = handle_xray_edit(&ctx, &json!({
        "path": "hot.cs",
        "edits": [{"search": "HotZeroX", "replace": "HotOneX"}],
    }));
    assert!(!warmup.is_error);

    let edits_done = Arc::new(AtomicUsize::new(0));
    let reads_done = Arc::new(AtomicUsize::new(0));
    const ROUNDS: usize = 20;

    // Thread A: hammer xray_edit (writes + sync reindex).
    let ctx_a = Arc::clone(&ctx);
    let edits_a = Arc::clone(&edits_done);
    let edit_thread = thread::spawn(move || {
        for i in 0..ROUNDS {
            let needle = format!("HotIter{}X", i);
            let replacement = format!("HotIter{}X", i + 1);
            let r = handle_xray_edit(&ctx_a, &json!({
                "path": "hot.cs",
                "edits": [{"search": "HotOneX", "replace": &needle, "skipIfNotFound": true},
                          {"search": &needle, "replace": &replacement, "skipIfNotFound": true}],
            }));
            assert!(!r.is_error, "edit iter {} should not error: {}", i, r.content[0].text);
            edits_a.fetch_add(1, Ordering::Relaxed);
        }
    });

    // Thread B: hammer xray_grep (reads index repeatedly while A is writing).
    let ctx_b = Arc::clone(&ctx);
    let reads_b = Arc::clone(&reads_done);
    let grep_thread = thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            // We don't care what comes back — only that the lock isn't deadlocked.
            let _ = crate::mcp::handlers::grep::handle_xray_grep(&ctx_b, &json!({
                "terms": "HotOneX",
                "countOnly": true,
            }));
            reads_b.fetch_add(1, Ordering::Relaxed);
            if reads_b.load(Ordering::Relaxed) > 200 { break; }
            thread::sleep(Duration::from_millis(1));
        }
    });

    // 5-second hard deadline — if we deadlock, this hangs and the test runner kills it.
    let edit_join = edit_thread.join();
    let grep_join = grep_thread.join();
    assert!(edit_join.is_ok(), "edit thread panicked");
    assert!(grep_join.is_ok(), "grep thread panicked");
    assert_eq!(edits_done.load(Ordering::Relaxed), ROUNDS,
        "all {} edits must complete (no deadlock)", ROUNDS);
    assert!(reads_done.load(Ordering::Relaxed) > 0,
        "grep thread must have made at least one read (no deadlock)");
}

#[test]
fn test_edit_search_time_ms_excludes_reindex() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("timing.cs");
    std::fs::write(&path, "class TimingA {}\n").unwrap();

    let ctx = make_ctx_with_ext(tmp.path(), "cs");
    let result = handle_xray_edit(&ctx, &json!({
        "path": "timing.cs",
        "edits": [{"search": "TimingA", "replace": "TimingB"}],
    }));
    assert!(!result.is_error, "edit should succeed: {}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    // searchTimeMs must be present in summary and be a non-negative number
    let search_ms = v["summary"]["searchTimeMs"].as_f64()
        .expect("summary.searchTimeMs must be a number");
    assert!(search_ms >= 0.0, "searchTimeMs must be non-negative");

    // reindexElapsedMs must be present (string with 2 decimals)
    let reindex_str = v["reindexElapsedMs"].as_str()
        .expect("reindexElapsedMs must be present as a string");
    let reindex_ms: f64 = reindex_str.parse()
        .expect("reindexElapsedMs must be parseable as f64");
    assert!(reindex_ms >= 0.0, "reindexElapsedMs must be non-negative");

    // searchTimeMs should be small (edit-only, no reindex) — at most a few hundred ms
    // on any machine. This is a sanity check, not a perf gate.
    assert!(search_ms < 5000.0,
        "searchTimeMs ({:.2}) should be well under 5s for a trivial edit", search_ms);
}


// ─────────────────────────────────────────────────────────────────────
// Symlink-aware regression test for `classify_for_sync_reindex`.
//
// Bug: classify_for_sync_reindex used to canonicalize the file path before
// comparing it against canonical_server_dir. For a symlinked subdirectory
// like `<root>/personal -> D:\Personal`, canonicalize resolved the file's
// path to `D:\Personal\foo.md`, which does NOT start with `<root>`, so the
// helper returned `Some("outsideServerDir")` and the sync-reindex was
// silently skipped — leaving xray_grep stale until the FS-watcher caught up.
// After the fix, the helper uses `is_path_within`, which performs a logical
// comparison first (matching `WalkBuilder::follow_links`), and the file is
// correctly recognized as belonging to the workspace.
// ─────────────────────────────────────────────────────────────────────

#[test]
fn test_classify_for_sync_reindex_through_symlinked_subdir() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let external = tmp.path().join("external");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    std::fs::write(external.join("foo.md"), "# external").unwrap();

    // root/personal -> external
    #[cfg(windows)]
    if !crate::try_test_dir_symlink(&external, root.join("personal")) {
        return;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&external, root.join("personal")).unwrap();

    let canonical_server_dir = root.to_string_lossy().to_string();
    let extensions: Vec<String> = vec!["md".to_string()];
    let resolved = root.join("personal").join("foo.md");

    let scope = classify_for_sync_reindex(&canonical_server_dir, &extensions, &resolved, false);
    assert_eq!(
        scope,
        SyncReindexScope::Both,
        "File in symlinked subdir must NOT be classified as outsideServerDir. \
         Got scope: {:?}, resolved={}, server_dir={}",
        scope, resolved.display(), canonical_server_dir
    );
}


#[track_caller]
fn create_test_file_symlink(target: &std::path::Path, link: &std::path::Path) -> bool {
    #[cfg(windows)]
    return crate::test_symlinks::created(
        std::os::windows::fs::symlink_file(target, link), target, link, crate::test_symlinks::required(),
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).unwrap();
        true
    }
    #[cfg(not(any(unix, windows)))]
    false
}


#[track_caller]
fn create_test_dir_symlink(target: &std::path::Path, link: &std::path::Path) -> bool {
    #[cfg(windows)]
    return crate::try_test_dir_symlink(target, link);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).unwrap();
        true
    }
    #[cfg(not(any(unix, windows)))]
    false
}

#[test]
fn test_file_symlink_edit_preserves_link_and_updates_target() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let target = root.join("target.txt");
    let link = root.join("alias.txt");
    std::fs::write(&target, "before\n").unwrap();
    if !create_test_file_symlink(&target, &link) {
        return;
    }
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "path": "alias.txt",
        "edits": [{ "search": "before", "replace": "after" }],
    }));

    assert!(!result.is_error, "symlink edit should succeed: {}", result.content[0].text);
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "after\n");
    assert_eq!(std::fs::read_to_string(&link).unwrap(), "after\n");
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["symlinkFollowed"], true);
}


#[test]
fn test_file_symlink_edit_reindexes_logical_path() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let external = tmp.path().join("external");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    let root = crate::canonicalize_test_root(&root);
    let external = crate::canonicalize_test_root(&external);
    let target = external.join("target.cs");
    let link = root.join("alias.cs");
    std::fs::write(&target, "class BeforeIdentity {}\n").unwrap();
    if !create_test_file_symlink(&target, &link) {
        return;
    }
    let ctx = make_ctx_with_ext(&root, "cs");

    let result = handle_xray_edit(&ctx, &json!({
        "path": "alias.cs",
        "edits": [{ "search": "BeforeIdentity", "replace": "AfterIdentity" }],
    }));

    assert!(!result.is_error, "symlink edit should succeed: {}", result.content[0].text);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["contentIndexUpdated"], true);
    let logical = crate::clean_path(&link.to_string_lossy());
    let physical = crate::clean_path(&target.to_string_lossy());
    #[cfg(windows)]
    let logical = logical.to_lowercase();
    #[cfg(windows)]
    let physical = physical.to_lowercase();
    let logical = PathBuf::from(logical);
    let physical = PathBuf::from(physical);
    let index = ctx.index.read().unwrap();
    assert!(index.path_to_id.as_ref().unwrap().contains_key(&logical));
    assert!(!index.path_to_id.as_ref().unwrap().contains_key(&physical));
    assert!(index.index.contains_key("afteridentity"));
}

#[test]
fn test_dangling_file_symlink_is_rejected_without_replacing_link() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let missing = root.join("missing.txt");
    let link = root.join("alias.txt");
    if !create_test_file_symlink(&missing, &link) {
        return;
    }
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "path": "alias.txt",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "created" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("dangling symbolic link"));
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert!(!missing.exists());
}

#[test]
fn test_hard_link_edit_requires_explicit_break_opt_in() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let target = root.join("target.txt");
    let alias = root.join("alias.txt");
    std::fs::write(&target, "before\n").unwrap();
    std::fs::hard_link(&target, &alias).unwrap();
    let ctx = make_ctx(&root);

    let rejected = handle_xray_edit(&ctx, &json!({
        "path": "alias.txt",
        "edits": [{ "search": "before", "replace": "after" }],
    }));
    assert!(rejected.is_error);
    assert!(
        rejected.content[0].text.contains("hard links"),
        "unexpected rejection: {}",
        rejected.content[0].text,
    );
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "before\n");
    assert_eq!(std::fs::read_to_string(&alias).unwrap(), "before\n");

    let allowed = handle_xray_edit(&ctx, &json!({
        "path": "alias.txt",
        "allowBreakHardLinks": true,
        "edits": [{ "search": "before", "replace": "after" }],
    }));
    assert!(!allowed.is_error, "explicit hard-link break should succeed: {}", allowed.content[0].text);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "before\n");
    assert_eq!(std::fs::read_to_string(&alias).unwrap(), "after\n");
    let response: serde_json::Value = serde_json::from_str(&allowed.content[0].text).unwrap();
    assert_eq!(response["hardLinkBroken"], true);
}


#[cfg(windows)]
#[test]
fn test_hard_link_edit_with_alternate_data_streams_preserves_both_links() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let target = root.join("target-with-stream.txt");
    let alias = root.join("alias-with-stream.txt");
    let target_stream = std::path::PathBuf::from(format!("{}:xray", target.display()));
    let alias_stream = std::path::PathBuf::from(format!("{}:xray", alias.display()));
    let stream_bytes = b"stream\0payload";
    std::fs::write(&target, b"before\n").unwrap();
    std::fs::write(&target_stream, stream_bytes).unwrap();
    std::fs::hard_link(&target, &alias).unwrap();
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "path": "alias-with-stream.txt",
        "allowBreakHardLinks": true,
        "edits": [{ "search": "before", "replace": "after" }],
    }));

    assert!(!result.is_error, "explicit hard-link break should succeed: {}", result.content[0].text);
    assert_eq!(std::fs::read(&target).unwrap(), b"before\n");
    assert_eq!(std::fs::read(&alias).unwrap(), b"after\n");
    assert_eq!(std::fs::read(&target_stream).unwrap(), stream_bytes);
    assert_eq!(std::fs::read(&alias_stream).unwrap(), stream_bytes);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["hardLinkBroken"], true);
}


#[test]
fn test_hard_link_dry_run_does_not_claim_link_was_broken() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let target = root.join("target.txt");
    let alias = root.join("alias.txt");
    std::fs::write(&target, "before\n").unwrap();
    std::fs::hard_link(&target, &alias).unwrap();
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "path": "alias.txt",
        "allowBreakHardLinks": true,
        "dryRun": true,
        "edits": [{ "search": "before", "replace": "after" }],
    }));

    assert!(!result.is_error, "hard-link preview should succeed: {}", result.content[0].text);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(response.get("hardLinkBroken").is_none());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "before\n");
    assert_eq!(std::fs::read_to_string(&alias).unwrap(), "before\n");
}

#[test]
fn test_multi_file_rejects_paths_with_same_physical_target() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let target = root.join("target.txt");
    let link = root.join("alias.txt");
    std::fs::write(&target, "before\n").unwrap();
    if !create_test_file_symlink(&target, &link) {
        return;
    }
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["target.txt", "alias.txt"],
        "edits": [{ "search": "before", "replace": "after" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("same physical file"));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "before\n");
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
}


#[test]
fn test_multi_file_rejects_hard_link_aliases_with_opt_in() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let target = root.join("target.txt");
    let alias = root.join("alias.txt");
    std::fs::write(&target, "before\n").unwrap();
    std::fs::hard_link(&target, &alias).unwrap();
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["target.txt", "alias.txt"],
        "allowBreakHardLinks": true,
        "edits": [{ "search": "before", "replace": "after" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("same physical file"));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "before\n");
    assert_eq!(std::fs::read_to_string(&alias).unwrap(), "before\n");
}

#[test]
fn test_multi_file_normalizes_parent_components_for_missing_targets() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["nested/../new.txt", "new.txt"],
        "dryRun": true,
        "operations": [{ "startLine": 1, "endLine": 0, "content": "created" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("same physical file"));
    assert!(!root.join("new.txt").exists());
}


#[test]
fn test_multi_file_resolves_symlinked_parent_for_missing_targets() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let real = root.join("real");
    let alias = root.join("alias");
    std::fs::create_dir_all(&real).unwrap();
    if !create_test_dir_symlink(&real, &alias) {
        return;
    }
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["alias/new.txt", "real/new.txt"],
        "dryRun": true,
        "operations": [{ "startLine": 1, "endLine": 0, "content": "created" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("same physical file"));
    assert!(!real.join("new.txt").exists());
}


#[test]
fn test_commit_rejects_same_line_count_external_change() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let path = root.join("file.txt");
    std::fs::write(&path, "before\n").unwrap();
    let target = read_and_validate_file(&root.to_string_lossy(), "file.txt", false, false).unwrap();
    let staged = temp_path_for(&target.write_path);
    stage_file_with_endings(
        &staged,
        "after!\n",
        target.line_ending,
        false,
        target.metadata.as_ref(),
    ).unwrap();
    std::fs::write(&path, "outside\n").unwrap();

    let result = commit_staged_file(&target, &staged);

    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Concurrent modification"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "outside\n");
    remove_file_best_effort(&staged);
}

#[test]
fn test_commit_rejects_identity_replacement_with_same_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let path = root.join("file.txt");
    std::fs::write(&path, "before\n").unwrap();
    let target = read_and_validate_file(&root.to_string_lossy(), "file.txt", false, false).unwrap();
    let staged = temp_path_for(&target.write_path);
    stage_file_with_endings(
        &staged,
        "after\n",
        target.line_ending,
        false,
        target.metadata.as_ref(),
    ).unwrap();
    let replacement = root.join("replacement.txt");
    std::fs::write(&replacement, "before\n").unwrap();
    rename_replace(&replacement, &path, None).unwrap();

    let result = commit_staged_file(&target, &staged);

    assert!(result.is_err());
    assert!(result.unwrap_err().contains("identity changed"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\n");
    remove_file_best_effort(&staged);
}


#[test]
fn test_commit_rejects_symlink_retarget() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let first = root.join("first.txt");
    let second = root.join("second.txt");
    let link = root.join("alias.txt");
    std::fs::write(&first, "first\n").unwrap();
    std::fs::write(&second, "second\n").unwrap();
    if !create_test_file_symlink(&first, &link) {
        return;
    }
    let target = read_and_validate_file(&root.to_string_lossy(), "alias.txt", false, false).unwrap();
    let staged = temp_path_for(&target.write_path);
    stage_file_with_endings(
        &staged,
        "ours\n",
        target.line_ending,
        false,
        target.metadata.as_ref(),
    ).unwrap();
    std::fs::remove_file(&link).unwrap();
    assert!(create_test_file_symlink(&second, &link));

    let result = commit_staged_file(&target, &staged);

    assert!(result.is_err());
    assert!(result.unwrap_err().contains("identity changed"));
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "first\n");
    assert_eq!(std::fs::read_to_string(&second).unwrap(), "second\n");
    remove_file_best_effort(&staged);
}


#[test]
fn test_commit_rejects_symlink_replaced_by_hard_link_to_same_target() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let physical = root.join("physical.txt");
    let link = root.join("alias.txt");
    std::fs::write(&physical, "before\n").unwrap();
    if !create_test_file_symlink(&physical, &link) {
        return;
    }
    let target = read_and_validate_file(&root.to_string_lossy(), "alias.txt", false, false).unwrap();
    let staged = temp_path_for(&target.write_path);
    stage_file_with_endings(
        &staged,
        "after\n",
        target.line_ending,
        false,
        target.metadata.as_ref(),
    ).unwrap();
    std::fs::remove_file(&link).unwrap();
    std::fs::hard_link(&physical, &link).unwrap();

    let result = commit_staged_file(&target, &staged);

    assert!(result.is_err());
    assert!(result.unwrap_err().contains("path kind changed"));
    assert_eq!(std::fs::read_to_string(&physical).unwrap(), "before\n");
    remove_file_best_effort(&staged);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EditFault {
    BeforeReplace,
    #[cfg(windows)]
    Metadata,
    #[cfg(windows)]
    Rollback,
}

thread_local! {
    static EDIT_FAULTS: std::cell::RefCell<Option<(PathBuf, Vec<EditFault>)>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn check_edit_fault(path: &Path, point: EditFault) -> Result<(), String> {
    EDIT_FAULTS.with_borrow_mut(|slot| {
        if let Some((target, faults)) = slot
            && target == path && faults.first() == Some(&point)
        {
            faults.remove(0);
            return Err(format!("injected {point:?}"));
        }
        Ok(())
    })
}

fn edit_with_faults(root: &Path, file: &str, faults: Vec<EditFault>, args: Value) -> String {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            EDIT_FAULTS.take();
        }
    }
    assert!(EDIT_FAULTS.replace(Some((root.join(file), faults))).is_none());
    let _guard = Guard;
    let result = handle_xray_edit(&make_ctx(root), &args);
    assert!(result.is_error, "{result:?}");
    assert!(EDIT_FAULTS.take().unwrap().1.is_empty(), "{result:?}");
    result.content[0].text.clone()
}

fn recovery_files(root: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = std::fs::read_dir(root).unwrap()
        .map(|entry| entry.unwrap().path()).collect();
    paths.sort();
    paths
}

#[test]
fn test_edit_recovery_partial_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let files = ["a.txt", "b.txt", "c.txt"].map(|name| root.join(name));
    for path in &files {
        std::fs::write(path, b"old\r\n").unwrap();
    }
    let args = json!({
        "paths": ["a.txt", "b.txt", "c.txt"],
        "edits": [{"search": "old", "replace": "new"}]
    });
    let check = |expected: [&[u8]; 3]| {
        assert_eq!(recovery_files(&root), files);
        for (path, bytes) in files.iter().zip(expected) {
            assert_eq!(std::fs::read(path).unwrap(), bytes, "{path:?}");
        }
    };
    let mut invalid = args.clone();
    std::fs::create_dir(root.join("not-a-file.txt")).unwrap();
    invalid["paths"][1] = json!("not-a-file.txt");
    let rejected = handle_xray_edit(&make_ctx(&root), &invalid);
    assert!(rejected.is_error, "{rejected:?}");
    assert!(rejected.content[0].text.contains("not-a-file.txt"), "{rejected:?}");
    assert!(!rejected.content[0].text.contains("committedFiles"));
    std::fs::remove_dir(root.join("not-a-file.txt")).unwrap();
    check([b"old\r\n"; 3]);

    let error = edit_with_faults(&root, "a.txt", vec![EditFault::BeforeReplace], args.clone());
    assert!(error.contains("File 'a.txt': commit failed after 0 of 3 files committed"), "{error}");
    assert!(error.ends_with("committedFiles: []"), "{error}");
    check([b"old\r\n"; 3]);

    let error = edit_with_faults(&root, "b.txt", vec![EditFault::BeforeReplace], args.clone());
    assert!(error.contains("File 'b.txt': commit failed after 1 of 3 files committed"), "{error}");
    assert!(error.ends_with(r#"committedFiles: ["a.txt"]"#), "{error}");
    check([b"new\r\n", b"old\r\n", b"old\r\n"]);

    std::fs::write(&files[0], b"old\r\n").unwrap();
    let result = handle_xray_edit(&make_ctx(&root), &args);
    assert!(!result.is_error, "{result:?}");
    check([b"new\r\n"; 3]);
}

#[cfg(windows)]
#[test]
fn test_edit_recovery_windows_metadata_rollback() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let file = root.join("story.txt");
    std::fs::write(&file, b"original\r\n").unwrap();
    let args = json!({
        "path": "story.txt",
        "edits": [{"search": "original", "replace": "edited"}]
    });
    let error = edit_with_faults(&root, "story.txt", vec![EditFault::Metadata], args.clone());
    assert!(error.contains("rolled back because metadata restoration failed: injected Metadata"), "{error}");
    assert!(!error.contains("committedFile"), "{error}");
    assert_eq!(std::fs::read(&file).unwrap(), b"original\r\n");
    assert_eq!(recovery_files(&root), std::slice::from_ref(&file));

    let error = edit_with_faults(&root, "story.txt", vec![EditFault::Metadata, EditFault::Rollback], args);
    assert!(error.contains("metadata restoration and rollback failed: injected Metadata; injected Rollback"), "{error}");
    let (message, committed) = error.rsplit_once(". committedFile: ").unwrap();
    assert_eq!(serde_json::from_str::<PathBuf>(committed).unwrap(), file);
    let backup = message.split_once("recovery backup retained at '").unwrap().1.strip_suffix('\'').unwrap();
    let backup = PathBuf::from(backup);
    assert_eq!(std::fs::read(&file).unwrap(), b"edited\r\n");
    let mut remaining = recovery_files(&root);
    remaining.retain(|path| path != &file);
    assert_eq!(remaining, std::slice::from_ref(&backup));
    assert_eq!(std::fs::read(backup).unwrap(), b"original\r\n");
}

#[cfg(windows)]
#[test]
fn test_edit_recovery_windows_partial_commit_counts_failed_rollback() {
    for rollback_fails in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(tmp.path());
        let files = ["a.txt", "b.txt", "c.txt"].map(|name| root.join(name));
        for (file, bytes) in files.iter().zip([b"old A", b"old B", b"old C"]) {
            std::fs::write(file, bytes).unwrap();
        }
        let mut faults = vec![EditFault::Metadata];
        if rollback_fails {
            faults.push(EditFault::Rollback);
        }
        let error = edit_with_faults(&root, "b.txt", faults, json!({
            "paths": ["a.txt", "b.txt", "c.txt"],
            "edits": [{"search": "old", "replace": "new"}]
        }));
        assert_eq!(std::fs::read(&files[0]).unwrap(), b"new A");
        assert_eq!(std::fs::read(&files[2]).unwrap(), b"old C");
        if rollback_fails {
            assert!(error.contains("File 'b.txt': commit failed after 2 of 3 files committed"), "{error}");
            assert!(error.ends_with(r#"committedFiles: ["a.txt","b.txt"]"#), "{error}");
            assert_eq!(std::fs::read(&files[1]).unwrap(), b"new B");
            let mut extra = recovery_files(&root);
            extra.retain(|path| !files.contains(path));
            assert_eq!(extra.len(), 1);
            assert!(error.contains(&format!("recovery backup retained at '{}'", extra[0].display())), "{error}");
            assert_eq!(std::fs::read(&extra[0]).unwrap(), b"old B");
        } else {
            assert!(error.contains("File 'b.txt': commit failed after 1 of 3 files committed"), "{error}");
            assert!(error.ends_with(r#"committedFiles: ["a.txt"]"#), "{error}");
            assert_eq!(std::fs::read(&files[1]).unwrap(), b"old B");
            assert_eq!(recovery_files(&root), files);
        }
    }
}

#[test]
fn test_multi_preflight_detects_conflict_before_any_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let first_path = root.join("first.txt");
    let second_path = root.join("second.txt");
    std::fs::write(&first_path, "first\n").unwrap();
    std::fs::write(&second_path, "second\n").unwrap();
    let first = read_and_validate_file(&root.to_string_lossy(), "first.txt", false, false).unwrap();
    let second = read_and_validate_file(&root.to_string_lossy(), "second.txt", false, false).unwrap();
    std::fs::write(&second_path, "external\n").unwrap();

    let result = validate_targets_unchanged([
        ("first.txt", &first),
        ("second.txt", &second),
    ]);

    assert!(result.is_err());
    assert!(result.unwrap_err().contains("second.txt"));
    assert_eq!(std::fs::read_to_string(&first_path).unwrap(), "first\n");
    assert_eq!(std::fs::read_to_string(&second_path).unwrap(), "external\n");
}

#[test]
fn test_new_file_commit_does_not_clobber_external_creation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let path = root.join("new.txt");
    let target = read_and_validate_file(&root.to_string_lossy(), "new.txt", false, false).unwrap();
    let staged = temp_path_for(&target.write_path);
    stage_file_with_endings(&staged, "ours\n", "\n", false, None).unwrap();
    std::fs::write(&path, "external\n").unwrap();

    let result = commit_staged_file(&target, &staged);

    assert!(result.is_err());
    assert!(result.unwrap_err().contains("appeared after it was read"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "external\n");
    remove_file_best_effort(&staged);
}


#[test]
fn test_portable_new_file_fallback_copies_without_clobber() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let target = read_and_validate_file(&root.to_string_lossy(), "new.txt", false, false).unwrap();
    let staged = temp_path_for(&target.write_path);
    stage_file_with_endings(&staged, "portable\n", "\n", false, None).unwrap();
    let unsupported = std::io::Error::new(std::io::ErrorKind::Unsupported, "hard links unsupported");

    copy_staged_file_no_clobber(&target, &staged, &unsupported).unwrap();

    assert_eq!(std::fs::read_to_string(root.join("new.txt")).unwrap(), "portable\n");
    assert!(!staged.exists());
}

#[test]
fn test_portable_new_file_fallback_rejects_existing_destination() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let target = read_and_validate_file(&root.to_string_lossy(), "new.txt", false, false).unwrap();
    let staged = temp_path_for(&target.write_path);
    stage_file_with_endings(&staged, "ours\n", "\n", false, None).unwrap();
    std::fs::write(root.join("new.txt"), "external\n").unwrap();
    let unsupported = std::io::Error::new(std::io::ErrorKind::Unsupported, "hard links unsupported");

    let result = copy_staged_file_no_clobber(&target, &staged, &unsupported);

    assert!(result.is_err());
    assert!(result.unwrap_err().contains("appeared after it was read"));
    assert_eq!(std::fs::read_to_string(root.join("new.txt")).unwrap(), "external\n");
    remove_file_best_effort(&staged);
}


#[test]
fn test_reserved_cleanup_removes_only_matching_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("reserved.txt");
    let file = std::fs::File::create(&path).unwrap();
    let identity = file_handle_identity(&file).expect("supported identity");
    drop(file);

    remove_reserved_file_if_unchanged(&path, Some(&identity));

    assert!(!path.exists());
}

#[test]
fn test_reserved_cleanup_preserves_mismatched_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("replacement.txt");
    std::fs::write(&path, "external\n").unwrap();

    remove_reserved_file_if_unchanged(&path, Some("different-identity"));

    assert_eq!(std::fs::read_to_string(&path).unwrap(), "external\n");
}


#[test]
fn test_new_file_commit_rejects_symlinked_parent_retarget() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let first = root.join("first");
    let second = root.join("second");
    let alias = root.join("alias");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    if !create_test_dir_symlink(&first, &alias) {
        return;
    }
    let target = read_and_validate_file(
        &root.to_string_lossy(),
        "alias/new.txt",
        false,
        false,
    ).unwrap();
    let staged = temp_path_for(&target.write_path);
    stage_file_with_endings(&staged, "ours\n", "\n", false, None).unwrap();
    std::fs::remove_dir(&alias).or_else(|_| std::fs::remove_file(&alias)).unwrap();
    assert!(create_test_dir_symlink(&second, &alias));
    let current_key = missing_file_key(&target.logical_path);
    assert_ne!(
        target.physical_key,
        current_key,
        "retargeted parent must change identity: snapshot={}, current={}",
        target.physical_key,
        current_key,
    );

    let result = commit_staged_file(&target, &staged);

    let error = result.expect_err("parent retarget must be rejected");
    assert!(
        error.contains("parent identity changed"),
        "unexpected rejection: {}",
        error,
    );
    assert!(!first.join("new.txt").exists());
    assert!(!second.join("new.txt").exists());
    remove_file_best_effort(&staged);
}


#[test]
fn test_new_file_commit_rejects_parent_directory_replacement() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let parent = root.join("parent");
    let old_parent = root.join("old-parent");
    std::fs::create_dir_all(&parent).unwrap();
    let target = read_and_validate_file(
        &root.to_string_lossy(),
        "parent/new.txt",
        false,
        false,
    ).unwrap();
    let staged = root.join("staged.tmp");
    stage_file_with_endings(&staged, "ours\n", "\n", false, None).unwrap();
    std::fs::rename(&parent, &old_parent).unwrap();
    std::fs::create_dir_all(&parent).unwrap();

    let result = commit_staged_file(&target, &staged);

    let error = result.expect_err("parent replacement must be rejected");
    assert!(error.contains("parent identity changed"), "unexpected rejection: {}", error);
    assert!(!parent.join("new.txt").exists());
    assert!(!old_parent.join("new.txt").exists());
    remove_file_best_effort(&staged);
}

#[test]
fn test_result_hash_round_trips_as_next_expected_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "zero\n");
    let ctx = make_ctx(tmp.path());

    let first = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "search": "zero", "replace": "one" }],
    }));
    assert!(!first.is_error, "first edit should succeed: {}", first.content[0].text);
    let first_payload: serde_json::Value = serde_json::from_str(&first.content[0].text).unwrap();
    let result_hash = first_payload["resultHash"].as_str().unwrap();

    let second = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "expectedHash": result_hash,
        "edits": [{ "search": "one", "replace": "two" }],
    }));

    assert!(!second.is_error, "second edit should succeed: {}", second.content[0].text);
    let second_payload: serde_json::Value = serde_json::from_str(&second.content[0].text).unwrap();
    assert_eq!(second_payload["sourceHash"], result_hash);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "two\n");
}


#[test]
fn test_lexical_normalize_preserves_stacked_leading_parent_components() {
    assert_eq!(
        lexical_normalize(std::path::Path::new("../../foo")),
        PathBuf::from("../../foo"),
    );
    assert_eq!(
        lexical_normalize(std::path::Path::new("a/../../foo")),
        PathBuf::from("../foo"),
    );
}

#[test]
fn test_classify_for_sync_reindex_genuine_outside_still_rejected() {
    // Sanity check: real outside-workspace files must still be rejected.
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("bar.md"), "x").unwrap();

    let canonical_server_dir = root.to_string_lossy().to_string();
    let extensions: Vec<String> = vec!["md".to_string()];
    let resolved = outside.join("bar.md");

    let scope = classify_for_sync_reindex(&canonical_server_dir, &extensions, &resolved, false);
    assert_eq!(
        scope,
        SyncReindexScope::Skip("outsideServerDir"),
        "Genuine outside-workspace file must be classified as outsideServerDir. \
         resolved={}, server_dir={}",
        resolved.display(), canonical_server_dir
    );
}

// ─── Tier 5 regression tests: applied accounting, idempotency, verification ──

/// Fix 1: `applied` must exclude edits that were skipped via `skipIfNotFound`.
/// Previously every entry in the edits array counted as "applied" regardless of
/// whether it touched the file — a major correctness hole.
#[test]
fn test_tier5_applied_excludes_skipped() {
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "hello", "replace": "HELLO" },
            { "search": "nonexistent", "replace": "x", "skipIfNotFound": true },
            { "search": "world", "replace": "WORLD" },
        ]
    }));

    assert!(!result.is_error, "Should succeed: {:?}", result);
    let parsed: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(parsed["applied"], 2, "applied must be 2 (skipped one does not count)");
    assert_eq!(parsed["skippedEdits"], 1);
}

/// Fix 2: insert_after run twice in a row must NOT duplicate — second call is a no-op.
#[test]
fn test_tier5_insert_after_idempotent() {
    let (tmp, filename, path) = create_temp_file("use a;\nfn main() {}\n");
    let ctx = make_ctx(tmp.path());

    // First call: inserts a new line.
    let r1 = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "insertAfter": "use a;", "content": "use b;" }]
    }));
    assert!(!r1.is_error);
    let after_first = std::fs::read_to_string(&path).unwrap();
    assert_eq!(after_first, "use a;\nuse b;\nfn main() {}\n");

    // Second call with identical edit: must be skipped, file must NOT change.
    let r2 = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "insertAfter": "use a;", "content": "use b;" }]
    }));
    assert!(!r2.is_error, "Second call should succeed (skipped, not errored)");
    let after_second = std::fs::read_to_string(&path).unwrap();
    assert_eq!(after_second, after_first, "Idempotent: file must not double-insert");

    let parsed: serde_json::Value = serde_json::from_str(&r2.content[0].text).unwrap();
    assert_eq!(parsed["applied"], 0, "Second idempotent call must report applied=0");
    assert_eq!(parsed["skippedEdits"], 1);
    let reason = parsed["skippedDetails"][0]["reason"].as_str().unwrap();
    assert!(reason.starts_with("alreadyApplied"), "Reason should be alreadyApplied, got: {}", reason);
}

/// Fix 2: insert_before run twice in a row must NOT duplicate.
#[test]
fn test_tier5_insert_before_idempotent() {
    let (tmp, filename, path) = create_temp_file("fn main() {}\n");
    let ctx = make_ctx(tmp.path());

    let r1 = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "insertBefore": "fn main() {}", "content": "// comment" }]
    }));
    assert!(!r1.is_error);
    let after_first = std::fs::read_to_string(&path).unwrap();
    assert_eq!(after_first, "// comment\nfn main() {}\n");

    let r2 = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "insertBefore": "fn main() {}", "content": "// comment" }]
    }));
    assert!(!r2.is_error);
    let after_second = std::fs::read_to_string(&path).unwrap();
    assert_eq!(after_second, after_first, "Idempotent: no duplicate comment");

    let parsed: serde_json::Value = serde_json::from_str(&r2.content[0].text).unwrap();
    assert_eq!(parsed["applied"], 0);
    assert_eq!(parsed["skippedEdits"], 1);
}

/// Fix 3: response must contain `lineEnding` so clients can reconcile the LF-based
/// diff with on-disk CRLF bytes.
#[test]
fn test_tier5_response_includes_line_ending_lf() {
    let (tmp, filename, _) = create_temp_file("a\nb\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "a", "replace": "A" }]
    }));
    assert!(!result.is_error);
    let parsed: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(parsed["lineEnding"], "LF");
}

#[test]
fn test_tier5_response_includes_line_ending_crlf() {
    let tmp = tempfile::tempdir().unwrap();
    let filename = "crlf.txt";
    let path = tmp.path().join(filename);
    std::fs::write(&path, b"a\r\nb\r\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "a", "replace": "A" }]
    }));
    assert!(!result.is_error, "{:?}", result);
    let parsed: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(parsed["lineEnding"], "CRLF");
    // File must still be CRLF on disk.
    let raw = std::fs::read(&path).unwrap();
    assert!(raw.windows(2).any(|w| w == b"\r\n"), "CRLF endings must be preserved");
}

/// Fix 4 (post-write verification): verify_written_file returns Ok when bytes match,
/// Err when they don't. Sanity test for the verification helper itself.
#[test]
fn test_tier5_verify_written_file_ok() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("v.txt");
    std::fs::write(&p, b"hello\n").unwrap();
    assert!(verify_written_file(&p, "hello\n", "\n", false).is_ok());
}

#[test]
fn test_tier5_verify_written_file_mismatch() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("v.txt");
    std::fs::write(&p, b"hello\n").unwrap();
    let err = verify_written_file(&p, "goodbye\n", "\n", false).unwrap_err();
    assert!(err.contains("Post-write verification failed"), "Got: {}", err);
}

#[test]
fn test_tier5_verify_written_file_crlf_ok() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("v.txt");
    std::fs::write(&p, b"hello\r\nworld\r\n").unwrap();
    // Expected content is the LF-normalized form; verifier re-applies CRLF.
    assert!(verify_written_file(&p, "hello\nworld\n", "\r\n", false).is_ok());
}


// ─── EDIT-003/004/005/007 hardening regressions (2026-04-22) ──────────

#[test]
fn test_edit003_dryrun_does_not_create_parent_dirs() {
    // EDIT-003: dryRun against a non-existent path with deep parent hierarchy
    // must not leave empty directories on disk.
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "new/deeply/nested/file.rs",
        "dryRun": true,
        "operations": [{ "startLine": 1, "endLine": 0, "content": "hello\n" }]
    }));
    assert!(!result.is_error, "dryRun create should succeed: {:?}", result.content[0].text);

    // Parent directories must NOT exist on disk after a dryRun preview.
    assert!(!tmp.path().join("new").exists(),
        "dryRun must not create parent dirs; found: {:?}",
        std::fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>());
}

#[test]
fn test_edit003_real_run_still_creates_parent_dirs() {
    // Negative half: a real (non-dryRun) write on the same path must continue
    // to create the parent hierarchy as before.
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "new/deeply/nested/file.rs",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "hello\n" }]
    }));
    assert!(!result.is_error, "real create should succeed: {:?}", result.content[0].text);
    assert!(tmp.path().join("new/deeply/nested/file.rs").exists());
}


#[test]
fn test_failed_real_edit_does_not_create_parent_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "new/deeply/nested/file.rs",
        "edits": [{ "search": "missing", "replace": "replacement" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("Text not found"));
    assert!(
        !tmp.path().join("new").exists(),
        "failed edit must not leave parent directories",
    );
}

#[test]
fn test_edit004_invalid_utf8_file_is_rejected_not_corrupted() {
    // EDIT-004: a Latin-1 file containing byte 0xE9 (`é`) is invalid UTF-8.
    // Pre-fix: lossy decode silently replaced it with U+FFFD, then the write
    // back permanently destroyed the original bytes. Post-fix: edit is
    // rejected with a clear error and the file is untouched.
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("latin1.txt");
    let original_bytes = b"caf\xE9\nhello\n";
    std::fs::write(&path, original_bytes).unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "latin1.txt",
        "edits": [ { "search": "hello", "replace": "world" } ]
    }));
    assert!(result.is_error, "invalid-UTF-8 edit should fail, got: {:?}", result.content[0].text);
    assert!(result.content[0].text.contains("not valid UTF-8"),
        "error must mention UTF-8: {}", result.content[0].text);

    // Crucially: original bytes preserved on disk (no silent corruption).
    let on_disk = std::fs::read(&path).unwrap();
    assert_eq!(on_disk, original_bytes,
        "non-UTF-8 file must be preserved byte-for-byte after rejected edit");
}

#[test]
fn test_edit004_valid_utf8_with_non_ascii_still_works() {
    // Negative half: legitimate UTF-8 with multi-byte chars must continue to work.
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("u8.txt");
    std::fs::write(&path, "café\nhello\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "u8.txt",
        "edits": [ { "search": "hello", "replace": "world" } ]
    }));
    assert!(!result.is_error, "valid UTF-8 edit should succeed: {:?}", result.content[0].text);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "café\nworld\n");
}

#[test]
fn test_edit005_temp_path_is_unique_per_call() {
    // EDIT-005: per-call unique temp path. Pre-fix two concurrent edits on the
    // same file produced the same `.foo.xray_tmp` and silently lost one write.
    use std::collections::HashSet;
    let target = PathBuf::from("/some/dir/file.rs");
    let mut seen = HashSet::new();
    for _ in 0..1000 {
        let p = super::temp_path_for(&target);
        assert!(seen.insert(p), "temp_path_for produced a collision within 1000 calls");
    }
}


#[test]
fn test_staging_paths_fit_portable_component_byte_limit() {
    let target = PathBuf::from(format!("{}.txt", "界".repeat(250)));
    for staged in [super::temp_path_for(&target), super::backup_path_for(&target)] {
        let component = staged.file_name().unwrap().to_string_lossy();
        assert!(
            component.len() <= 255,
            "staging component exceeds portable byte limit ({}): {}",
            component.len(),
            staged.display()
        );
    }
}

#[test]
fn test_edit005_temp_path_includes_pid_and_xray_tmp_marker() {
    // Sanity check: the new format embeds the live PID so that a different
    // process editing the same file picks a different temp directory entry.
    let target = PathBuf::from("/some/dir/file.rs");
    let p = super::temp_path_for(&target);
    let name = p.file_name().unwrap().to_string_lossy();
    assert!(name.starts_with(".file.rs.xray_tmp."), "got: {}", name);
    let pid = std::process::id().to_string();
    assert!(name.contains(&format!(".xray_tmp.{}.", pid)),
        "temp name must embed PID {}, got: {}", pid, name);
}

#[test]
fn test_edit007_rename_replace_succeeds_when_target_exists() {
    // EDIT-007: rename_replace must succeed when the target already exists
    // (this is the common case post-write). Verify backup cleanup and
    // correct final content.
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("file.txt");
    let src = tmp.path().join(".file.txt.xray_tmp.0.0.0");
    std::fs::write(&target, b"old").unwrap();
    std::fs::write(&src, b"new").unwrap();

    super::rename_replace(&src, &target, None).expect("rename should succeed");
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
    assert!(!src.exists(), "src temp must be consumed by rename");

    // No backup file leaked.
    for entry in std::fs::read_dir(tmp.path()).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().to_string();
        assert!(!name.contains(".xray_backup"), "backup must not leak, found: {}", name);
    }
}

#[test]
fn test_edit007_rename_replace_to_nonexistent_target() {
    // Edge case: rename to a path whose target does not yet exist (file creation).
    // No backup needed; direct rename takes the fast path.
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("file.txt");
    let src = tmp.path().join(".file.txt.xray_tmp.0.0.0");
    std::fs::write(&src, b"new").unwrap();
    assert!(!target.exists());

    super::rename_replace(&src, &target, None).expect("rename should succeed");
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
    assert!(!src.exists());
}

// ─── Unknown / mis-spelled top-level parameter rejection ────────────

/// `files: [...]` is the most common invented wrapper (callers expect per-file
/// `operations`). Must be rejected with a hint pointing at `paths` and noting
/// that the SAME edits are applied to all files.
#[test]
fn test_unknown_param_files_wrapper_rejected_with_hint() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "files": [
            { "path": "a.ts", "operations": [{ "startLine": 1, "endLine": 0, "content": "x" }] }
        ]
    }));

    assert!(result.is_error, "Expected error for unknown 'files' param");
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("Unknown parameter 'files'"), "Should call out 'files': {}", msg);
    assert!(msg.contains("paths"), "Should suggest 'paths': {}", msg);
    assert!(msg.contains("SAME"), "Should clarify same-edits semantics: {}", msg);
}

/// Typos close to known params (edit-distance ≤ 2) get a "did you mean" hint.
#[test]
fn test_unknown_param_typo_suggests_correct_name() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    // `pathh` -> `path`
    let result = handle_xray_edit(&ctx, &json!({
        "pathh": "a.ts",
        "edits": [{ "search": "x", "replace": "y" }]
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("Unknown parameter 'pathh'"), "msg={}", msg);
    assert!(msg.contains("Did you mean 'path'"), "msg={}", msg);
}

/// Unknown params far from any known name still list the allowed set.
#[test]
fn test_unknown_param_lists_allowed_set() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "totallyMadeUp": 42,
        "path": "a.ts",
        "edits": [{ "search": "x", "replace": "y" }]
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("Unknown parameter 'totallyMadeUp'"), "msg={}", msg);
    assert!(msg.contains("Allowed top-level parameters"), "msg={}", msg);
    assert!(msg.contains("paths"), "msg={}", msg);
}

/// Missing `path` AND missing `paths` returns an error message that includes
/// concrete examples for both single and batch forms (so the caller does not
/// have to guess the batch shape).
#[test]
fn test_missing_path_error_includes_both_examples() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "edits": [{ "search": "x", "replace": "y" }]
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("Missing required parameter"), "msg={}", msg);
    assert!(msg.contains("\"path\""), "Should show single-file example: {}", msg);
    assert!(msg.contains("\"paths\""), "Should show batch example: {}", msg);
}

/// When `path` is mistakenly nested inside an `edits[]` item, surface that as
/// a structural hint instead of just saying "missing path".
#[test]
fn test_missing_path_detects_nested_path_in_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "edits": [
            { "path": "a.ts", "search": "x", "replace": "y" }
        ]
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(
        msg.contains("must be a top-level parameter") || msg.contains("nested"),
        "Should hint about nesting: {}",
        msg
    );
}

/// Known params with edit distance > 2 are not falsely matched.
#[test]
fn test_did_you_mean_skips_distant_candidates() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "xyzzyfoobar": 1,
        "path": "a.ts",
        "edits": [{ "search": "x", "replace": "y" }]
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("Unknown parameter 'xyzzyfoobar'"), "msg={}", msg);
    assert!(!msg.contains("Did you mean"), "Should NOT suggest a distant match: {}", msg);
}

/// All currently-accepted top-level keys must NOT trip the unknown-param check.
/// Regression guard: if a new param is added to the schema without updating
/// `KNOWN_EDIT_PARAMS`, this test (or another using it) will fail.
#[test]
fn test_all_known_params_pass_unknown_check() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "a\nb\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "search": "a", "replace": "z" }],
        "regex": false,
        "dryRun": true,
        "expectedLineCount": 2,
    }));

    assert!(!result.is_error, "All known params should pass; got: {:?}", result);
}

// ─── Top-level wrong-type diagnostics ((closes follow-up
//      todo_approved_2026-04-24_edit-top-level-param-type-and-operations-path-hints.md)
//
// Each canonical top-level key must be type-checked up-front so callers do
// NOT silently fall through `.as_str()` / `.as_bool()` / `.as_u64()` and get
// misleading downstream errors ("missing path", "regex disabled",
// "expectedLineCount mismatch"). Mirror of the Mode B `expect_*_field` shape
// diagnostics, but at the top-level params layer.

#[test]
fn test_top_level_path_wrong_type_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": 123,
        "edits": [{ "search": "a", "replace": "z" }],
        "dryRun": true,
    }));

    assert!(result.is_error, "Numeric `path` must be rejected");
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("'path'"), "msg should name the offending key: {}", msg);
    assert!(msg.contains("string"), "msg should name the expected type: {}", msg);
    assert!(msg.contains("number"), "msg should name the actual type: {}", msg);
}

#[test]
fn test_top_level_paths_wrong_type_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    // `paths` as a single string (caller forgot the array wrap).
    let result = handle_xray_edit(&ctx, &json!({
        "paths": "a.txt",
        "edits": [{ "search": "a", "replace": "z" }],
        "dryRun": true,
    }));

    assert!(result.is_error, "String `paths` must be rejected");
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("'paths'"), "msg should name the offending key: {}", msg);
    assert!(msg.contains("array"), "msg should name the expected type: {}", msg);
}

#[test]
fn test_top_level_paths_with_non_string_item_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["a.txt", 7, "b.txt"],
        "edits": [{ "search": "a", "replace": "z" }],
        "dryRun": true,
    }));

    assert!(result.is_error, "Numeric paths[] item must be rejected");
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("paths[1]"), "msg should pinpoint the bad index: {}", msg);
    assert!(msg.contains("number"), "msg should name the actual type: {}", msg);
}

#[test]
fn test_top_level_regex_wrong_type_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "a\n");
    let ctx = make_ctx(tmp.path());

    // Caller passes the string "true" instead of the boolean `true` —
    // previously silently fell through to default-false and disabled regex.
    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "search": "a", "replace": "z" }],
        "regex": "true",
        "dryRun": true,
    }));

    assert!(result.is_error, "String `regex` must be rejected");
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("'regex'"), "msg should name the offending key: {}", msg);
    assert!(msg.contains("boolean"), "msg should name the expected type: {}", msg);
    assert!(msg.contains("string"), "msg should name the actual type: {}", msg);
}

#[test]
fn test_top_level_dry_run_wrong_type_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "a\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "search": "a", "replace": "z" }],
        "dryRun": 1,
    }));

    assert!(result.is_error, "Numeric `dryRun` must be rejected");
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("'dryRun'"), "msg should name the offending key: {}", msg);
    assert!(msg.contains("boolean"), "msg should name the expected type: {}", msg);
}


#[test]
fn test_top_level_allow_break_hard_links_wrong_type_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "a\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "search": "a", "replace": "z" }],
        "allowBreakHardLinks": "true",
    }));

    assert!(result.is_error, "String `allowBreakHardLinks` must be rejected");
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("'allowBreakHardLinks'"), "msg should name the key: {}", msg);
    assert!(msg.contains("boolean"), "msg should name the expected type: {}", msg);
}


#[test]
fn test_dry_run_returns_source_and_result_hashes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "before\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "dryRun": true,
        "edits": [{ "search": "before", "replace": "after" }],
    }));

    assert!(!result.is_error, "dryRun should succeed: {}", result.content[0].text);
    let payload: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let source_hash = payload["sourceHash"].as_str().expect("sourceHash");
    let result_hash = payload["resultHash"].as_str().expect("resultHash");
    assert!(source_hash.starts_with("sha256:"));
    assert!(result_hash.starts_with("sha256:"));
    assert_ne!(source_hash, result_hash);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\n");
}


#[test]
fn test_hash_bytes_uses_standard_sha256_format() {
    assert_eq!(
        hash_bytes(b"abc"),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    );
    assert_eq!(
        normalize_source_hash(
            "sha256:BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD",
        ).unwrap(),
        hash_bytes(b"abc"),
    );
}

#[test]
fn test_stale_expected_hash_rejects_without_write() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "before\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "expectedHash": format!("sha256:{}", "0".repeat(64)),
        "edits": [{ "search": "before", "replace": "after" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("expectedHash"));
    assert!(result.content[0].text.contains("does not match"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\n");
}

#[test]
fn test_top_level_expected_hash_wrong_type_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "before\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "expectedHash": 42,
        "edits": [{ "search": "before", "replace": "after" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("'expectedHash'"));
    assert!(result.content[0].text.contains("string"));
}

#[test]
fn test_expected_hash_is_rejected_for_multi_file_edit() {
    let tmp = tempfile::tempdir().unwrap();
    create_named_temp_file(tmp.path(), "a.txt", "before\n");
    create_named_temp_file(tmp.path(), "b.txt", "before\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["a.txt", "b.txt"],
        "expectedHash": format!("sha256:{}", "0".repeat(64)),
        "edits": [{ "search": "before", "replace": "after" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("only supported with 'path'"));
    assert_eq!(std::fs::read_to_string(tmp.path().join("a.txt")).unwrap(), "before\n");
    assert_eq!(std::fs::read_to_string(tmp.path().join("b.txt")).unwrap(), "before\n");
}

#[test]
fn test_top_level_expected_line_count_wrong_type_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "a\nb\n");
    let ctx = make_ctx(tmp.path());

    // String form of an integer — commonly seen when the caller stringifies
    // their state. Without the type check, `as_u64()` silently returns None
    // and the count check is skipped.
    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "search": "a", "replace": "z" }],
        "expectedLineCount": "2",
        "dryRun": true,
    }));

    assert!(result.is_error, "String `expectedLineCount` must be rejected");
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("'expectedLineCount'"), "msg should name the key: {}", msg);
    assert!(msg.contains("integer"), "msg should name the expected type: {}", msg);
}

#[test]
fn test_top_level_operations_wrong_type_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "a\n");
    let ctx = make_ctx(tmp.path());

    // Caller passed a single op object instead of an array.
    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "operations": { "startLine": 1, "endLine": 1, "content": "z" },
        "dryRun": true,
    }));

    assert!(result.is_error, "Object `operations` must be rejected");
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("'operations'"), "msg should name the key: {}", msg);
    assert!(msg.contains("array"), "msg should name the expected type: {}", msg);
}

#[test]
fn test_missing_path_detects_nested_path_in_operations() {
    // Symmetric to test_missing_path_detects_nested_path_in_edits, for the
    // Mode A `operations[]` arm. Caller put `path` inside the operation
    // object instead of at the top-level — surface the structural hint
    // instead of the literal "missing path" message.
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "operations": [{
            "path": "a.txt",
            "startLine": 1,
            "endLine": 1,
            "content": "z",
        }],
        "dryRun": true,
    }));

    assert!(result.is_error, "Nested path inside operations[] must be rejected");
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    // Reuses missing_path_error_message's structural hint path.
    assert!(
        msg.contains("'path'") && msg.to_lowercase().contains("top"),
        "msg should hint at top-level placement: {}",
        msg
    );
}



// ─── Mode B (text-match) edits[] item field validation ─────────────

/// Helper: assert that an aliased Mode B item is silently normalized to the
/// canonical name and the edit succeeds. Phase 1 (2026-04-27) flipped the
/// previous "reject with hint" contract — silent normalization eliminates
/// the round-trip cost of cross-tool muscle-memory misfires (`oldText`,
/// `find`, `with`, etc.).
fn assert_synonym_accepted(alias: &str, replacement_alias: &str, _canonical: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ alias: "hello", replacement_alias: "world" }],
        "dryRun": true,
    }));

    assert!(
        !result.is_error,
        "Alias '{}'/'{}' should be silently normalized: {}",
        alias, replacement_alias,
        result.content.iter().map(|c| c.text.clone()).collect::<String>()
    );
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    // Sanity: the response confirms the edit was applied (dryRun: true so no write,
    // but `applied: 1` and `totalReplacements: 1` are still emitted).
    assert!(
        msg.contains("\"applied\": 1") || msg.contains("\"applied\":1"),
        "Edit should report applied=1 after alias normalization: {}", msg
    );
}

#[test]
fn test_edits_item_oldtext_newtext_normalized_silently() {
    assert_synonym_accepted("oldText", "newText", "search");
}

#[test]
fn test_edits_item_old_str_new_str_normalized_silently() {
    assert_synonym_accepted("old_str", "new_str", "search");
}

#[test]
fn test_edits_item_oldstring_newstring_normalized_silently() {
    assert_synonym_accepted("oldString", "newString", "search");
}

#[test]
fn test_edits_item_find_with_normalized_silently() {
    assert_synonym_accepted("find", "with", "search");
}

#[test]
fn test_edits_item_pattern_replacement_normalized_silently() {
    assert_synonym_accepted("pattern", "replacement", "search");
}

#[test]
fn test_edits_item_after_alias_normalized_silently() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "a\nb\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "after": "a", "content": "x" }],
        "dryRun": true,
    }));

    assert!(
        !result.is_error,
        "alias 'after' → 'insertAfter' must be silently normalized: {}",
        result.content.iter().map(|c| c.text.clone()).collect::<String>()
    );
}

/// Empty edit object should produce the menu-of-forms error, not a misleading
/// "missing or invalid 'search'".
#[test]
fn test_edits_item_empty_object_shows_form_menu() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "a\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{}],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("missing a primary action field"), "msg={}", msg);
    assert!(msg.contains("search"), "menu should mention 'search'. msg={}", msg);
    assert!(msg.contains("insertAfter"), "menu should mention 'insertAfter'. msg={}", msg);
    assert!(msg.contains("insertBefore"), "menu should mention 'insertBefore'. msg={}", msg);
}

/// `startLine` / `endLine` inside `edits[]` (Mode A field at Mode B level)
/// should produce a hint to switch to the `operations` parameter.
#[test]
fn test_edits_item_startline_hints_at_operations_param() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "a\nb\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "startLine": 1, "endLine": 1, "content": "x" }],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("Mode A"), "msg={}", msg);
    assert!(msg.contains("operations"), "msg={}", msg);
}

/// Random typo (e.g. `serch`) close to a known field should surface a
/// did_you_mean suggestion.
#[test]
fn test_edits_item_typo_suggests_canonical() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "serch": "hello", "replace": "world" }],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("unknown field 'serch'"), "msg={}", msg);
    assert!(msg.contains("Did you mean 'search'"), "msg={}", msg);
}

/// Extra unknown field alongside a valid search/replace should still be rejected.
#[test]
fn test_edits_item_extra_unknown_field_rejected_even_with_valid_pair() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "search": "hello", "replace": "world", "typoField": 1 }],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(msg.contains("unknown field 'typoField'"), "msg={}", msg);
}

/// Canonical form must still work after the new validation gate.
/// Regression guard for the happy path.
#[test]
fn test_edits_item_canonical_search_replace_still_works() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{
            "search": "hello",
            "replace": "world",
            "occurrence": 1,
            "expectedContext": "hello",
            "skipIfNotFound": false
        }],
    }));

    assert!(!result.is_error, "Canonical form should succeed: {:?}", result);
}

/// `replace` without `search` (callers sometimes drop the wrong half) must
/// produce a clear message — no "missing or invalid 'search'" wording.
#[test]
fn test_edits_item_replace_without_search_clear_error() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "replace": "world" }],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(
        msg.contains("'replace' provided without 'search'"),
        "Should explain which half is missing. msg={}", msg
    );
    assert!(
        !msg.contains("missing or invalid 'search'"),
        "Should not use legacy phrasing. msg={}", msg
    );
}

// ─── Mode B shape diagnostics: wrong-type canonical fields + non-object items ───
// Regression guards for `docs/user-stories/todo_approved_2026-04-24_edit-mode-b-shape-diagnostics-followups.md`.
// Each test asserts the targeted shape error is emitted instead of the
// previous misleading downstream message.

/// `{"search": 123, "replace": "x"}` — canonical key, wrong type. Previously
/// the int silently became `None`, then the s/r branch reported
/// `'replace' provided without 'search'`, which is misleading because
/// `search` IS present, just typed wrong.
#[test]
fn test_edits_item_search_wrong_type_reports_string_requirement() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "search": 123, "replace": "x" }],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(
        msg.contains("'search' must be a string"),
        "Must report wrong type for 'search'. msg={}", msg
    );
    assert!(msg.contains("got number"), "Must name the actual type. msg={}", msg);
    assert!(
        !msg.contains("provided without 'search'"),
        "Must NOT fall through to misleading missing-half message. msg={}", msg
    );
}

/// `{"insertAfter": 123, "content": "x"}` — canonical insert-mode key with
/// wrong type. Previously fell through to the empty-form-menu error.
#[test]
fn test_edits_item_insert_after_wrong_type_reports_string_requirement() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "insertAfter": 123, "content": "x" }],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(
        msg.contains("'insertAfter' must be a string"),
        "Must report wrong type for 'insertAfter'. msg={}", msg
    );
    assert!(msg.contains("got number"), "Must name the actual type. msg={}", msg);
}

/// `{"search": "a", "replace": "b", "skipIfNotFound": "yes"}` — critical case:
/// `.unwrap_or(false)` on a wrong-type bool would silently change edit
/// semantics (caller thinks skip is honoured, batch fails atomically).
#[test]
fn test_edits_item_skip_if_not_found_wrong_type_reports_bool_requirement() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "search": "a", "replace": "b", "skipIfNotFound": "yes" }],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(
        msg.contains("'skipIfNotFound' must be a boolean"),
        "Must report wrong type for 'skipIfNotFound'. msg={}", msg
    );
    assert!(msg.contains("got string"), "Must name the actual type. msg={}", msg);
}

/// `{"search": "a", "replace": "b", "occurrence": "first"}` — wrong-type
/// numeric meta-field. Previously silently became `0` (= match all).
#[test]
fn test_edits_item_occurrence_wrong_type_reports_integer_requirement() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [{ "search": "a", "replace": "b", "occurrence": "first" }],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(
        msg.contains("'occurrence' must be a non-negative integer"),
        "Must report wrong type for 'occurrence'. msg={}", msg
    );
}

/// `edits: [123]` — non-object item. Previously fell into the form-menu
/// error because every `.get(...)` returned None.
#[test]
fn test_edits_item_non_object_number_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [123],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(
        msg.contains("each edit item must be a JSON object"),
        "Must explain the structural shape problem. msg={}", msg
    );
    assert!(msg.contains("got number"), "Must name the actual type. msg={}", msg);
}

/// `edits: [null]` — same as above for null payloads.
#[test]
fn test_edits_item_non_object_null_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": [serde_json::Value::Null],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(
        msg.contains("each edit item must be a JSON object"),
        "Must explain the structural shape problem. msg={}", msg
    );
    assert!(msg.contains("got null"), "Must name the actual type. msg={}", msg);
}

/// `edits: ["search"]` — bare string is a common mistake when callers
/// confuse `edits` with a list of search terms.
#[test]
fn test_edits_item_non_object_string_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = create_named_temp_file(tmp.path(), "f.txt", "hello\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_string_lossy(),
        "edits": ["search"],
        "dryRun": true,
    }));

    assert!(result.is_error);
    let msg = result.content.iter().map(|c| c.text.clone()).collect::<String>();
    assert!(
        msg.contains("each edit item must be a JSON object"),
        "Must explain the structural shape problem. msg={}", msg
    );
    assert!(msg.contains("got string"), "Must name the actual type. msg={}", msg);
}


// ═════════════════════════════════════════════════════════════════════
// PR #1 (cleanup-magic) — new diagnostic and category tests
// ═════════════════════════════════════════════════════════════════════

/// File `"foo\nbar\n"`, search `"foo \nbar\n"` (extra trailing space on line 1).
/// Before PR #1: Step 2 silently stripped the space and matched. After PR #1:
/// must surface as Text not found with `category: trailingWhitespace`.
#[test]
fn test_no_silent_match_on_trailing_whitespace_drift() {
    let (tmp, filename, _) = create_temp_file("foo\nbar\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "foo \nbar\n", "replace": "FOO\nBAR\n" }
        ]
    }));

    assert!(result.is_error, "Trailing-WS drift must NOT silently match");
    let text = &result.content[0].text;
    assert!(text.contains("Text not found"), "Got: {}", text);
    assert!(
        text.contains("category: trailingWhitespace"),
        "Error should include `(category: trailingWhitespace)`. Got: {}",
        text
    );
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert_eq!(content, "foo\nbar\n", "File must be unchanged");
}

/// Symmetric to the above: extra blank lines in search. After PR #1, the input
/// surfaces as Text not found instead of being silently fixed by the deleted
/// Step 3. We do not assert a specific category here — the nearest-match
/// window may not align tightly enough to score ≥ 0.80, in which case no
/// category is emitted. The category logic itself is covered by
/// `test_detect_diff_category_*`.
#[test]
fn test_no_silent_match_on_blank_lines_drift() {
    let (tmp, filename, _) = create_temp_file("prefix\nfoo\nbar\nsuffix\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "\n\nfoo\nbar\n\n", "replace": "FOO_BAR" }
        ]
    }));

    assert!(result.is_error, "Blank-line drift must NOT silently match");
    let text = &result.content[0].text;
    assert!(text.contains("Text not found"), "Got: {}", text);
    let content = std::fs::read_to_string(tmp.path().join(&filename)).unwrap();
    assert_eq!(content, "prefix\nfoo\nbar\nsuffix\n", "File must be unchanged");
}

/// File saved with CRLF, search uses LF. The handler pre-normalises CRLF→LF
/// in BOTH file content and search text (`normalize_crlf` in `parse_text_edits`),
/// so an end-to-end mismatch never reaches the nearest-match diagnostic. The
/// LF↔CRLF case is therefore covered by the unit test
/// `test_detect_diff_category_crlf_vs_lf` against `detect_diff_category` directly.
///
/// This test asserts the auto-normalisation invariant: a CRLF file with an
/// LF search must SUCCEED, not error.
#[test]
fn test_crlf_file_lf_search_normalised_match() {
    let tmp = tempfile::tempdir().unwrap();
    let filename = "crlf.txt";
    let path = tmp.path().join(filename);
    std::fs::write(&path, b"hello world\r\nsecond line\r\n").unwrap();

    let ctx = make_ctx(tmp.path());
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "hello world\nsecond line\n", "replace": "HELLO\nSECOND\n" }
        ]
    }));

    assert!(!result.is_error,
        "CRLF file + LF search must match via auto-normalisation. Got: {}",
        result.content[0].text);
}

/// After Step 2/3 removal, a short block that exists in repeated context with
/// trailing-WS drift in the search must not misfire onto a different occurrence.
/// This is a regression guard: the deleted Step 2 could match a similar block
/// that happened to have the right collapsed form. With it gone, the search
/// either matches exactly or fails loudly.
#[test]
fn test_anti_misfire_short_block_in_repeated_context() {
    let (tmp, filename, path) = create_temp_file(
        "fn a() {\n    return 1;\n}\n\nfn b() {\n    return 1;\n}\n",
    );
    let ctx = make_ctx(tmp.path());

    // Search has a trailing space the file doesn't. Old Step 2 would strip it,
    // then "    return 1;\n}" matches TWICE. The handler would either error
    // on ambiguity OR (worse) silently target the wrong copy. Either way the
    // diagnose-first behaviour is to fail with a clear hint.
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "    return 1; \n}", "replace": "    return 42;\n}" }
        ]
    }));

    assert!(result.is_error, "Trailing-WS drift on a repeated block must fail loudly");
    let text = &result.content[0].text;
    assert!(text.contains("Text not found"), "Got: {}", text);
    let content = std::fs::read_to_string(&path).unwrap();
    assert!(content.contains("return 1;"),
        "File must be unchanged — no silent misfire onto either copy");
    assert!(!content.contains("return 42;"), "No replacement must occur");
}

/// Multi-line whitespace drift with similarity ~0.85 must still emit a
/// byte-level diff hint after PR #1 (threshold lowered from 0.99 → 0.80).
/// Before PR #1 this drift would have been silently fixed by Step 2; the
/// byte hint at the old 0.99 threshold would never fire.
#[test]
fn test_byte_diff_hint_at_080_similarity() {
    // File: 5 short lines without trailing WS.
    let (tmp, filename, _) = create_temp_file("abc\ndef\nghi\njkl\nmno\n");
    let ctx = make_ctx(tmp.path());

    // Search: same 5 lines, each with one trailing space. Char-similarity
    // sits in the ~0.80–0.95 band depending on the diff algorithm — above
    // the new NEAREST_MATCH_BYTE_DIFF_THRESHOLD (0.80), below the old 0.99.
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "abc \ndef \nghi \njkl \nmno \n", "replace": "X" }
        ]
    }));

    assert!(result.is_error, "Drift must surface as Text not found");
    let text = &result.content[0].text;
    assert!(text.contains("Text not found"), "Got: {}", text);
    assert!(
        text.contains("Nearest match"),
        "Nearest match hint must be present. Got: {}", text
    );
    assert!(
        text.contains("First difference at byte")
            || text.contains("longer than")
            || text.contains("Diff category:"),
        "byte-level hint or category must be present at ≥ 0.80 similarity. Got: {}",
        text
    );
    assert!(
        text.contains("trailingWhitespace"),
        "trailingWhitespace category must be detected. Got: {}", text
    );
}

/// Regression: `truncate_for_display` must respect UTF-8 char boundaries when
/// the cap falls inside a multi-byte sequence (e.g. em-dash, 3 bytes).
#[test]
fn test_truncate_for_display_utf8_boundary() {
    // Construct a string whose 150th byte falls inside the em-dash sequence.
    // 148 ASCII bytes + em-dash (3 bytes) + more ASCII — cap at 150 lands inside
    // the em-dash. Without floor_char_boundary this would panic.
    let mut s = String::with_capacity(300);
    for _ in 0..148 { s.push('a'); }
    s.push('\u{2014}'); // em-dash, 3 bytes
    for _ in 0..50 { s.push('b'); }

    // Should not panic and should return a valid UTF-8 string.
    let out = super::truncate_for_display(&s);
    assert!(out.is_char_boundary(out.len()), "Output must end on a char boundary");
    assert!(out.ends_with('\u{2026}'), "Output should end with horizontal ellipsis");
    // The em-dash must NOT appear half-truncated — either fully present or absent.
    let dash_count_in = s.matches('\u{2014}').count();
    let dash_count_out = out.matches('\u{2014}').count();
    assert!(dash_count_out <= dash_count_in, "Em-dash must not be split");
}

// ─── detect_diff_category unit tests ───────────────────────────

#[test]
fn test_detect_diff_category_crlf_vs_lf() {
    assert_eq!(
        super::detect_diff_category("hello\nworld\n", "hello\r\nworld\r\n"),
        "crlfVsLf"
    );
}

#[test]
fn test_detect_diff_category_blank_lines() {
    assert_eq!(
        super::detect_diff_category("\n\nfoo\nbar\n\n", "foo\nbar"),
        "leadingOrTrailingBlankLines"
    );
}

#[test]
fn test_detect_diff_category_blank_lines_crlf() {
    // Leading CRLF blank line drift.
    assert_eq!(
        super::detect_diff_category("\r\nfoo\r\n", "foo\r\n"),
        "leadingOrTrailingBlankLines"
    );
    // Trailing CRLF blank line drift.
    assert_eq!(
        super::detect_diff_category("foo\r\n", "foo\r\n\r\n"),
        "leadingOrTrailingBlankLines"
    );
    // Mixed: leading + trailing blank lines, both CRLF.
    assert_eq!(
        super::detect_diff_category("\r\n\r\nfoo\r\nbar\r\n\r\n", "foo\r\nbar"),
        "leadingOrTrailingBlankLines"
    );
}

/// Pure LF↔CRLF mismatch must remain `crlfVsLf`, not get re-classified as
/// blank-line drift after the trim was widened to also strip '\r'. Guard
/// against accidental priority inversion between branches 1 and 2 of
/// `detect_diff_category`.
#[test]
fn test_detect_diff_category_crlf_vs_lf_priority_over_blank_lines() {
    assert_eq!(
        super::detect_diff_category("foo\nbar\n", "foo\r\nbar\r\n"),
        "crlfVsLf"
    );
}


#[test]
fn test_detect_diff_category_trailing_whitespace() {
    assert_eq!(
        super::detect_diff_category("foo  \nbar\t\n", "foo\nbar\n"),
        "trailingWhitespace"
    );
}

/// Search uses regular ASCII single quote, file has Unicode right-single-quote
/// (U+2019). Folding confusables must classify as `unicodeConfusable`.
#[test]
fn test_unicode_confusable_category() {
    assert_eq!(
        super::detect_diff_category("it's", "it\u{2019}s"),
        "unicodeConfusable"
    );
    // Em-dash vs hyphen.
    assert_eq!(
        super::detect_diff_category("a - b", "a \u{2014} b"),
        "unicodeConfusable"
    );
    // NBSP vs space.
    assert_eq!(
        super::detect_diff_category("a b", "a\u{00A0}b"),
        "unicodeConfusable"
    );
}

#[test]
fn test_detect_diff_category_no_recognised_pattern() {
    // Genuine textual diff — no category.
    assert_eq!(super::detect_diff_category("foo", "bar"), "");
    // Identical strings — no category.
    assert_eq!(super::detect_diff_category("same", "same"), "");
}

// ─── Mode A append-mode error hint (PR #1, item 1.4) ───────────────

/// Mode A INSERT (`endLine < startLine`) with `startLine > line_count + 1`
/// must reject the op AND surface a positive append-idiom hint pointing at
/// `startLine: N+1, endLine: N`. Closes Issue 1 from the UX issues story.
#[test]
fn test_insert_out_of_range_includes_append_hint() {
    // File has 3 lines.
    let (tmp, filename, _) = create_temp_file("line1\nline2\nline3\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            // INSERT mode (endLine < startLine) at startLine=10 — way past end.
            { "startLine": 10, "endLine": 9, "content": "x" }
        ]
    }));

    assert!(result.is_error, "Out-of-range insert must error");
    let text = &result.content[0].text;
    assert!(
        text.contains("out of range for insert"),
        "Should mention out-of-range insert. Got: {}", text
    );
    assert!(
        text.contains("To append to end of file"),
        "Error must include positive append-idiom hint. Got: {}", text
    );
    // For a 3-line file (after split on '\n' the content has 4 elements
    // including the trailing empty string — line_count = 4), append idiom is
    // `startLine: 5, endLine: 4`. Just check both numbers appear together.
    assert!(
        text.contains("startLine: "),
        "Hint must spell out the exact append-idiom coordinates. Got: {}", text
    );
}

/// Mode A REPLACE (`endLine >= startLine`) with `startLine > line_count`
/// must reject the op AND surface the same append-idiom hint that INSERT
/// already carries. Without this, agents that try to append by reusing the
/// last `newLineCount` (`startLine: N+1`) get a bare "out of range" error
/// with no path forward and frequently fall back to overwriting line N.
/// Closes docs/user-stories/todo_2026-04-25_xray-edit-append-and-line-staleness.md §2.1.
#[test]
fn test_replace_out_of_range_includes_append_hint() {
    // 3-line file. line_count is what apply_line_operations computes; the
    // hint must reference `line_count + 1` for the append form.
    let (tmp, filename, _) = create_temp_file("line1\nline2\nline3\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            // Mode A REPLACE (endLine >= startLine) past EOF.
            { "startLine": 99, "endLine": 99, "content": "x" }
        ]
    }));

    assert!(result.is_error, "Out-of-range REPLACE must error");
    let text = &result.content[0].text;
    assert!(
        text.contains("out of range"),
        "Should mention out-of-range. Got: {}", text
    );
    assert!(
        text.contains("To append after the last line"),
        "REPLACE error must include append-idiom hint. Got: {}", text
    );
    assert!(
        text.contains("INSERT mode"),
        "Hint must explain the INSERT-mode trick. Got: {}", text
    );
    assert!(
        text.contains("To replace the last line"),
        "Hint must also document the replace-last-line form. Got: {}", text
    );
}

/// Successful Mode A `xray_edit` response must carry an `appendRangeHint` object
/// with the canonical (startLine, endLine) values for an INSERT-after-EOF
/// follow-up call. This eliminates the "agent guesses N+1 from stale state"
/// failure class.
#[test]
fn test_edit_response_includes_append_idiom() {
    let (tmp, filename, _) = create_temp_file("alpha\nbeta\ngamma\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 2, "endLine": 2, "content": "BETA" }
        ]
    }));
    assert!(!result.is_error, "Edit must succeed: {}", result.content[0].text);

    let output: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    let new_line_count = output["newLineCount"].as_u64()
        .expect("newLineCount must be present");
    let append = output["appendRangeHint"].as_object()
        .expect("appendRangeHint must be present in successful response");
    assert_eq!(
        append["startLine"].as_u64().unwrap(),
        new_line_count + 1,
        "appendRangeHint.startLine must equal newLineCount + 1"
    );
    assert_eq!(
        append["endLine"].as_u64().unwrap(),
        new_line_count,
        "appendRangeHint.endLine must equal newLineCount"
    );
}


// ─── Smart search-not-found hints (2026-04-25 search-hint-quality story) ─────

/// `\u{NNNN}` literal in `search` is a caller-side bug — the contract is that
/// `search` bytes are taken verbatim, so the escape never gets interpreted.
/// The error message must point this out and NOT recommend `expectedContext`,
/// which is irrelevant.
#[test]
fn test_search_with_unicode_escape_literal_hints_verbatim() {
    let (tmp, filename, _) = create_temp_file("hello — world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "hello \\u{2014} world", "replace": "x" }
        ]
    }));
    assert!(result.is_error, "Search with literal escape must fail to match");
    let text = &result.content[0].text;
    assert!(text.contains("taken verbatim"),
        "Hint must explain bytes are verbatim. Got: {}", text);
    assert!(text.contains("\\u{...}") || text.contains("\\xNN"),
        "Hint must mention the escape forms. Got: {}", text);
    assert!(!text.contains("pass `expectedContext`"),
        "Hint must NOT recommend irrelevant expectedContext for an escape-literal bug. Got: {}", text);
}

/// Path-like input containing `\xNN` substrings (e.g. `C:\x86\toolchain`)
/// must NOT trigger the verbatim-escape tip — `\xNN` only encodes ASCII in
/// Rust, so its presence here is overwhelmingly a real path, not a misused
/// escape. The legacy `expectedContext` hint should fire instead.
#[test]
fn test_search_with_path_like_hex_substring_falls_back_to_expected_context() {
    let (tmp, filename, _) = create_temp_file("abc\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            // `C:\x86\toolchain` happens to contain `\x86` — must not be
            // mistaken for a misused escape literal.
            { "search": "C:\\x86\\toolchain\\bin", "replace": "x" }
        ]
    }));
    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(!text.contains("taken verbatim"),
        "Path-like \\xNN must NOT trigger verbatim-bytes tip. Got: {}", text);
    assert!(text.contains("pass `expectedContext`"),
        "Legacy fallback hint must fire instead. Got: {}", text);
}

/// When `search` starts with a leading space and the nearest match shows the
/// first difference at byte 0, surface a boundary-whitespace tip pointing at
/// trim-or-insertAfter — not the irrelevant expectedContext hint.
#[test]
fn test_search_boundary_whitespace_byte0_mismatch_hints_trim() {
    // File starts the line at column 0; user's `search` starts with a leading
    // space, so byte 0 mismatches (' ' vs first non-whitespace char).
    // Force a high-similarity nearest match by including ~30 chars of real
    // content after the bad leading space.
    let body = "fn very_unique_marker_for_test_xyz123() {\n    let inner = 1;\n}\n";
    let (tmp, filename, _) = create_temp_file(body);
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            // Leading space — not present in the actual file.
            { "search": " fn very_unique_marker_for_test_xyz123() {\n    let inner = 1;\n}", "replace": "x" }
        ]
    }));
    assert!(result.is_error, "Mismatched leading whitespace must fail to match");
    let text = &result.content[0].text;
    // The nearest_match_hint should have produced "First difference at byte 0:".
    assert!(text.contains("First difference at byte 0:"),
        "Setup invariant: nearest match must report byte-0 diff. Got: {}", text);
    assert!(text.contains("leading whitespace") || text.contains("trim the first line"),
        "Hint must surface the boundary-whitespace tip. Got: {}", text);
    assert!(text.contains("insertAfter"),
        "Hint must mention insertAfter as alternative. Got: {}", text);
    assert!(!text.contains("pass `expectedContext`"),
        "Hint must NOT recommend expectedContext for byte-0 boundary mismatch. Got: {}", text);
}

/// Regression: the legacy `expectedContext` fallback still fires for plain
/// not-found cases that don't match either of the new heuristics.
#[test]
fn test_search_not_found_falls_back_to_expected_context_hint() {
    let (tmp, filename, _) = create_temp_file("alpha\nbeta\ngamma\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            // Plain non-matching, non-leading-whitespace, non-escape search.
            { "search": "completely_missing_token", "replace": "x" }
        ]
    }));
    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(text.contains("pass `expectedContext`"),
        "Legacy fallback hint must still fire when no smarter hint applies. Got: {}", text);
}


// ─── Brace-balance warnings (2026-04-25 brace-balance story) ─────────

/// Asymmetric search/replace that drops a `}` (the most common
/// xray_edit footgun, observed multiple times in this branch alone)
/// must surface a `braceBalanceWarnings` entry pointing at the
/// imbalance. The warning is informational: the write still succeeds,
/// but the agent now has a structural-sanity signal without waiting
/// for `cargo build` to complain 30s later.
#[test]
fn test_brace_balance_warning_drops_closer() {
    let original = "fn outer() {\n    if cond {\n        do_thing();\n    }\n}\n";
    let (tmp, filename, _) = create_temp_source_file(original);
    let ctx = make_ctx(tmp.path());

    // search captures the closing `}` of the inner `if`; replace
    // omits it. Resulting file has one extra orphan `}` removed
    // from balance — net delta: '{' = 0, '}' = -1.
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "        do_thing();\n    }\n", "replace": "        do_thing();\n" }
        ]
    }));
    assert!(!result.is_error, "Edit must succeed: {}", result.content[0].text);

    let output: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    let warnings = output["braceBalanceWarnings"].as_array()
        .expect("braceBalanceWarnings must be present when '{' delta != '}' delta");
    assert!(!warnings.is_empty(), "Warnings array must not be empty");
    let joined = warnings.iter().map(|v| v.as_str().unwrap_or("")).collect::<Vec<_>>().join(" | ");
    assert!(joined.contains("curly"),
        "Warning must mention 'curly' for {{}} mismatch. Got: {}", joined);
    assert!(joined.contains("'}' delta = -1") || joined.contains("'}' delta = -1,"),
        "Warning must report '}}' delta = -1. Got: {}", joined);
}

/// Replace adds an unclosed `(` — round-pair imbalance must fire its
/// own warning class.
#[test]
fn test_brace_balance_warning_orphan_opener() {
    let original = "let x = foo();\n";
    let (tmp, filename, _) = create_temp_source_file(original);
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            // foo() -> foo(bar — net delta: '(' = 0, ')' = -1
            { "search": "foo()", "replace": "foo(bar" }
        ]
    }));
    assert!(!result.is_error, "Edit must succeed: {}", result.content[0].text);

    let output: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    let warnings = output["braceBalanceWarnings"].as_array()
        .expect("braceBalanceWarnings must be present for round-brace mismatch");
    let joined = warnings.iter().map(|v| v.as_str().unwrap_or("")).collect::<Vec<_>>().join(" | ");
    assert!(joined.contains("round"),
        "Warning must mention 'round' for () mismatch. Got: {}", joined);
}

/// Balanced edit (e.g. add an `if/else` block — equal `{` and `}`
/// deltas) must NOT emit `braceBalanceWarnings` — false positives on
/// language-agnostic content are unacceptable.
#[test]
fn test_brace_balance_no_warning_when_balanced() {
    let original = "fn f() {\n    body();\n}\n";
    let (tmp, filename, _) = create_temp_source_file(original);
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            // Add an inner block — both '{' and '}' grow by 1.
            { "search": "    body();\n", "replace": "    if cond {\n        body();\n    }\n" }
        ]
    }));
    assert!(!result.is_error, "Edit must succeed: {}", result.content[0].text);

    let output: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output.get("braceBalanceWarnings").is_none(),
        "braceBalanceWarnings must be absent when deltas agree. Got response: {}", output);
}

/// `dryRun: true` still surfaces brace warnings — agents iterating on
/// a preview should see structural concerns before committing.
#[test]
fn test_brace_balance_warning_in_dry_run() {
    let original = "fn outer() {\n    if cond {\n        do_thing();\n    }\n}\n";
    let (tmp, filename, _) = create_temp_source_file(original);
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "dryRun": true,
        "edits": [
            { "search": "        do_thing();\n    }\n", "replace": "        do_thing();\n" }
        ]
    }));
    assert!(!result.is_error, "Dry-run edit must succeed: {}", result.content[0].text);

    let output: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    let warnings = output["braceBalanceWarnings"].as_array()
        .expect("braceBalanceWarnings must fire on dryRun previews too");
    assert!(!warnings.is_empty(), "Warnings array must not be empty in dry-run");
}

/// Existing-but-empty file: the brace-balance check must STILL fire when
/// the very first edit introduces unbalanced delimiters. The skip is only
/// for auto-create (file did not exist), not for "file existed and
/// happened to be 0 bytes" — an unbalanced INSERT into a 0-byte file is
/// just as broken as one into a non-empty file, and the agent benefits
/// from the same warning.
#[test]
fn test_brace_balance_warning_on_existing_empty_file() {
    let (tmp, filename, _) = create_temp_source_file("");
    let ctx = make_ctx(tmp.path());

    // Mode A INSERT (endLine < startLine) at start of empty file. content
    // has unbalanced curly: one '{' and zero '}'.
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 1, "endLine": 0, "content": "fn f() {\n    body();\n" }
        ]
    }));
    assert!(!result.is_error, "Edit must succeed: {}", result.content[0].text);

    let output: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output.get("fileCreated"), None,
        "Sanity: file existed before edit, must NOT report fileCreated");
    let warnings = output["braceBalanceWarnings"].as_array()
        .expect("braceBalanceWarnings must fire on existing-but-empty file with unbalanced edit");
    let joined = warnings.iter().map(|v| v.as_str().unwrap_or("")).collect::<Vec<_>>().join(" | ");
    assert!(joined.contains("curly"),
        "Warning must mention 'curly'. Got: {}", joined);
}

/// Auto-create (file did not exist) is the ONE case where brace-balance
/// is silenced — there is no original content to delta against, so the
/// check has no meaningful baseline.
#[test]
fn test_brace_balance_no_warning_on_auto_create() {
    // Don't create the file — let xray_edit auto-create it.
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("brand_new.rs");
    let filename = path.to_str().unwrap().to_string();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 1, "endLine": 0, "content": "fn f() {\n    body();\n" }
        ]
    }));
    assert!(!result.is_error, "Auto-create edit must succeed: {}", result.content[0].text);

    let output: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["fileCreated"].as_bool(), Some(true),
        "Sanity: file must be reported as created");
    assert!(output.get("braceBalanceWarnings").is_none(),
        "braceBalanceWarnings must be silent on auto-create. Got: {}", output);
}


/// Prose extensions (.md, .txt, .rst, .adoc, .tex) MUST NOT emit
/// `braceBalanceWarnings` — English prose routinely contains unbalanced
/// parens ("e.g. ...", "(see X)", smiley-like constructs) that the
/// heuristic flags as false positives. The check is for source files.
#[test]
fn test_brace_balance_no_warning_on_prose_extensions() {
    for ext in ["md", "markdown", "txt", "rst", "adoc", "MD"] {
        let original = "# heading\n\ninitial line.\n";
        let tmp = tempfile::tempdir().unwrap();
        let filename = format!("notes.{}", ext);
        let path = tmp.path().join(&filename);
        std::fs::write(&path, original).unwrap();
        let ctx = make_ctx(tmp.path());

        let result = handle_xray_edit(&ctx, &json!({
            "path": path.to_str().unwrap(),
            "edits": [
                // Append prose with intentionally unbalanced parens — would
                // fire the heuristic on a .rs file.
                { "search": "initial line.\n",
                  "replace": "initial line.\n\nNote (e.g. see X for details.\n" }
            ]
        }));
        assert!(!result.is_error,
            "Edit on .{} must succeed: {}", ext, result.content[0].text);

        let output: serde_json::Value =
            serde_json::from_str(&result.content[0].text).unwrap();
        assert!(output.get("braceBalanceWarnings").is_none(),
            "braceBalanceWarnings must be silent on prose extension .{}. Got: {}",
            ext, output);
    }
}

/// Sanity counter-test: the prose-skip list MUST NOT include source
/// extensions. An unbalanced edit on a .rs file still warns.
#[test]
fn test_brace_balance_still_warns_on_source_extensions() {
    let original = "fn f() {\n    body();\n}\n";
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("src_file.rs");
    std::fs::write(&path, original).unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": path.to_str().unwrap(),
        "edits": [
            // Drop the closer — would balance on prose, breaks on .rs.
            { "search": "    body();\n}\n", "replace": "    body();\n" }
        ]
    }));
    assert!(!result.is_error, "Edit must succeed: {}", result.content[0].text);

    let output: serde_json::Value =
        serde_json::from_str(&result.content[0].text).unwrap();
    let warnings = output["braceBalanceWarnings"].as_array()
        .expect("braceBalanceWarnings must fire on .rs even after prose-skip change");
    assert!(warnings.iter().any(|w| w.as_str().unwrap_or("").contains("curly")),
        "Expected a curly-brace warning. Got: {:?}", warnings);
}


// ─── Canonical examples in error hints (#1) ─────────────────────────────────

#[test]
fn test_files_rejection_shows_canonical_examples() {
    let mut map = serde_json::Map::new();
    map.insert("files".into(), json!([{"path": "a.rs"}]));
    map.insert("operations".into(), json!([]));
    let msg = check_unknown_top_level_params(&map).expect("should reject 'files'");
    assert!(msg.contains("operations"), "should mention Mode A: {msg}");
    assert!(msg.contains("edits"), "should mention Mode B: {msg}");
    assert!(msg.contains(CANONICAL_MODE_A_EXAMPLE), "should contain Mode A example: {msg}");
    assert!(msg.contains(CANONICAL_MODE_B_EXAMPLE), "should contain Mode B example: {msg}");
}

#[test]
fn test_invented_wrapper_rejection_shows_canonical_examples() {
    for wrapper in INVENTED_TOP_LEVEL_WRAPPERS {
        if *wrapper == "files" { continue; } // tested separately above
        let mut map = serde_json::Map::new();
        map.insert((*wrapper).into(), json!([]));
        let msg = check_unknown_top_level_params(&map)
            .unwrap_or_else(|| panic!("should reject '{wrapper}'"));
        assert!(msg.contains("invented by other code-mod tool families"), "wrapper={wrapper}: {msg}");
        assert!(msg.contains(CANONICAL_MODE_A_EXAMPLE), "wrapper={wrapper}: {msg}");
        assert!(msg.contains(CANONICAL_MODE_B_EXAMPLE), "wrapper={wrapper}: {msg}");
    }
}

#[test]
fn test_generic_unknown_param_shows_canonical_examples() {
    let mut map = serde_json::Map::new();
    map.insert("pat".into(), json!("src/foo.rs"));
    let msg = check_unknown_top_level_params(&map).expect("should reject 'pat'");
    // 'pat' is close to 'path' so did_you_mean should fire
    assert!(msg.contains("Did you mean 'path'"), "should suggest 'path': {msg}");
    assert!(msg.contains(CANONICAL_MODE_A_EXAMPLE), "should contain Mode A example: {msg}");
    assert!(msg.contains(CANONICAL_MODE_B_EXAMPLE), "should contain Mode B example: {msg}");
}


// ─── High-similarity actual content hint (#2 part 2) ─────────────────────

#[test]
fn test_high_similarity_shows_actual_content_single_line() {
    // File has 5 spaces between backtick and "when"; search has 1 space.
    // Similarity should be ~95%+ → hint includes copy-pastable actual content.
    let file_line = "/// - `Ok(None)`     when the key is missing";
    let (tmp, filename, _) = create_temp_file(&format!("line one\n{}\nline three\n", file_line));
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "/// - `Ok(None)` when the key is missing", "replace": "replaced" }]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(text.contains("Actual content (copy-pastable):"), "should include actual content: {text}");
    assert!(text.contains(file_line), "actual content should be the full file line: {text}");
}

#[test]
fn test_high_similarity_shows_actual_content_multiline() {
    // Multi-line search with minor whitespace diff → high similarity.
    let file_text = "fn foo() {\n    let x = 42;\n}";
    let (tmp, filename, _) = create_temp_file(&format!("before\n{}\nafter\n", file_text));
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "fn foo() {\n  let x = 42;\n}", "replace": "replaced" }]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(text.contains("Actual content"), "should include actual content for multiline: {text}");
}

#[test]
fn test_low_similarity_no_actual_content() {
    // Low similarity → no actual content hint.
    let (tmp, filename, _) = create_temp_file("alpha beta gamma\ndelta epsilon\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "completely different text here", "replace": "replaced" }]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(!text.contains("Actual content"), "low similarity should NOT include actual content: {text}");
}


// ─── Phase 1 (2026-04-27): error feedback + alias normalization ──────

#[test]
fn test_alias_old_text_new_text_normalized() {
    // AC-1b: oldText/newText silently rewritten to canonical search/replace.
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "oldText": "world", "newText": "there" }]
    }));

    assert!(!result.is_error, "alias edit should succeed: {}", result.content[0].text);
    let written = std::fs::read_to_string(tmp.path().join("test_file.txt")).unwrap();
    assert!(written.contains("hello there"), "expected text replaced: {written:?}");
}

#[test]
fn test_alias_find_with_normalized() {
    // AC-1b: `find` / `with` aliases also normalized.
    let (tmp, filename, _) = create_temp_file("foo bar baz\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "find": "bar", "with": "BAR" }]
    }));

    assert!(!result.is_error, "alias edit should succeed: {}", result.content[0].text);
    let written = std::fs::read_to_string(tmp.path().join("test_file.txt")).unwrap();
    assert!(written.contains("foo BAR baz"), "expected: {written:?}");
}

#[test]
fn test_alias_collision_rejected() {
    // AC-1b: alias AND canonical present → reject (do not silently drop).
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "world", "oldText": "hello", "replace": "x" }]
    }));

    assert!(result.is_error, "alias collision should error");
    let text = &result.content[0].text;
    assert!(text.contains("both alias") && text.contains("oldText") && text.contains("search"),
        "expected swap-conflict diagnostic: {text}");
}

#[test]
fn test_swap_or_already_applied_hint_fires_on_swap() {
    // AC-1a: classic search<->replace swap. The text the caller put in `replace`
    // is exactly the text that's already in the file → swap-detection hint must fire.
    let (tmp, filename, _) = create_temp_file("let x = 1;\nlet y = 2;\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        // OOPS: the agent put the new text in `search` and the existing text in `replace`.
        "edits": [{ "search": "let z = 3;", "replace": "let y = 2;" }]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(text.contains("swapped `search` and `replace`"),
        "expected swap hint, got: {text}");
}

#[test]
fn test_swap_hint_does_not_fire_when_replace_unrelated() {
    // Negative: when `replace` is genuinely new content not in the file,
    // the swap hint must stay silent so it doesn't drown legitimate errors.
    let (tmp, filename, _) = create_temp_file("alpha beta\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "missing literal", "replace": "unrelated novel content xyz" }]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(!text.contains("swapped `search` and `replace`"),
        "swap hint should NOT fire when replace is not already in file: {text}");
}

#[test]
fn test_unified_diff_hint_for_multiline_structural_mismatch() {
    // AC-2: multi-line, lengthy, structurally-close mismatch → unified diff
    // appears in error instead of the single-byte `First difference at byte N`.
    let file_content = "\
fn alpha() {\n    let x = 1;\n    let y = 2;\n    let z = 3;\n    println!(\"{}\", x + y + z);\n}\n";
    let (tmp, filename, _) = create_temp_file(file_content);
    let ctx = make_ctx(tmp.path());

    // 5 lines, > 80 chars, ~85% similarity (numbers differ).
    let stale_search = "fn alpha() {\n    let x = 9;\n    let y = 8;\n    let z = 7;\n    println!(\"{}\", x + y + z);\n}";

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": stale_search, "replace": "// gone\n" }]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(text.contains("Unified diff"), "expected unified diff hint, got: {text}");
    // And confirm it does NOT include the byte-offset hint for this case.
    assert!(!text.contains("First difference at byte"),
        "byte-offset hint should be suppressed when unified diff fires: {text}");
}

#[test]
fn test_edit_results_array_always_present() {
    // AC-5: editResults[] always populated for Mode B batches.
    let (tmp, filename, _) = create_temp_file("foo\nbar\nbaz\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            { "search": "foo", "replace": "FOO" },
            { "search": "bar", "replace": "BAR" },
        ]
    }));

    assert!(!result.is_error, "batch should succeed: {}", result.content[0].text);
    let payload: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let arr = payload["editResults"].as_array().expect("editResults must be present");
    assert_eq!(arr.len(), 2, "one entry per edit: {payload}");
    assert_eq!(arr[0]["idx"], 0);
    assert_eq!(arr[0]["matchCount"], 1);
    assert_eq!(arr[1]["idx"], 1);
    assert_eq!(arr[1]["matchCount"], 1);
}

#[test]
fn test_edit_results_match_count_reflects_replace_all() {
    // AC-5: per-edit matchCount reports actual replacement count, so a
    // greedy edit (occurrence:0) that hit more sites than the caller
    // intended is detectable without re-running.
    let (tmp, filename, _) = create_temp_file("x x x x\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "x", "replace": "y", "occurrence": 0 }]
    }));

    assert!(!result.is_error);
    let payload: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let arr = payload["editResults"].as_array().unwrap();
    assert_eq!(arr[0]["matchCount"], 4, "replace-all matched 4 sites: {payload}");
}

#[test]
fn test_expected_match_count_mismatch_aborts_before_write() {
    let (tmp, filename, path) = create_temp_file("x x x\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{
            "search": "x",
            "replace": "y",
            "occurrence": 0,
            "expectedMatchCount": 2,
        }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("expectedMatchCount is 2"));
    assert!(result.content[0].text.contains("matched 3"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "x x x\n");
}


#[test]
fn test_expected_match_count_accepts_all_edit_forms() {
    let (tmp, filename, path) = create_temp_file("x x\nanchor\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [
            {
                "search": "x",
                "replace": "y",
                "occurrence": 0,
                "expectedMatchCount": 2,
            },
            {
                "insertAfter": "anchor",
                "content": "tail",
                "expectedMatchCount": 1,
            },
        ],
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "y y\nanchor\ntail\n");

    let (tmp, filename, path) = create_temp_file("item1 item2\n");
    let ctx = make_ctx(tmp.path());
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "regex": true,
        "edits": [{
            "search": "item\\d",
            "replace": "entry",
            "occurrence": 0,
            "expectedMatchCount": 2,
        }],
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "entry entry\n");
}

#[test]
fn test_expected_match_count_accepts_zero_for_skipped_edit() {
    let (tmp, filename, path) = create_temp_file("unchanged\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{
            "search": "missing",
            "replace": "replacement",
            "skipIfNotFound": true,
            "expectedMatchCount": 0,
        }],
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "unchanged\n");
}

#[test]
fn test_expected_match_count_insert_mismatch_aborts_before_write() {
    let (tmp, filename, path) = create_temp_file("anchor\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{
            "insertAfter": "anchor",
            "content": "tail",
            "expectedMatchCount": 2,
        }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("matched 1"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "anchor\n");
}

#[test]
fn test_expected_match_count_mismatch_keeps_multi_file_batch_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::write(root.join("first.txt"), "x\n").unwrap();
    std::fs::write(root.join("second.txt"), "x x\n").unwrap();
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["first.txt", "second.txt"],
        "edits": [{
            "search": "x",
            "replace": "y",
            "occurrence": 0,
            "expectedMatchCount": 1,
        }],
    }));

    assert!(result.is_error);
    assert_eq!(std::fs::read_to_string(root.join("first.txt")).unwrap(), "x\n");
    assert_eq!(std::fs::read_to_string(root.join("second.txt")).unwrap(), "x x\n");
}

#[test]
fn test_expected_match_count_is_type_strict() {
    let invalid_values = [json!(-1), json!(1.5), json!("1")];
    for invalid_value in invalid_values {
        let (tmp, filename, path) = create_temp_file("x\n");
        let ctx = make_ctx(tmp.path());
        let result = handle_xray_edit(&ctx, &json!({
            "path": filename,
            "edits": [{
                "search": "x",
                "replace": "y",
                "expectedMatchCount": invalid_value,
            }],
        }));

        assert!(result.is_error);
        assert!(result.content[0].text.contains(
            "'expectedMatchCount' must be a non-negative integer"
        ));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "x\n");
    }
}


#[test]
fn test_git_internal_edits_are_rejected_before_side_effects() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::create_dir(root.join(".git")).unwrap();
    let config = root.join(".git/config");
    std::fs::write(&config, "old\n").unwrap();
    let ctx = make_ctx(&root);

    for dry_run in [false, true] {
        let result = handle_xray_edit(&ctx, &json!({
            "path": ".git/config",
            "dryRun": dry_run,
            "edits": [{ "search": "old", "replace": "new" }],
        }));

        assert!(result.is_error);
        assert!(result.content[0].text.contains("allowGitInternals=true"));
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "old\n");
    }

    let result = handle_xray_edit(&ctx, &json!({
        "path": ".git/hooks/pre-commit",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "hook\n" }],
    }));

    assert!(result.is_error);
    assert!(!root.join(".git/hooks").exists());
}


#[test]
fn test_git_internal_edit_override_allows_write_and_skips_reindex() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::create_dir(root.join(".git")).unwrap();
    let config = root.join(".git/config");
    std::fs::write(&config, "old\n").unwrap();
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "path": ".git/config",
        "allowGitInternals": true,
        "edits": [{ "search": "old", "replace": "new" }],
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "new\n");
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["writeStatus"], "committed");
    assert_eq!(response["reindexStatus"], "skipped");
    assert_eq!(response["reindexSkipReason"], "insideGitDir");
}

#[test]
fn test_git_internal_edit_override_is_type_strict() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::create_dir(root.join(".git")).unwrap();
    let config = root.join(".git/config");
    std::fs::write(&config, "old\n").unwrap();
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "path": ".git/config",
        "allowGitInternals": "true",
        "edits": [{ "search": "old", "replace": "new" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains(
        "Parameter 'allowGitInternals' must be a boolean"
    ));
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "old\n");
}

#[test]
fn test_git_internal_edit_rejects_directory_symlink_alias() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let git_dir = root.join(".git");
    std::fs::create_dir(&git_dir).unwrap();
    let config = git_dir.join("config");
    std::fs::write(&config, "old\n").unwrap();
    if !create_test_dir_symlink(&git_dir, &root.join("metadata")) {
        return;
    }
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "path": "metadata/config",
        "edits": [{ "search": "old", "replace": "new" }],
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("allowGitInternals=true"));
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "old\n");

    let result = handle_xray_edit(&ctx, &json!({
        "path": "metadata/config",
        "allowGitInternals": true,
        "edits": [{ "search": "old", "replace": "new" }],
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    let response: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(response["reindexSkipReason"], "insideGitDir");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "new\n");
}


#[cfg(unix)]
#[test]
fn test_git_internal_edit_rejects_symlink_parent_dotdot_alias() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let git_dir = root.join(".git");
    let child = git_dir.join("child");
    std::fs::create_dir_all(&child).unwrap();
    let config = git_dir.join("config");
    std::fs::write(&config, "old\n").unwrap();
    if !create_test_dir_symlink(&child, &root.join("metadata")) {
        return;
    }
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "path": "metadata/../config",
        "edits": [{ "search": "old", "replace": "new" }],
    }));

    assert!(result.is_error);
    assert!(
        result.content[0].text.contains("allowGitInternals=true"),
        "{}",
        result.content[0].text,
    );
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "old\n");
}

#[cfg(windows)]
#[test]
fn test_git_internal_edit_rejects_case_variant_on_windows() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::create_dir(root.join(".GIT")).unwrap();
    let config = root.join(".GIT/config");
    std::fs::write(&config, "old\n").unwrap();
    let ctx = make_ctx(&root);

    let result = handle_xray_edit(&ctx, &json!({
        "path": ".GIT/config",
        "edits": [{ "search": "old", "replace": "new" }],
    }));

    assert!(result.is_error);
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "old\n");
}


#[test]
fn test_unified_diff_hint_boundary_exactly_3_lines_and_over_80_bytes() {
    // AC-2 boundary: trigger is `candidate >= 3 lines && search > 80 bytes`.
    // Confirm the diff fires at the lower edge (3 lines) when search just
    // crosses 80 bytes (here: 87 bytes).
    let file_content = "alpha beta gamma delta epsilon\nzeta eta theta iota kappa\nlambda mu nu xi omicron!\n";
    let (tmp, filename, _) = create_temp_file(file_content);
    let ctx = make_ctx(tmp.path());

    // 3 lines, 81 bytes (>80), ~95% similarity (one numeral substituted in last line).
    let stale_search = "alpha beta gamma delta epsilon\nzeta eta theta iota kappa\nlambda mu nu xi 0micron!";
    assert!(stale_search.len() > 80, "sanity: search must exceed 80 bytes, got {}", stale_search.len());
    assert_eq!(stale_search.lines().count(), 3, "sanity: search must be 3 lines");

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": stale_search, "replace": "// gone\n" }]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(
        text.contains("Unified diff"),
        "unified diff must fire at the 3-line / >80-byte boundary: {text}"
    );
}

#[test]
fn test_unified_diff_hint_suppressed_when_only_2_lines() {
    // AC-2 boundary: 2-line candidate is below `>= 3 lines` gate even when
    // search text is long enough — the terser byte-offset hint must remain.
    let file_content = "alpha beta gamma delta epsilon zeta eta theta iota kappa\nlambda mu nu xi omicron pi rho sigma tau upsilon\n";
    let (tmp, filename, _) = create_temp_file(file_content);
    let ctx = make_ctx(tmp.path());

    // 2 lines, > 80 bytes, high similarity — only the line-count gate is below.
    let stale_search = "alpha beta gamma delta epsilon zeta eta theta iota kappa\nlambda mu nu xi 0micron pi rho sigma tau upsilon";
    assert!(stale_search.len() > 80);
    assert_eq!(stale_search.lines().count(), 2);

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": stale_search, "replace": "// gone\n" }]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(
        !text.contains("Unified diff"),
        "unified diff must NOT fire when candidate has only 2 lines: {text}"
    );
}


#[test]
fn test_swap_hint_substring_based_fast_on_large_file() {
    // Phase 1 follow-up (2026-04-27): swap detection used to run an
    // O(N·L) fuzzy similarity scan, adding ~7s per failed edit on 100KB+
    // files. Switched to O(N+L) exact substring (`str::contains`).
    // Lock-in: substring path on a ~70KB file must complete well under
    // 2s end-to-end (debug build, even under parallel test contention).
    // The remaining cost is the unrelated pre-existing
    // `nearest_match_hint` fuzzy scan; substring-only adds <1ms.
    use std::time::Instant;
    let big_content = "alpha beta gamma delta\n".repeat(3_000); // ~70KB / 3000 lines
    let (tmp, filename, _) = create_temp_file(&big_content);
    let ctx = make_ctx(tmp.path());

    let start = Instant::now();
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        // search is absent (long-enough literal not in file). replace is
        // a long substring that IS in the file → swap hint must fire.
        "edits": [{ "search": "missing-needle-XYZ-12345-NOT-PRESENT", "replace": "alpha beta gamma delta" }]
    }));
    let elapsed_ms = start.elapsed().as_millis();

    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(
        text.contains("swapped `search` and `replace`"),
        "swap hint must fire when replace text is in file: {text}"
    );
    assert!(
        elapsed_ms < 5000,
        "swap-detection on 70KB file took {elapsed_ms}ms; expected <5s. \
         If regressed, the fuzzy similarity scan likely returned to \
         swap_or_already_applied_hint — see the substring-vs-fuzzy decision. \
         Budget intentionally loose to absorb parallel-test contention; \
         substring path itself is sub-10ms."
    );
}

#[test]
fn test_swap_hint_skipped_for_short_replace_text() {
    // MIN_REPLACE_LEN_FOR_SWAP_HINT (= 8) guard: short replace strings
    // would trivially match in any non-trivial file ("x", "//", ";"),
    // drowning the legitimate "Text not found" diagnostic.
    let (tmp, filename, _) = create_temp_file("hello world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "missing", "replace": "hello" }]  // 5 chars < 8
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(
        !text.contains("swapped `search` and `replace`"),
        "swap hint must NOT fire for replace text shorter than MIN_REPLACE_LEN_FOR_SWAP_HINT: {text}"
    );
}


#[test]
fn test_swap_hint_silent_for_near_miss_replace_text() {
    // Phase 1 follow-up (2026-04-27): substring-only swap detection means
    // a `replace` with 1–2-char drift from existing content does NOT trigger
    // the targeted swap phrasing (the previous fuzzy 0.97 threshold would
    // have caught it). This is an intentional, narrow regression vs the
    // fuzzy variant — traded for a ~7s→<10ms perf win on the failure path.
    //
    // The realistic case where the swap-with-drift occurs is rare (the
    // agent must both (a) swap search↔replace AND (b) introduce a typo).
    // The common case — search has 1–2-char drift — is still surfaced via
    // `nearest_match_hint` (which scans search_text against the file with
    // the broader 0.80 threshold). This test locks in the substring-only
    // contract so a future revert to fuzzy detection would be caught.
    let (tmp, filename, _) = create_temp_file("hello beautiful world\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        // search is fully absent. replace has a 1-char drift from "hello
        // beautiful world" ("hello beauiful world" - 1 char missing) so
        // `str::contains` returns false even though similarity is ~95%.
        "edits": [{
            "search": "completely-missing-needle-XYZ",
            "replace": "hello beauiful world"
        }]
    }));

    assert!(result.is_error);
    let text = &result.content[0].text;
    assert!(
        !text.contains("swapped `search` and `replace`"),
        "swap hint must NOT fire on near-miss replace (substring-only \
         contract): {text}"
    );
    // And confirm SOMETHING useful is still in the error message — either
    // a nearest-match diagnostic from `nearest_match_hint` (if search is
    // close to anything in the file) or at minimum the bare "Text not
    // found" line. Either way, the user has actionable info.
    assert!(
        text.contains("not found"),
        "failure-path error must still surface 'not found' baseline: {text}"
    );
}


#[test]
fn test_generate_unified_diff_caps_at_2000_lines() {
    let original: String = (1..=5_000)
        .map(|i| format!("old line {}\n", i))
        .collect();
    let (tmp, filename, _) = create_temp_file(&original);
    let ctx = make_ctx(tmp.path());
    let new_body: String = (1..=5_000)
        .map(|i| format!("new line {}\n", i))
        .collect();

    let started = std::time::Instant::now();
    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 1, "endLine": 5000, "content": new_body }
        ],
        "dryRun": true
    }));
    let elapsed = started.elapsed();

    assert!(!result.is_error, "edit must succeed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["dryRun"], true);
    assert!(output.get("writeStatus").is_none());
    let diff = output["diff"].as_str().expect("diff");
    assert!(diff.contains("diff bounded"), "missing bounded marker: {diff}");
    assert!(diff.contains("not patch-applicable"));
    assert!(diff.contains("does not indicate edit status"));
    assert!(!diff.contains("Preview only"));
    assert!(diff.contains("-old line 1") && diff.contains("+new line 1"),
        "bounded diff must contain actual changes: {diff}");
    assert!(!diff.contains("diff omitted"), "large-file diff must not be fully omitted");
    assert!(output.get("linesAdded").is_some() && output.get("linesRemoved").is_some(),
        "line counts must remain on response");
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "bounded diff must be fast: took {:?}", elapsed
    );
}

#[test]
fn test_committed_bounded_diff_does_not_report_preview_only() {
    let original: String = (1..=2_500).map(|i| format!("line {i}\n")).collect();
    let (tmp, filename, path) = create_temp_file(&original);
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{
            "search": "line 1250",
            "replace": "changed 1250",
            "expectedMatchCount": 1
        }]
    }));

    assert!(!result.is_error, "edit must succeed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["dryRun"], false);
    assert_eq!(output["writeStatus"], "committed");
    let diff = output["diff"].as_str().expect("diff");
    assert!(diff.contains("diff bounded"), "{diff}");
    assert!(diff.contains("does not indicate edit status"), "{diff}");
    assert!(!diff.contains("Preview only"), "{diff}");
    assert!(std::fs::read_to_string(path).unwrap().contains("changed 1250\n"));
}

#[test]
fn test_generate_unified_diff_keeps_sparse_large_file_hunks() {
    let original: String = (1..=5_000).map(|i| format!("line {i}\n")).collect();
    let modified: String = (1..=5_000)
        .map(|i| match i {
            10 => "changed near start\n".to_string(),
            4_990 => "changed near end\n".to_string(),
            _ => format!("line {i}\n"),
        })
        .collect();

    let diff = generate_unified_diff("large.txt", &original, &modified);

    assert!(diff.contains("diff bounded"));
    assert!(diff.contains("-line 10\n+changed near start\n"));
    assert!(diff.contains("-line 4990\n+changed near end\n"));
    assert!(diff.contains("across 2 of 2 hunks; omitted 0 diff lines"));
    assert!(diff.contains("does not indicate edit status"));
    assert!(!diff.contains("Preview only"));
    assert!(!diff.contains("diff omitted"));
    assert!(diff.len() <= UNIFIED_DIFF_MAX_BYTES);
}

#[test]
fn test_generate_unified_diff_reports_large_file_hunk_cap() {
    let original: String = (1..=5_000).map(|i| format!("line {i}\n")).collect();
    let modified: String = (1..=5_000)
        .map(|i| {
            if i >= 100 && (i - 100) % 200 == 0 && i <= 3_900 {
                format!("changed {i}\n")
            } else {
                format!("line {i}\n")
            }
        })
        .collect();

    let diff = generate_unified_diff("many-hunks.txt", &original, &modified);

    assert!(diff.contains("across 16 of 20 hunks"), "{diff}");
    assert!(diff.contains("omitted 32 diff lines"), "{diff}");
    assert!(diff.contains("does not indicate edit status"), "{diff}");
    assert!(!diff.contains("Preview only"), "{diff}");
    assert!(diff.len() <= UNIFIED_DIFF_MAX_BYTES);
}

#[test]
fn test_generate_unified_diff_truncates_oversize_byte_payload() {
    // Bug #3 second cap: file is within UNIFIED_DIFF_MAX_LINES but the rendered
    // diff exceeds UNIFIED_DIFF_MAX_BYTES (256 KB). This shape is realistic for
    // minified bundles or generated tables — short on lines, very wide. The
    // diff must be truncated with a footer marker instead of returning the
    // full payload.
    let wide_old: String = (1..=400)
        .map(|i| format!("OLD-{:04}-{}\n", i, "x".repeat(800)))
        .collect();
    let (tmp, filename, _) = create_temp_file(&wide_old);
    let ctx = make_ctx(tmp.path());

    let wide_new: String = (1..=400)
        .map(|i| format!("NEW-{:04}-{}\n", i, "y".repeat(800)))
        .collect();

    let direct_diff = generate_unified_diff("wide.txt", &wide_old, &wide_new);
    assert!(
        direct_diff.len() <= UNIFIED_DIFF_MAX_BYTES,
        "diff plus footer must respect byte cap: {}",
        direct_diff.len()
    );
    assert!(direct_diff.contains("payload cap, not an edit-status signal"));
    assert!(direct_diff.contains("Use dryRun/writeStatus for the outcome"));
    assert!(!direct_diff.contains("was applied"));

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "operations": [
            { "startLine": 1, "endLine": 400, "content": wide_new }
        ],
        "dryRun": true
    }));

    assert!(!result.is_error, "edit must succeed: {}", result.content[0].text);
    let text = &result.content[0].text;
    assert!(
        text.contains("diff truncated"),
        "oversize byte diff must be truncated with marker, got prefix: {}",
        &text[..text.len().min(400)]
    );
    // Sanity: the response itself must still be bounded — not the unbounded
    // pre-fix shape where the full > 256 KB diff was inlined.
    assert!(
        text.len() < 600 * 1024,
        "response payload should stay bounded by the byte cap; len = {}",
        text.len()
    );
}


// ─── `lineEnding` parameter: preserve / lf / crlf ─────────────────────

fn assert_pure_crlf(path: &std::path::Path) {
    let raw = std::fs::read(path).unwrap();
    let crlf = raw.windows(2).filter(|w| *w == b"\r\n").count();
    let lf = raw.iter().filter(|b| **b == b'\n').count();
    assert!(crlf > 0, "expected CRLF endings, got {:?}", String::from_utf8_lossy(&raw));
    assert_eq!(crlf, lf, "bare LF left in file: {:?}", String::from_utf8_lossy(&raw));
}

fn assert_pure_lf(path: &std::path::Path) {
    let raw = std::fs::read(path).unwrap();
    assert!(raw.contains(&b'\n'), "expected LF endings, got {:?}", String::from_utf8_lossy(&raw));
    assert!(!raw.contains(&b'\r'), "CR left in file: {:?}", String::from_utf8_lossy(&raw));
}

fn parse_edit_response(result: &ToolCallResult) -> serde_json::Value {
    serde_json::from_str(&result.content[0].text).unwrap()
}

#[test]
fn test_line_ending_new_file_crlf() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "new.txt",
        "lineEnding": "crlf",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "first line\nsecond line" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["lineEnding"], "CRLF");
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_eq!(parsed["requestedLineEnding"], "crlf");
    assert!(parsed["originalLineEnding"].is_null());
    assert_eq!(parsed["lineEndingDecisionSource"], "explicit");
    assert_eq!(parsed["lineEndingChanged"], false);
    assert_pure_crlf(&tmp.path().join("new.txt"));
}

#[test]
fn test_line_ending_new_file_lf() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "new.txt",
        "lineEnding": "lf",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "first line\nsecond line" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingDecisionSource"], "explicit");
    assert_pure_lf(&tmp.path().join("new.txt"));
}

#[test]
fn test_line_ending_new_file_defaults_to_lf() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "new.txt",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "first line\nsecond line" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["requestedLineEnding"], "auto");
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingDecisionSource"], "fallback-lf");
    assert_pure_lf(&tmp.path().join("new.txt"));
}

#[test]
fn test_edit_recovery_crlf_literal_edits_preserve_utf8_prefix() {
    for prefix in ["\u{feff}", ""] {
        for (search, expected) in [("first", "X\r\nsecond\r\n"), ("second", "first\r\nX\r\n")] {
            let (tmp, file, path) = create_temp_file(&format!("{prefix}first\r\nsecond\r\n"));
            let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
                "path": file, "edits": [{"search": search, "replace": "X"}]
            }));
            assert!(!result.is_error, "{result:?}");
            let output = parse_edit_response(&result);
            assert_eq!(output["writeStatus"], "committed");
            assert_eq!(output["resultLineEnding"], "CRLF");
            assert_eq!(std::fs::read(path).unwrap(), format!("{prefix}{expected}").as_bytes());
        }
    }
}

#[test]
fn test_edit_recovery_crlf_operations_preserve_utf8_bom_metadata() {
    let source = "\u{feff}a\r\nb\r\n";
    for (operation, expected) in [
        (json!({"startLine": 1, "endLine": 1, "content": "X"}), "\u{feff}X\r\nb\r\n"),
        (json!({"startLine": 1, "endLine": 0, "content": "X"}), "\u{feff}X\r\na\r\nb\r\n"),
        (json!({"startLine": 1, "endLine": 1, "content": ""}), "\u{feff}b\r\n"),
        (json!({"startLine": 1, "endLine": 2, "content": ""}), "\u{feff}"),
        (json!({"startLine": 1, "endLine": 1, "content": "\u{feff}X"}), "\u{feff}X\r\nb\r\n"),
        (json!({"startLine": 1, "endLine": 1, "content": "\u{feff}"}), "\u{feff}\r\nb\r\n"),
        (json!({"startLine": 1, "endLine": 0, "content": "\u{feff}"}), "\u{feff}\r\na\r\nb\r\n"),
        (json!({"startLine": 2, "endLine": 2, "content": "X"}), "\u{feff}a\r\nX\r\n"),
    ] {
        let (tmp, file, path) = create_temp_file(source);
        let input_bytes = std::fs::read(&path).unwrap();
        assert_eq!(input_bytes, [0xEF, 0xBB, 0xBF, b'a', b'\r', b'\n', b'b', b'\r', b'\n']);
        let ctx = make_ctx(tmp.path());
        let dry_run = handle_xray_edit(&ctx, &json!({
            "path": file,
            "operations": [operation.clone()],
            "dryRun": true,
        }));
        assert!(!dry_run.is_error, "{dry_run:?}");
        let dry_run_response = parse_edit_response(&dry_run);
        assert_eq!(dry_run_response["sourceHash"], hash_bytes(&input_bytes));
        assert_eq!(dry_run_response["resultHash"], hash_bytes(expected.as_bytes()));
        assert_eq!(std::fs::read(&path).unwrap(), input_bytes);

        let result = handle_xray_edit(&ctx, &json!({
            "path": file,
            "operations": [operation],
        }));
        assert!(!result.is_error, "{result:?}");
        let response = parse_edit_response(&result);
        assert_eq!(response["writeStatus"], "committed");
        assert_eq!(response["resultLineEnding"], "CRLF");
        assert_eq!(response["resultHash"], hash_bytes(expected.as_bytes()));
        assert_eq!(std::fs::read(path).unwrap(), expected.as_bytes());
    }

    let (tmp, file, path) = create_temp_file("a\r\nb\r\n");
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": file,
        "operations": [{"startLine": 1, "endLine": 1, "content": "X"}],
    }));
    assert!(!result.is_error, "{result:?}");
    assert_eq!(std::fs::read(path).unwrap(), b"X\r\nb\r\n");
}

#[test]
fn test_edit_preserves_content_bom_when_deleting_preceding_line() {
    let expected = "\u{feff}\u{feff}b\r\n";

    let (tmp, file, path) = create_temp_file("\u{feff}a\r\n\u{feff}b\r\n");
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": file,
        "operations": [{"startLine": 1, "endLine": 1, "content": ""}],
    }));
    assert!(!result.is_error, "{result:?}");
    assert_eq!(std::fs::read(path).unwrap(), expected.as_bytes());

    let (tmp, file, path) = create_temp_file("\u{feff}a\r\n\u{feff}b\r\n");
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": file,
        "edits": [{"search": "a\n", "replace": ""}],
    }));
    assert!(!result.is_error, "{result:?}");
    assert_eq!(std::fs::read(path).unwrap(), expected.as_bytes());

    let (tmp, file, path) = create_temp_file("\u{feff}a\r\nb\r\n");
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": file,
        "edits": [{"search": "a", "replace": "\u{feff}X"}],
    }));
    assert!(!result.is_error, "{result:?}");
    assert_eq!(std::fs::read(path).unwrap(), "\u{feff}X\r\nb\r\n".as_bytes());

    let (tmp, file, path) = create_temp_file("\u{feff}a\r\na\r\n");
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": file,
        "edits": [{"search": "a", "replace": "\u{feff}X"}],
    }));
    assert!(!result.is_error, "{result:?}");
    assert_eq!(std::fs::read(path).unwrap(), "\u{feff}X\r\n\u{feff}X\r\n".as_bytes());

    let (tmp, file, path) = create_temp_file("\u{feff}a\r\nb\r\n");
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": file,
        "edits": [{"insertBefore": "a", "content": "\u{feff}X"}],
    }));
    assert!(!result.is_error, "{result:?}");
    assert_eq!(std::fs::read(path).unwrap(), "\u{feff}X\r\na\r\nb\r\n".as_bytes());

    let (tmp, file, path) = create_temp_file("\u{feff}a\r\nb\r\n");
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": file,
        "edits": [{"insertAfter": "a", "content": "\u{feff}X"}],
    }));
    assert!(!result.is_error, "{result:?}");
    assert_eq!(std::fs::read(path).unwrap(), "\u{feff}a\r\n\u{feff}X\r\nb\r\n".as_bytes());

    let (tmp, file, path) = create_temp_file("\u{feff}a\r\nb\r\n");
    let result = handle_xray_edit(&make_ctx(tmp.path()), &json!({
        "path": file,
        "edits": [{"search": "\u{feff}a", "replace": "A"}],
    }));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("omit it"));
    assert_eq!(std::fs::read(path).unwrap(), "\u{feff}a\r\nb\r\n".as_bytes());
}

#[test]
fn test_edit_insert_before_with_bom_content_is_idempotent() {
    let (tmp, file, path) = create_temp_file("\u{feff}a\r\nb\r\n");
    let ctx = make_ctx(tmp.path());
    let edit = json!({
        "path": file,
        "edits": [{"insertBefore": "a", "content": "\u{feff}X"}],
    });

    let first = handle_xray_edit(&ctx, &edit);
    assert!(!first.is_error, "{first:?}");
    let expected = "\u{feff}X\r\na\r\nb\r\n";
    assert_eq!(std::fs::read(&path).unwrap(), expected.as_bytes());

    let retry = handle_xray_edit(&ctx, &edit);
    assert!(!retry.is_error, "{retry:?}");
    assert!(retry.content[0].text.contains("alreadyApplied: content already present before anchor"));
    assert_eq!(std::fs::read(path).unwrap(), expected.as_bytes());
}

#[test]
fn test_edit_recovery_crlf_multi_file_operations_preserve_utf8_bom() {
    let tmp = tempfile::tempdir().unwrap();
    let first_path = create_named_temp_file(tmp.path(), "first.txt", "\u{feff}a\r\nb\r\n");
    let second_path = create_named_temp_file(tmp.path(), "second.txt", "\u{feff}c\r\nd\r\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["first.txt", "second.txt"],
        "operations": [{"startLine": 1, "endLine": 1, "content": "X"}],
    }));
    assert!(!result.is_error, "{result:?}");

    let response = parse_edit_response(&result);
    let results = response["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    for (file, (path, expected)) in results.iter().zip([
        (&first_path, "\u{feff}X\r\nb\r\n"),
        (&second_path, "\u{feff}X\r\nd\r\n"),
    ]) {
        assert_eq!(file["writeStatus"], "committed");
        assert_eq!(file["resultHash"], hash_bytes(expected.as_bytes()));
        assert_eq!(std::fs::read(path).unwrap(), expected.as_bytes());
    }
}

#[test]
fn test_line_ending_existing_crlf_preserved_without_param() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("crlf.txt");
    std::fs::write(&path, b"a\r\nb\r\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "crlf.txt",
        "edits": [{ "search": "a", "replace": "A" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["requestedLineEnding"], "preserve");
    assert_eq!(parsed["originalLineEnding"], "CRLF");
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_eq!(parsed["lineEndingDecisionSource"], "default-preserve");
    assert_eq!(parsed["lineEndingChanged"], false);
    assert_pure_crlf(&path);
}

#[test]
fn test_line_ending_existing_lf_preserved_without_param() {
    let (tmp, filename, path) = create_temp_file("a\nb\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "edits": [{ "search": "a", "replace": "A" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["originalLineEnding"], "LF");
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingDecisionSource"], "default-preserve");
    assert_eq!(parsed["lineEndingChanged"], false);
    assert_pure_lf(&path);
}

#[test]
fn test_line_ending_convert_lf_to_crlf_counts_as_change() {
    let (tmp, filename, path) = create_temp_file("a\nb\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "lineEnding": "crlf",
        "operations": []
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["writeStatus"], "committed");
    assert_eq!(parsed["lineEndingChanged"], true);
    assert_eq!(parsed["originalLineEnding"], "LF");
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_ne!(parsed["sourceHash"], parsed["resultHash"]);
    assert_eq!(parsed["diff"], "(line endings: LF -> CRLF)");
    assert_pure_crlf(&path);
}

#[test]
fn test_line_ending_convert_crlf_to_lf_counts_as_change() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("crlf.txt");
    std::fs::write(&path, b"a\r\nb\r\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "crlf.txt",
        "lineEnding": "lf",
        "operations": []
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["writeStatus"], "committed");
    assert_eq!(parsed["lineEndingChanged"], true);
    assert_eq!(parsed["diff"], "(line endings: CRLF -> LF)");
    assert_ne!(parsed["sourceHash"], parsed["resultHash"]);
    assert_pure_lf(&path);
}

#[test]
fn test_line_ending_crlf_inside_content_does_not_override_lf() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "new.txt",
        "lineEnding": "lf",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "first\r\nsecond" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    assert_pure_lf(&tmp.path().join("new.txt"));
}

#[test]
fn test_line_ending_lf_inside_content_does_not_override_crlf() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "new.txt",
        "lineEnding": "crlf",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "first\nsecond" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    assert_pure_crlf(&tmp.path().join("new.txt"));
}

#[test]
fn test_line_ending_preserve_rejected_for_new_file() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "new.txt",
        "lineEnding": "preserve",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "x" }]
    }));

    assert!(result.is_error, "{:?}", result);
    assert!(result.content[0].text.contains("does not exist yet"), "{}", result.content[0].text);
    assert!(!tmp.path().join("new.txt").exists());
}

#[test]
fn test_line_ending_invalid_value_rejected() {
    let (tmp, filename, _) = create_temp_file("a\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "lineEnding": "cr",
        "edits": [{ "search": "a", "replace": "A" }]
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("must be one of"), "{}", result.content[0].text);
}

#[test]
fn test_line_ending_wrong_type_rejected() {
    let (tmp, filename, _) = create_temp_file("a\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "lineEnding": 5,
        "edits": [{ "search": "a", "replace": "A" }]
    }));

    assert!(result.is_error);
    assert!(result.content[0].text.contains("'lineEnding' must be a string"), "{}", result.content[0].text);
}

#[test]
fn test_line_ending_value_is_case_insensitive() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "new.txt",
        "lineEnding": "CRLF",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "a\nb" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_pure_crlf(&tmp.path().join("new.txt"));
}

#[test]
fn test_line_ending_multi_file_preserve_keeps_each_format() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("lf.txt"), b"a\nb\n").unwrap();
    std::fs::write(tmp.path().join("crlf.txt"), b"a\r\nb\r\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["lf.txt", "crlf.txt"],
        "edits": [{ "search": "a", "replace": "A" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["results"][0]["resultLineEnding"], "LF");
    assert_eq!(parsed["results"][0]["lineEndingDecisionSource"], "default-preserve");
    assert_eq!(parsed["results"][1]["resultLineEnding"], "CRLF");
    assert_eq!(parsed["results"][1]["lineEndingDecisionSource"], "default-preserve");
    assert_pure_lf(&tmp.path().join("lf.txt"));
    assert_pure_crlf(&tmp.path().join("crlf.txt"));
}

#[test]
fn test_line_ending_multi_file_crlf_applies_to_every_file() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("one.txt"), b"a\nb\n").unwrap();
    std::fs::write(tmp.path().join("two.txt"), b"a\nb\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["one.txt", "two.txt"],
        "lineEnding": "crlf",
        "edits": [{ "search": "a", "replace": "A" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    for i in 0..2 {
        assert_eq!(parsed["results"][i]["resultLineEnding"], "CRLF");
        assert_eq!(parsed["results"][i]["lineEndingChanged"], true);
    }
    assert_pure_crlf(&tmp.path().join("one.txt"));
    assert_pure_crlf(&tmp.path().join("two.txt"));
}

#[test]
fn test_line_ending_dry_run_reports_same_decision_as_real_write() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());
    let args = json!({
        "path": "new.txt",
        "lineEnding": "crlf",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "a\nb" }]
    });

    let mut preview_args = args.clone();
    preview_args["dryRun"] = json!(true);
    let preview = handle_xray_edit(&ctx, &preview_args);
    assert!(!preview.is_error, "{:?}", preview);
    let preview_parsed = parse_edit_response(&preview);
    assert!(!tmp.path().join("new.txt").exists(), "dryRun must not write");

    let real = handle_xray_edit(&ctx, &args);
    assert!(!real.is_error, "{:?}", real);
    let real_parsed = parse_edit_response(&real);

    for field in ["requestedLineEnding", "originalLineEnding", "resultLineEnding", "lineEndingDecisionSource", "lineEndingChanged"] {
        assert_eq!(preview_parsed[field], real_parsed[field], "field {} diverged", field);
    }
    assert_pure_crlf(&tmp.path().join("new.txt"));
}

/// Stage 1 does not normalize mixed-EOL files: the existing pre-write rejection
/// still fires even when the caller asks for an explicit format.
#[test]
fn test_line_ending_mixed_file_still_rejected_with_explicit_format() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("mixed.txt");
    std::fs::write(&path, b"a\r\nb\nc\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "mixed.txt",
        "lineEnding": "crlf",
        "operations": []
    }));

    assert!(result.is_error, "{:?}", result);
    assert!(result.content[0].text.contains("mixed LF and CRLF"), "{}", result.content[0].text);
    assert_eq!(std::fs::read(&path).unwrap(), b"a\r\nb\nc\n");
}


/// A file with no line terminators is byte-identical under LF and CRLF, so a
/// format request cannot convert anything. The response must not claim it did.
#[test]
fn test_line_ending_file_without_terminators_reports_no_conversion() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("single.txt");
    std::fs::write(&path, b"hello").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "single.txt",
        "lineEnding": "crlf",
        "operations": []
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["writeStatus"], "unchanged");
    assert_eq!(parsed["sourceHash"], parsed["resultHash"]);
    assert!(parsed["originalLineEnding"].is_null());
    assert_eq!(parsed["lineEndingChanged"], false);
    assert_eq!(parsed["diff"], "(no changes)");
    assert_eq!(std::fs::read(&path).unwrap(), b"hello");
}

#[test]
fn test_line_ending_empty_file_reports_no_conversion() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("empty.txt");
    std::fs::write(&path, b"").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "empty.txt",
        "lineEnding": "crlf",
        "operations": []
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["writeStatus"], "unchanged");
    assert_eq!(parsed["lineEndingChanged"], false);
    assert_eq!(parsed["diff"], "(no changes)");
    assert_eq!(std::fs::read(&path).unwrap(), b"");
}

/// Boundary for `line_ending_only_diff`: asking for the format the file already
/// has must stay a no-op, not report a conversion.
#[test]
fn test_line_ending_same_format_request_is_a_no_op() {
    let (tmp, filename, path) = create_temp_file("a\nb\n");
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": filename,
        "lineEnding": "lf",
        "operations": []
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["writeStatus"], "unchanged");
    assert_eq!(parsed["lineEndingDecisionSource"], "explicit");
    assert_eq!(parsed["lineEndingChanged"], false);
    assert_eq!(parsed["diff"], "(no changes)");
    assert_eq!(parsed["sourceHash"], parsed["resultHash"]);
    assert_eq!(std::fs::read(&path).unwrap(), b"a\nb\n");
}

/// Explicit `preserve` on an existing file is distinguishable from an omitted
/// parameter through `lineEndingDecisionSource`.
#[test]
fn test_line_ending_explicit_preserve_on_existing_file() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("crlf.txt");
    std::fs::write(&path, b"a\r\nb\r\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "crlf.txt",
        "lineEnding": "preserve",
        "edits": [{ "search": "a", "replace": "A" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["requestedLineEnding"], "preserve");
    assert_eq!(parsed["lineEndingDecisionSource"], "preserve");
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_eq!(parsed["lineEndingChanged"], false);
    assert_pure_crlf(&path);
}

/// `preserve` + a path that does not exist must abort the whole batch during
/// validation — before any file is staged or written.
#[test]
fn test_line_ending_preserve_aborts_batch_before_any_write() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("one.txt"), b"a\nb\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "paths": ["one.txt", "missing.txt"],
        "lineEnding": "preserve",
        "edits": [{ "search": "a", "replace": "A" }]
    }));

    assert!(result.is_error, "{:?}", result);
    assert!(result.content[0].text.contains("does not exist yet"), "{}", result.content[0].text);
    assert_eq!(std::fs::read(tmp.path().join("one.txt")).unwrap(), b"a\nb\n",
        "first file must be untouched when a later path aborts the batch");
    assert!(!tmp.path().join("missing.txt").exists());
}


// ─── `lineEnding: auto` — Git working-tree policy ────────────────────────

/// Init a repo and neutralize every attribute and config source outside the
/// repository `.gitattributes`, so the host machine cannot decide the outcome.
/// A system-level gitattributes file is out of reach here — it is disabled only
/// by `GIT_ATTR_NOSYSTEM`, which is process-global — but Git ships none.
fn init_eol_repo(dir: &std::path::Path, config: &[(&str, &str)]) {
    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("git must be installed to run line-ending policy tests");
        assert!(status.success(), "git {:?} failed", args);
    };
    run(&["init"]);
    // An init template may have installed .git/info/attributes.
    let _ = std::fs::remove_file(dir.join(".git").join("info").join("attributes"));
    // Point the global attributes file at a known-empty one for this repo only.
    let empty_attributes = dir.join(".git").join("empty-attributes");
    std::fs::write(&empty_attributes, b"").unwrap();
    let empty_attributes = empty_attributes.to_string_lossy().replace('\\', "/");
    run(&["config", "core.attributesFile", &empty_attributes]);
    run(&["config", "core.autocrlf", "false"]);
    run(&["config", "core.eol", "native"]);
    for (key, value) in config {
        run(&["config", key, value]);
    }
}

fn create_new_file_with_auto(tmp: &tempfile::TempDir) -> serde_json::Value {
    let ctx = make_ctx(tmp.path());
    let result = handle_xray_edit(&ctx, &json!({
        "path": "new.txt",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "first\nsecond" }]
    }));
    assert!(!result.is_error, "{:?}", result);
    parse_edit_response(&result)
}

#[test]
fn test_auto_uses_gitattributes_eol_crlf() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text eol=crlf\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_eq!(parsed["lineEndingDecisionSource"], "gitattributes-eol");
    assert_pure_crlf(&tmp.path().join("new.txt"));
}

#[test]
fn test_auto_uses_gitattributes_eol_lf_over_autocrlf() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text eol=lf\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingDecisionSource"], "gitattributes-eol");
    assert_pure_lf(&tmp.path().join("new.txt"));
}

#[test]
fn test_auto_uses_autocrlf_with_text_auto() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text=auto\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_eq!(parsed["lineEndingDecisionSource"], "git-worktree-policy");
    assert_pure_crlf(&tmp.path().join("new.txt"));
}

/// The most common Windows shape: no `.gitattributes` at all, `core.autocrlf=true`.
#[test]
fn test_auto_uses_autocrlf_without_gitattributes() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true")]);

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_eq!(parsed["lineEndingDecisionSource"], "git-worktree-policy");
    assert_pure_crlf(&tmp.path().join("new.txt"));
}

#[test]
fn test_auto_autocrlf_input_resolves_to_lf() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "input")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text=auto\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingDecisionSource"], "git-worktree-policy");
    assert_pure_lf(&tmp.path().join("new.txt"));
}

#[test]
fn test_auto_core_eol_crlf_with_declared_text() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.eol", "crlf")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_eq!(parsed["lineEndingDecisionSource"], "git-worktree-policy");
    assert_pure_crlf(&tmp.path().join("new.txt"));
}

/// Declared `text` with no explicit `core.eol` follows the platform default,
/// which is CRLF on Windows and LF everywhere else.
#[test]
fn test_auto_declared_text_uses_platform_default() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    let path = tmp.path().join("new.txt");
    assert_eq!(parsed["lineEndingDecisionSource"], "git-worktree-policy");
    if cfg!(windows) {
        assert_eq!(parsed["resultLineEnding"], "CRLF");
        assert_pure_crlf(&path);
    } else {
        assert_eq!(parsed["resultLineEnding"], "LF");
        assert_pure_lf(&path);
    }
}

/// gitattributes(5) backwards compatibility: `crlf=input` maps to `eol=lf`,
/// which must win over `core.autocrlf=true`. `git check-attr text eol` does not
/// surface the legacy attribute, so this is a real divergence risk.
#[test]
fn test_auto_honors_legacy_crlf_input_attribute() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* crlf=input\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingDecisionSource"], "gitattributes-eol");
    assert_pure_lf(&tmp.path().join("new.txt"));
}

/// Legacy `crlf` maps to `text`, so `core.eol` decides the working-tree format.
#[test]
fn test_auto_honors_legacy_crlf_set_attribute() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.eol", "crlf")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* crlf\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_eq!(parsed["lineEndingDecisionSource"], "git-worktree-policy");
    assert_pure_crlf(&tmp.path().join("new.txt"));
}

/// A modern attribute suppresses the legacy one entirely: Git resolves
/// `text=auto crlf=input` to `text=auto` with no `eol`, so `core.autocrlf=true`
/// still yields CRLF. Mapping the legacy `input` here would produce LF and
/// re-create the `core.safecrlf` failure this feature exists to prevent.
#[test]
fn test_auto_modern_attribute_suppresses_legacy_crlf() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text=auto crlf=input\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_eq!(parsed["lineEndingDecisionSource"], "git-worktree-policy");
    assert_pure_crlf(&tmp.path().join("new.txt"));
}


/// Legacy `-crlf` maps to `-text`: Git converts nothing.
#[test]
fn test_auto_honors_legacy_negated_crlf_attribute() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* -crlf\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingDecisionSource"], "fallback-lf");
    assert_pure_lf(&tmp.path().join("new.txt"));
}

/// The binary probe only reads the first 8 KiB, so a NUL further into a file
/// has always been editable. The write-side NUL guard inspects request text
/// only and must not retroactively reject such a file.
#[test]
fn test_existing_file_with_late_nul_stays_editable() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("late-nul.txt");
    let mut content = "a\n".repeat(5000); // 10 KB before the NUL
    content.push_str("marker\u{0}tail\n");
    std::fs::write(&path, content.as_bytes()).unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "late-nul.txt",
        "edits": [{ "search": "marker", "replace": "MARKER" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let written = std::fs::read(&path).unwrap();
    assert!(written.contains(&0), "the pre-existing NUL must survive the edit");
    assert!(String::from_utf8_lossy(&written).contains("MARKER"));
}


/// A NUL byte would make the file unreadable by xray_edit and would flip Git's
/// `text=auto` detection to binary, invalidating the resolved format.
#[test]
fn test_nul_in_content_is_rejected_before_any_write() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "binary.txt",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "a\u{0}b" }]
    }));

    assert!(result.is_error, "{:?}", result);
    assert!(result.content[0].text.contains("NUL byte"), "{}", result.content[0].text);
    assert!(!tmp.path().join("binary.txt").exists(), "nothing must be written");
}


/// `-text` means Git writes the bytes through untouched, so there is no policy
/// to follow even with `core.autocrlf=true`.
#[test]
fn test_auto_binary_attribute_falls_back_to_lf() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "*.txt -text\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingDecisionSource"], "fallback-lf");
    assert_pure_lf(&tmp.path().join("new.txt"));
}

/// A pattern that does not match the target must not leak into the decision.
#[test]
fn test_auto_ignores_non_matching_gitattributes_pattern() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[]);
    std::fs::write(tmp.path().join(".gitattributes"), "*.ps1 text eol=crlf\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingDecisionSource"], "fallback-lf");
    assert_pure_lf(&tmp.path().join("new.txt"));
}

#[test]
fn test_auto_no_policy_falls_back_to_lf() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[]);

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingDecisionSource"], "fallback-lf");
    assert_pure_lf(&tmp.path().join("new.txt"));
}

#[test]
fn test_auto_outside_git_worktree_falls_back_to_lf() {
    let tmp = tempfile::tempdir().unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingDecisionSource"], "fallback-lf");
    assert_pure_lf(&tmp.path().join("new.txt"));
}

/// Nested directories still resolve against the worktree root above them.
#[test]
fn test_auto_resolves_for_nested_new_directory() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text=auto\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "deep/nested/new.txt",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "a\nb" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["resultLineEnding"], "CRLF");
    assert_eq!(parsed["lineEndingDecisionSource"], "git-worktree-policy");
    assert_pure_crlf(&tmp.path().join("deep").join("nested").join("new.txt"));
}

/// The write follows a directory symlink, so the policy must come from the
/// repository the bytes actually land in — not from the lexical path.
#[test]
fn test_auto_follows_directory_symlink_into_another_repository() {
    let lf_repo = tempfile::tempdir().unwrap();
    init_eol_repo(lf_repo.path(), &[]);

    let crlf_repo = tempfile::tempdir().unwrap();
    init_eol_repo(crlf_repo.path(), &[("core.autocrlf", "true")]);
    std::fs::write(crlf_repo.path().join(".gitattributes"), "* text=auto\n").unwrap();
    let destination = crlf_repo.path().join("nested");
    std::fs::create_dir(&destination).unwrap();

    if !create_test_dir_symlink(&destination, &lf_repo.path().join("linked")) {
        return; // Windows without the symlink privilege
    }

    let ctx = make_ctx(lf_repo.path());
    let result = handle_xray_edit(&ctx, &json!({
        "path": "linked/new.txt",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "a\nb" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(
        parsed["resultLineEnding"], "CRLF",
        "policy must come from the repository the symlink points into, not the one containing the link"
    );
    assert_eq!(parsed["lineEndingDecisionSource"], "git-worktree-policy");
    assert_pure_crlf(&destination.join("new.txt"));
}

/// `auto` on an existing file is `preserve` — the repository policy must not
/// silently rewrite a file that already has a format.
#[test]
fn test_auto_on_existing_file_preserves_format() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text=auto\n").unwrap();
    let path = tmp.path().join("lf.txt");
    std::fs::write(&path, b"a\nb\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "lf.txt",
        "lineEnding": "auto",
        "edits": [{ "search": "a", "replace": "A" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["requestedLineEnding"], "auto");
    assert_eq!(parsed["lineEndingDecisionSource"], "preserve");
    assert_eq!(parsed["resultLineEnding"], "LF");
    assert_eq!(parsed["lineEndingChanged"], false);
    assert_pure_lf(&path);
}

#[test]
fn test_auto_dry_run_matches_real_write() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text=auto\n").unwrap();
    let ctx = make_ctx(tmp.path());
    let args = json!({
        "path": "new.txt",
        "lineEnding": "auto",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "a\nb" }]
    });

    let mut preview_args = args.clone();
    preview_args["dryRun"] = json!(true);
    let preview = handle_xray_edit(&ctx, &preview_args);
    assert!(!preview.is_error, "{:?}", preview);
    let preview_parsed = parse_edit_response(&preview);
    assert!(!tmp.path().join("new.txt").exists(), "dryRun must not write");

    let real = handle_xray_edit(&ctx, &args);
    assert!(!real.is_error, "{:?}", real);
    let real_parsed = parse_edit_response(&real);

    for field in ["requestedLineEnding", "resultLineEnding", "lineEndingDecisionSource"] {
        assert_eq!(preview_parsed[field], real_parsed[field], "field {} diverged", field);
    }
    assert_eq!(real_parsed["resultLineEnding"], "CRLF");
    assert_pure_crlf(&tmp.path().join("new.txt"));
}

/// An explicit format still wins over the repository policy.
#[test]
fn test_explicit_lf_overrides_repository_policy() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text=auto\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "new.txt",
        "lineEnding": "lf",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "a\nb" }]
    }));

    assert!(!result.is_error, "{:?}", result);
    let parsed = parse_edit_response(&result);
    assert_eq!(parsed["lineEndingDecisionSource"], "explicit");
    assert_pure_lf(&tmp.path().join("new.txt"));
}

/// The acceptance case the whole feature exists for: a file created by
/// xray_edit must survive `git add` under core.safecrlf without any override.
#[test]
fn test_auto_created_file_passes_git_add_under_safecrlf() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true"), ("core.safecrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text=auto\n").unwrap();

    let parsed = create_new_file_with_auto(&tmp);
    assert_eq!(parsed["resultLineEnding"], "CRLF");

    let output = std::process::Command::new("git")
        .current_dir(tmp.path())
        .args(["add", "new.txt"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git add must succeed without disabling safecrlf: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Control for the test above: the same repository rejects an LF file, which is
/// the failure the `auto` policy removes.
#[test]
fn test_safecrlf_still_rejects_an_lf_file_in_a_crlf_repository() {
    let tmp = tempfile::tempdir().unwrap();
    init_eol_repo(tmp.path(), &[("core.autocrlf", "true"), ("core.safecrlf", "true")]);
    std::fs::write(tmp.path().join(".gitattributes"), "* text=auto\n").unwrap();
    let ctx = make_ctx(tmp.path());

    let result = handle_xray_edit(&ctx, &json!({
        "path": "forced.txt",
        "lineEnding": "lf",
        "operations": [{ "startLine": 1, "endLine": 0, "content": "a\nb" }]
    }));
    assert!(!result.is_error, "{:?}", result);

    let output = std::process::Command::new("git")
        .current_dir(tmp.path())
        .args(["add", "forced.txt"])
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "an LF file in this repository is exactly what safecrlf is meant to reject"
    );
}

