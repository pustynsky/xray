use super::*;
use super::super::arg_validation::STRICT_ARGS_ENV_LOCK;


#[test]
fn test_json_to_string_happy_path() {
    let v = json!({"key": "value", "num": 42});
    let result = json_to_string(&v);
    assert!(result.contains("key"));
    assert!(result.contains("42"));
}

#[test]
fn test_json_to_string_returns_valid_json() {
    let v = json!({"ok": true});
    let result = json_to_string(&v);
    let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(parsed["ok"], true);
}

#[test]
fn test_sorted_intersect_empty_left() {
    assert_eq!(sorted_intersect(&[], &[1, 2, 3]), Vec::<u32>::new());
}

#[test]
fn test_sorted_intersect_empty_right() {
    assert_eq!(sorted_intersect(&[1, 2, 3], &[]), Vec::<u32>::new());
}

#[test]
fn test_sorted_intersect_both_empty() {
    assert_eq!(sorted_intersect(&[], &[]), Vec::<u32>::new());
}

#[test]
fn test_sorted_intersect_disjoint() {
    assert_eq!(sorted_intersect(&[1, 3, 5], &[2, 4, 6]), Vec::<u32>::new());
}

#[test]
fn test_normalize_path_sep() {
    assert_eq!(normalize_path_sep(r"C:\foo\bar"), "C:/foo/bar");
}

#[test]
fn test_is_under_dir_basic() {
    assert!(is_under_dir("C:/Repos/MyProject/src/file.cs", "C:/Repos/MyProject"));
}

#[test]
fn test_is_under_dir_case_insensitive() {
    assert!(is_under_dir("C:/repos/myproject/src/file.cs", "C:/Repos/MyProject"));
}

#[test]
fn test_is_under_dir_not_prefix_of_different_dir() {
    assert!(!is_under_dir("C:/Repos/MainProjectExtra/file.cs", "C:/Repos/MainProject"));
}

#[test]
fn test_is_under_dir_exact_match() {
    assert!(!is_under_dir("C:/Repos/MainProject", "C:/Repos/MainProject"));
}

#[test]
fn test_validate_search_dir_exact_match() {
    // Use a real temp directory so canonicalize works on all platforms
    let tmp = tempfile::tempdir().unwrap();
    let dir_str = tmp.path().to_string_lossy().to_string();
    let result = validate_search_dir(&dir_str, &dir_str);
    assert!(result.is_ok());
    assert!(result.unwrap().is_none());
}

#[test]
fn test_validate_search_dir_outside_rejects() {
    // Use two real sibling temp directories — neither is a subdirectory of the other
    let parent = std::env::temp_dir();
    let dir_a = parent.join(format!("xray_vsd_a_{}_{}", std::process::id(),
        std::sync::atomic::AtomicU64::new(0).fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let dir_b = parent.join(format!("xray_vsd_b_{}_{}", std::process::id(),
        std::sync::atomic::AtomicU64::new(0).fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    let result = validate_search_dir(
        &dir_a.to_string_lossy(),
        &dir_b.to_string_lossy(),
    );
    assert!(result.is_err(), "Sibling directories should be rejected");
    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}

#[test]
fn test_grouped_line_content_single_group() {
    let lines = vec!["line0", "line1", "line2", "line3", "line4"];
    let mut to_show = BTreeSet::new();
    to_show.insert(1);
    to_show.insert(2);
    to_show.insert(3);
    let mut match_set = HashSet::new();
    match_set.insert(2);

    let result = build_grouped_line_content(&to_show, &lines, &match_set);
    let groups = result.as_array().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["startLine"], 2);
    assert_eq!(groups[0]["lines"].as_array().unwrap().len(), 3);
}

#[test]
fn test_grouped_line_content_two_groups() {
    let lines = vec!["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
    let mut to_show = BTreeSet::new();
    to_show.insert(1);
    to_show.insert(2);
    to_show.insert(7);
    to_show.insert(8);
    let mut match_set = HashSet::new();
    match_set.insert(1);
    match_set.insert(8);

    let result = build_grouped_line_content(&to_show, &lines, &match_set);
    let groups = result.as_array().unwrap();
    assert_eq!(groups.len(), 2);
}

#[test]
fn test_grouped_line_content_no_matches() {
    let lines = vec!["a", "b", "c"];
    let mut to_show = BTreeSet::new();
    to_show.insert(0);
    let match_set = HashSet::new();

    let result = build_grouped_line_content(&to_show, &lines, &match_set);
    let groups = result.as_array().unwrap();
    assert_eq!(groups.len(), 1);
    assert!(groups[0].get("matchIndices").is_none());
}

#[test]
fn test_grouped_line_content_empty() {
    let lines: Vec<&str> = vec![];
    let to_show = BTreeSet::new();
    let match_set = HashSet::new();

    let result = build_grouped_line_content(&to_show, &lines, &match_set);
    let groups = result.as_array().unwrap();
    assert!(groups.is_empty());
}

#[test]
fn test_grouped_line_content_multiple_matches_in_group() {
    let lines = vec!["a", "b", "c", "d", "e"];
    let mut to_show = BTreeSet::new();
    for i in 0..5 { to_show.insert(i); }
    let mut match_set = HashSet::new();
    match_set.insert(1);
    match_set.insert(3);

    let result = build_grouped_line_content(&to_show, &lines, &match_set);
    let groups = result.as_array().unwrap();
    assert_eq!(groups.len(), 1);
    let indices = groups[0]["matchIndices"].as_array().unwrap();
    assert_eq!(indices.len(), 2);
}

#[test]
fn test_context_lines_calculation() {
    let content = (0..20).map(|i| format!("line {}", i)).collect::<Vec<_>>().join("\n");
    let match_lines = vec![10u32]; // line 10 (1-based)
    let result = build_line_content_from_matches(&content, &match_lines, 2);
    let groups = result.as_array().unwrap();
    assert_eq!(groups.len(), 1);
    // Should show lines 8-12 (5 lines: 2 before + match + 2 after)
    let lines = groups[0]["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 5);
}

#[test]
fn test_context_lines_at_file_boundaries() {
    let content = "line1\nline2\nline3";
    let match_lines = vec![1u32];
    let result = build_line_content_from_matches(content, &match_lines, 5);
    let groups = result.as_array().unwrap();
    assert_eq!(groups.len(), 1);
    let lines = groups[0]["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 3); // can't go before line 1
}

#[test]
fn test_context_merges_overlapping_ranges() {
    let content = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10";
    assert_eq!(build_line_content_from_matches(content, &[5, 7], 2), json!([
        {"startLine": 3, "lines": ["3", "4", "5", "6", "7", "8", "9"], "matchIndices": [2, 4]}
    ]));
    assert_eq!(build_line_content_from_matches(content, &[1, 10], 2), json!([
        {"startLine": 1, "lines": ["1", "2", "3"], "matchIndices": [0]},
        {"startLine": 8, "lines": ["8", "9", "10"], "matchIndices": [2]}
    ]));
}

// ─── Response truncation tests ──────────────────────────────────

#[test]
fn test_truncate_small_response_unchanged() {
    let output = json!({
        "files": [{"path": "a.cs", "lines": [1, 2, 3]}],
        "summary": {"totalFiles": 1}
    });
    let result = truncate_large_response(output.clone(), DEFAULT_MAX_RESPONSE_BYTES);
    // Small response should be unchanged
    assert_eq!(result, output);
}

#[test]
fn test_truncate_caps_lines_per_file() {
    // Build a response with files having many lines
    let many_lines: Vec<u32> = (1..=200).collect();
    let mut files = Vec::new();
    for i in 0..100 {
        files.push(json!({
            "path": format!("/some/very/long/path/to/file_{}.cs", i),
            "score": 0.5,
            "occurrences": 200,
            "lines": many_lines,
        }));
    }
    let output = json!({
        "files": files,
        "summary": {"totalFiles": 100, "totalOccurrences": 20000}
    });

    let result = truncate_large_response(output, DEFAULT_MAX_RESPONSE_BYTES);
    let result_str = serde_json::to_string(&result).unwrap();

    // Should be truncated
    assert!(result.get("summary").unwrap().get("responseTruncated").is_some(),
        "Expected responseTruncated in summary");

    // Lines per file should be capped
    if let Some(files) = result.get("files").and_then(|f| f.as_array()) {
        for file in files {
            if let Some(lines) = file.get("lines").and_then(|l| l.as_array()) {
                assert!(lines.len() <= MAX_LINES_PER_FILE,
                    "Lines array should be capped to {}", MAX_LINES_PER_FILE);
            }
        }
    }

    // Final size should be under budget
    assert!(result_str.len() <= DEFAULT_MAX_RESPONSE_BYTES + 500, // small tolerance for metadata
        "Response {} bytes should be near budget {}", result_str.len(), DEFAULT_MAX_RESPONSE_BYTES);
}

#[test]
fn test_truncate_caps_matched_tokens() {
    let many_tokens: Vec<String> = (0..500).map(|i| format!("token_{}", i)).collect();
    let mut files = Vec::new();
    for i in 0..50 {
        files.push(json!({
            "path": format!("/path/file_{}.cs", i),
            "lines": [1, 2, 3],
        }));
    }
    let output = json!({
        "files": files,
        "summary": {
            "totalFiles": 50,
            "matchedTokens": many_tokens,
        }
    });

    let initial_size = serde_json::to_string(&output).unwrap().len();
    if initial_size > DEFAULT_MAX_RESPONSE_BYTES {
        let result = truncate_large_response(output, DEFAULT_MAX_RESPONSE_BYTES);
        if let Some(tokens) = result.get("summary")
            .and_then(|s| s.get("matchedTokens"))
            .and_then(|t| t.as_array())
        {
            assert!(tokens.len() <= MAX_MATCHED_TOKENS,
                "matchedTokens should be capped to {}", MAX_MATCHED_TOKENS);
        }
    }
}

#[test]
fn test_truncate_preserves_capped_line_content_preview_when_budget_allows() {
    let output = json!({
        "files": [{
            "path": "/path/file.cs",
            "lines": (1..=120).collect::<Vec<_>>(),
            "lineContent": [{
                "startLine": 1,
                "lines": (0..120)
                    .map(|j| format!("    some long preview source line {:03} with enough text to exceed the original budget", j))
                    .collect::<Vec<_>>(),
                "matchIndices": (0..120).collect::<Vec<_>>(),
            }],
        }],
        "summary": {"totalFiles": 1}
    });

    let budget = DEFAULT_MAX_RESPONSE_BYTES / 2;
    let initial_size = serde_json::to_string(&output).unwrap().len();
    assert!(initial_size > budget, "test response must start over budget");

    let result = truncate_large_response(output, budget);
    let files = result.get("files").and_then(|f| f.as_array()).unwrap();
    let file = &files[0];

    assert!(file.get("lineContent").is_some(), "lineContent preview should be preserved");
    assert!(file.get("lineContentOmitted").is_none(), "lineContent should not be dropped when capped preview fits");
    assert!(file["lineContentLinesOmitted"].as_u64().unwrap() > 0,
        "lineContentLinesOmitted should record the preview cap");

    let line_content = file["lineContent"].as_array().unwrap();
    let preview_lines = line_content[0]["lines"].as_array().unwrap();
    assert!(preview_lines.len() <= MAX_LINE_CONTENT_LINES_PER_FILE,
        "lineContent preview should be capped to {} source lines", MAX_LINE_CONTENT_LINES_PER_FILE);
    let match_indices = line_content[0]["matchIndices"].as_array().unwrap();
    assert!(match_indices.len() <= MAX_LINES_PER_FILE,
        "lineContent match indices should stay aligned with capped match lines");
}

#[test]
fn test_truncate_removes_line_content_only_when_capped_preview_exceeds_budget() {
    let output = json!({
        "files": [{
            "path": "/path/file.cs",
            "lines": (1..=200).collect::<Vec<_>>(),
            "lineContent": [{
                "startLine": 1,
                "lines": (0..200).map(|_| "x".repeat(1024)).collect::<Vec<_>>(),
                "matchIndices": (0..200).collect::<Vec<_>>(),
            }],
        }],
        "summary": {"totalFiles": 1}
    });

    let result = truncate_large_response(output, 1024);
    let files = result.get("files").and_then(|f| f.as_array()).unwrap();
    let file = &files[0];

    assert!(file.get("lineContent").is_none(),
        "lineContent should be removed only as a final fallback");
    assert_eq!(file["lineContentOmitted"], true);
}

#[test]
fn test_truncate_reduces_file_count() {
    // Build a response with 1000 files — way over budget
    let mut files = Vec::new();
    for i in 0..1000 {
        files.push(json!({
            "path": format!("/some/long/path/to/deeply/nested/file_number_{}.cs", i),
            "score": 0.001,
            "occurrences": 1,
            "lines": [1],
        }));
    }
    let output = json!({
        "files": files,
        "summary": {"totalFiles": 1000, "totalOccurrences": 1000}
    });

    let result = truncate_large_response(output, DEFAULT_MAX_RESPONSE_BYTES);
    let result_files = result.get("files").and_then(|f| f.as_array()).unwrap();
    assert!(result_files.len() < 1000,
        "File count should be reduced from 1000, got {}", result_files.len());

    // Summary should indicate truncation
    let summary = result.get("summary").unwrap();
    assert_eq!(summary.get("responseTruncated").and_then(|v| v.as_bool()), Some(true));
    assert!(summary.get("truncationReason").is_some());
    assert!(summary.get("hint").is_some());
}

#[test]
fn test_truncate_response_if_needed_small() {
    let small = ToolCallResult::success(r#"{"files":[],"summary":{"totalFiles":0}}"#.to_string());
    let result = truncate_response_if_needed(small, DEFAULT_MAX_RESPONSE_BYTES);
    assert!(!result.is_error);
}

#[test]
fn test_inject_response_guidance_creates_summary() {
    let result = ToolCallResult::success(r#"{"files":[]}"#.to_string());
    let ctx = HandlerContext::default();
    let result = inject_response_guidance(result, "xray_grep", "rs, md", &ctx);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output.get("summary").is_some());
    let reminder = output["summary"]["policyReminder"].as_str().unwrap();
    assert!(reminder.contains("XRAY_POLICY"), "should contain policy header");
    assert!(reminder.contains("[rs, md]"), "should list indexed extensions in VIOLATION clause");
    assert!(reminder.contains("REQUIRED:"), "should use imperative REQUIRED directive");
    assert!(output["summary"]["nextStepHint"].as_str().is_some());
}

#[test]
fn test_inject_response_guidance_preserves_existing_next_step_hint() {
    let result = ToolCallResult::success(r#"{"files":[],"summary":{"nextStepHint":"custom"}}"#.to_string());
    let ctx = HandlerContext::default();
    let result = inject_response_guidance(result, "xray_grep", "rs, md", &ctx);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(output["summary"]["nextStepHint"].as_str(), Some("custom"));
    assert!(output["summary"]["policyReminder"].as_str().is_some());
}

#[test]
fn test_inject_response_guidance_grep_parser_active_file_hint() {
    let ctx = HandlerContext {
        server_ext: "cs,md".to_string(),
        def_extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    let result = ToolCallResult::success(json!({
        "files": [{"path": "src/UserService.cs", "occurrences": 1}],
        "summary": {"totalFiles": 1}
    }).to_string());

    let result = inject_response_guidance_with_args(result, "xray_grep", &ctx.server_ext, &ctx,
        Some(&json!({"terms": ["Service"], "excludeDir": ["excluded"]})));
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let query = &output["summary"]["nextStepQuery"];
    super::super::arg_validation::assert_generated_query("xray_definitions", &query["args"]);
    assert_eq!(query["args"]["excludeDir"], json!(["excluded"]));
    assert_eq!(query["args"]["includeBody"], false);
    assert!(query["args"].get("maxBodyLines").is_none());
    assert_eq!(query["semanticsChanged"], true);
    assert!(query["reason"].as_str().unwrap().contains("Optional symbol map"));
    assert!(query["reason"].as_str().unwrap().contains("first returned file"));
    let hint = output["summary"]["nextStepHint"].as_str().unwrap();
    assert!(hint.starts_with("Next: optional"));
    assert!(hint.contains("Identified targets can be read directly"));
}

#[test]
fn test_optional_next_step_hints_preserve_legacy_prefix_label() {
    let ctx = HandlerContext { server_ext: "rs".to_string(), ..Default::default() };
    for tool in ["xray_grep", "xray_fast", "xray_definitions", "xray_callers",
        "xray_edit", "xray_git_history"] {
        let result = ToolCallResult::success(json!({"items": [], "summary": {}}).to_string());
        let result = inject_response_guidance(result, tool, &ctx.server_ext, &ctx);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let hint = output["summary"]["nextStepHint"].as_str().unwrap();
        assert!(hint.starts_with("Next: if "), "{tool}: {hint}");
    }
}

#[test]
fn test_inject_response_guidance_grep_sql_hint_requires_active_parser() {
    for active in [false, true] {
        let ctx = HandlerContext {
            server_ext: "sql".to_string(),
            def_extensions: if active { vec!["sql".to_string()] } else { vec![] },
            ..Default::default()
        };
        let result = ToolCallResult::success(json!({
            "files": [{"path": "db/usp_Compute.sql", "occurrences": 1}],
            "summary": {"totalFiles": 1},
        }).to_string());
        let args = json!({"terms": ["Compute"], "file": ["db/usp_Compute.sql"], "excludeDir": ["excluded"]});
        let result = inject_response_guidance_with_args(result, "xray_grep", &ctx.server_ext, &ctx, Some(&args));
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        if active {
            let query = &output["summary"]["nextStepQuery"];
            assert_eq!(query["tool"], "xray_definitions");
            assert_eq!(query["args"]["excludeDir"], args["excludeDir"]);
            assert_eq!(query["args"]["includeBody"], false);
            assert!(query["args"]["file"][0].as_str().unwrap().ends_with("db/usp_Compute.sql"));
            assert_eq!(query["semanticsChanged"], true);
            super::super::arg_validation::assert_generated_query("xray_definitions", &query["args"]);
        } else {
            assert!(output["summary"].get("nextStepQuery").is_none());
        }
    }
}

#[test]
fn test_inject_response_guidance_grep_without_invocation_args() {
    let ctx = HandlerContext {
        server_ext: "sql".to_string(),
        def_extensions: vec!["sql".to_string()],
        ..Default::default()
    };
    let result = ToolCallResult::success(json!({
        "files": [{"path": "db/usp_Foo.sql", "occurrences": 1}],
        "summary": {"totalFiles": 1}
    }).to_string());

    let result = inject_response_guidance(result, "xray_grep", &ctx.server_ext, &ctx);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = output["summary"]["nextStepHint"].as_str().unwrap();
    assert!(hint.contains("No equivalent query"), "{hint}");
    assert!(output["summary"].get("nextStepQuery").is_none());
}

#[test]
fn test_inject_response_guidance_grep_html_selector_with_ts_hint() {
    let ctx = HandlerContext {
        server_ext: "ts,html".to_string(),
        def_extensions: vec!["ts".to_string()],
        ..Default::default()
    };
    let args = json!({"terms": ["<app-foo"], "phrase": true, "ext": ["html"]});
    let result = ToolCallResult::success(json!({
        "files": [{"path": "src/foo.component.html", "occurrences": 1}],
        "summary": {"totalFiles": 1}
    }).to_string());

    let result = inject_response_guidance_with_args(result, "xray_grep", &ctx.server_ext, &ctx, Some(&args));
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = output["summary"]["nextStepHint"].as_str().unwrap();
    assert!(hint.contains("No equivalent xray_callers query"), "{hint}");
    assert!(output["summary"].get("nextStepQuery").is_none());
}

#[test]
fn test_inject_response_guidance_untranslatable_exclusion() {
    let ctx = HandlerContext { def_extensions: vec!["rs".to_string()], ..Default::default() };
    for args in [json!({"terms": ["Compute"], "exclude": ["generated"]}),
        json!({"terms": ["Compute"], "file": ["sample.rs"], "invert": true})] {
        let result = ToolCallResult::success(json!({
            "files": [{"path": "src/sample.rs", "occurrences": 1}], "summary": {}
        }).to_string());
        let result = inject_response_guidance_with_args(result, "xray_grep", "rs", &ctx, Some(&args));
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert!(output["summary"]["nextStepHint"].as_str().unwrap().contains("No equivalent"));
        assert!(output["summary"].get("nextStepQuery").is_none());
    }
}

#[test]
fn test_inject_response_guidance_grep_html_hyphenated_attribute_not_selector_hint() {
    let ctx = HandlerContext {
        server_ext: "ts,html".to_string(),
        def_extensions: vec!["ts".to_string()],
        ..Default::default()
    };
    let args = json!({"terms": ["data-test=\"app-foo\""], "phrase": true, "ext": ["html"]});
    let result = ToolCallResult::success(json!({
        "files": [{"path": "src/foo.component.html", "occurrences": 1}],
        "summary": {"totalFiles": 1}
    }).to_string());

    let result = inject_response_guidance_with_args(result, "xray_grep", &ctx.server_ext, &ctx, Some(&args));
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = output["summary"]["nextStepHint"].as_str().unwrap();
    assert!(!hint.contains("xray_callers"), "{hint}");
    assert!(!hint.contains("Angular selector"), "{hint}");
}

#[test]
fn test_inject_response_guidance_grep_html_without_ts_no_selector_hint() {
    let ctx = HandlerContext {
        server_ext: "cs,html".to_string(),
        def_extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    let args = json!({"terms": ["<app-foo"], "phrase": true, "ext": ["html"]});
    let result = ToolCallResult::success(json!({
        "files": [{"path": "src/foo.component.html", "occurrences": 1}],
        "summary": {"totalFiles": 1}
    }).to_string());

    let result = inject_response_guidance_with_args(result, "xray_grep", &ctx.server_ext, &ctx, Some(&args));
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = output["summary"]["nextStepHint"].as_str().unwrap();
    assert!(!hint.contains("xray_callers"), "{hint}");
    assert!(!hint.contains("selector"), "{hint}");
}

#[test]
fn test_inject_response_guidance_fast_parser_active_file_hint() {
    let ctx = HandlerContext {
        server_ext: "rs".to_string(),
        def_extensions: vec!["rs".to_string()],
        ..Default::default()
    };
    let result = ToolCallResult::success(json!({
        "files": [{"path": "src/lib.rs", "size": 10, "isDir": false}],
        "summary": {"totalMatches": 1}
    }).to_string());

    let result = inject_response_guidance_with_args(result, "xray_fast", &ctx.server_ext, &ctx,
        Some(&json!({"pattern": ["lib.rs"]})));
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let query = &output["summary"]["nextStepQuery"];
    super::super::arg_validation::assert_generated_query("xray_definitions", &query["args"]);
    assert_eq!(query["args"]["includeBody"], false);
    assert!(query["args"]["file"][0].as_str().unwrap().ends_with("src/lib.rs"));
    assert!(query["args"].get("maxBodyLines").is_none());
}


#[test]
fn test_inject_response_guidance_skips_non_json_success() {
    let result = ToolCallResult::success("plain text".to_string());
    let ctx = HandlerContext::default();
    let result = inject_response_guidance(result, "xray_grep", "rs, md", &ctx);
    assert_eq!(result.content[0].text, "plain text");
}

#[test]
fn test_inject_response_guidance_empty_ext() {
    let result = ToolCallResult::success(r#"{"files":[]}"#.to_string());
    let ctx = HandlerContext::default();
    let result = inject_response_guidance(result, "xray_grep", "", &ctx);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let reminder = output["summary"]["policyReminder"].as_str().unwrap();
    assert!(reminder.contains("XRAY_POLICY"), "should contain policy header");
    assert!(!reminder.contains("Indexed extensions"), "should NOT contain extensions when empty");
}

#[test]
fn test_build_policy_reminder_with_extensions() {
    let reminder = build_policy_reminder("rs, md");
    // New imperative framing: VIOLATION = calling built-in on indexed extensions
    assert!(reminder.contains("VIOLATION = calling built-in"),
        "policyReminder should frame built-in calls as VIOLATION");
    assert!(reminder.contains("[rs, md]"),
        "policyReminder should list the indexed extensions in VIOLATION clause");
    assert!(reminder.contains("REQUIRED:"),
        "policyReminder should use REQUIRED (imperative), not 'prefer'");
    assert!(reminder.contains("xray_definitions (read)"),
        "policyReminder should name the required read tool");
    assert!(reminder.contains("xray_grep (search)"),
        "policyReminder should name the required search tool");
    assert!(reminder.contains("xray_edit (edit)"),
        "policyReminder should name the required edit tool");
    assert!(reminder.contains("NO EXCEPTIONS"),
        "policyReminder should close rationalization lanes with NO EXCEPTIONS");
    assert!(reminder.contains("protocol error"),
        "policyReminder should frame violations as protocol errors");
}

#[test]
fn test_build_policy_reminder_empty_ext() {
    let reminder = build_policy_reminder("");
    // Empty ext -> no VIOLATION line (no indexed extensions to protect)
    assert!(!reminder.contains("VIOLATION"), "empty ext should not emit VIOLATION line");
    assert!(reminder.contains("XRAY_POLICY"));
    assert!(reminder.contains("ENFORCEMENT"), "policyReminder should use ENFORCEMENT framing");
}

#[test]
fn test_build_policy_reminder_whitespace_only_ext() {
    let reminder = build_policy_reminder("  ");
    // Whitespace-only ext is treated as empty -> no VIOLATION line
    assert!(!reminder.contains("VIOLATION"),
        "whitespace-only ext should not emit VIOLATION line");
    assert!(reminder.contains("XRAY_POLICY"));
}

/// The policyReminder embedded in every successful MCP response must contain
/// a compact INTENT -> TOOL mapping. This provides re-entrancy of the tool
/// selection rules between tool calls (vs only the system-prompt instructions,
/// which the model may "forget" as context grows).
#[test]
fn test_build_policy_reminder_has_intent_oneliner() {
    let reminder = build_policy_reminder("rs,md,ps1");
    assert!(reminder.contains("INTENT->TOOL"),
        "policyReminder should contain INTENT->TOOL oneliner. Got: {}", reminder);
    assert!(reminder.contains("context-around-match->xray_grep showLines"),
        "INTENT->TOOL oneliner should map context-around-match to xray_grep showLines");
    assert!(reminder.contains("read-method-body->xray_definitions includeBody"),
        "INTENT->TOOL oneliner should map read-method-body to xray_definitions includeBody");
    assert!(reminder.contains("replace-in-files->xray_edit"),
        "INTENT->TOOL oneliner should map replace-in-files to xray_edit");
    assert!(reminder.contains("list-dir->xray_fast dirsOnly"),
        "INTENT->TOOL oneliner should map list-dir to xray_fast dirsOnly");
    assert!(reminder.contains("stack-trace (file:line)->xray_definitions containsLine"),
        "INTENT->TOOL oneliner should map stack-trace to xray_definitions containsLine");
}

/// The INTENT->TOOL oneliner should be present regardless of whether
/// indexed extensions are configured (it references tool names, not extensions).
#[test]
fn test_build_policy_reminder_intent_oneliner_without_extensions() {
    let reminder = build_policy_reminder("");
    assert!(reminder.contains("INTENT->TOOL"),
        "policyReminder should contain INTENT->TOOL even when no indexed extensions are configured");
}

#[test]
fn test_build_policy_reminder_is_imperative() {
    // Part 4 (2026-04-17): policyReminder must use imperative enforcement framing,
    // not passive wording. This test guards against regression to 'Prefer xray...'
    // style that was shown (by meta-analysis during Part 4 authoring) to tolerate
    // built-in tool fallback.
    let reminder = build_policy_reminder("rs,md,ps1");

    // Must contain imperative directives
    assert!(reminder.contains("REQUIRED:"),
        "policyReminder must use REQUIRED (imperative), not 'prefer' (passive)");
    assert!(reminder.contains("NO EXCEPTIONS"),
        "policyReminder must close rationalization lanes with NO EXCEPTIONS");
    assert!(reminder.contains("STOP"),
        "policyReminder must contain STOP action verb for pre-call self-audit");
    assert!(reminder.contains("protocol error"),
        "policyReminder must frame violations as protocol errors");
    assert!(reminder.contains("ENFORCEMENT"),
        "policyReminder header must use ENFORCEMENT framing");

    // Must NOT contain the old passive wording that was replaced
    assert!(!reminder.contains("Prefer xray"),
        "policyReminder must not revert to passive 'Prefer xray' wording");
    assert!(!reminder.contains("Check xray applicability"),
        "policyReminder must not revert to passive 'Check applicability' wording");
    assert!(!reminder.contains("with explicit justification"),
        "policyReminder must not revert to the rationalization-friendly 'with explicit justification' clause");
}

struct GuidancePrefixOverrideGuard {
    previous: Option<bool>,
}

impl GuidancePrefixOverrideGuard {
    fn set(value: Option<bool>) -> Self {
        Self {
            previous: set_guidance_prefix_override_for_test(value),
        }
    }
}

impl Drop for GuidancePrefixOverrideGuard {
    fn drop(&mut self) {
        set_guidance_prefix_override_for_test(self.previous);
    }
}

fn split_guidance_prefixed_text(text: &str) -> (&str, Value) {
    let (prefix, suffix) = text
        .split_once("\n\n")
        .expect("guidance prefix should be separated from JSON suffix by one blank line");
    let json_suffix: Value = serde_json::from_str(suffix).expect("JSON suffix should parse");
    (prefix, json_suffix)
}

#[test]
fn test_policy_reminder_mode_env_parsing() {
    for value in ["always", "1", "true", "yes", "on", " ALWAYS "] {
        assert_eq!(
            policy_reminder_mode_from_env_value(Some(value)),
            PolicyReminderMode::Always,
        );
    }
    for value in ["off", "0", "false", "no", " OFF "] {
        assert_eq!(
            policy_reminder_mode_from_env_value(Some(value)),
            PolicyReminderMode::Off,
        );
    }
    for value in [None, Some("adaptive"), Some(""), Some("unknown")] {
        assert_eq!(
            policy_reminder_mode_from_env_value(value),
            PolicyReminderMode::Adaptive,
        );
    }
}

#[test]
fn test_policy_reminder_adaptive_cadence() {
    let state = PolicyReminderState::new();
    assert!(state.should_emit(PolicyReminderMode::Adaptive, 100));
    for now in 101..124 {
        assert!(!state.should_emit(PolicyReminderMode::Adaptive, now));
    }
    assert!(state.should_emit(PolicyReminderMode::Adaptive, 124));
    assert!(!state.should_emit(PolicyReminderMode::Adaptive, 125));
    assert!(state.should_emit(
        PolicyReminderMode::Adaptive,
        125 + POLICY_REMINDER_IDLE_SECS,
    ));
}

#[test]
fn test_policy_reminder_adaptive_repeats_every_interval() {
    let state = PolicyReminderState::new();
    let emitted: Vec<u64> = (1..=75)
        .filter(|count| state.should_emit(PolicyReminderMode::Adaptive, *count))
        .collect();
    assert_eq!(emitted, vec![1, 25, 50, 75]);
}

#[test]
fn test_policy_reminder_always_and_off_modes() {
    let always = PolicyReminderState::new();
    assert!(always.should_emit(PolicyReminderMode::Always, 100));
    assert!(always.should_emit(PolicyReminderMode::Always, 101));

    let off = PolicyReminderState::new();
    assert!(!off.should_emit(PolicyReminderMode::Off, 100));
    assert!(!off.should_emit(PolicyReminderMode::Off, 101));
}

#[test]
fn test_guidance_prefix_enabled_env_parsing() {
    let _guard = STRICT_ARGS_ENV_LOCK.lock().unwrap();

    for truthy in ["1", "true", "yes", "on", "TRUE", " On "] {
        assert!(
            guidance_prefix_env_value_enabled(Some(truthy)),
            "value `{truthy}` should be truthy"
        );
    }

    for falsy in ["0", "false", "no", "off", "", "maybe"] {
        assert!(
            !guidance_prefix_env_value_enabled(Some(falsy)),
            "value `{falsy}` should be falsy"
        );
    }

    assert!(
        !guidance_prefix_env_value_enabled(None),
        "unset should be falsy"
    );
}

#[test]
fn test_guidance_prefix_disabled_keeps_json_guidance_fields() {
    let _guard = STRICT_ARGS_ENV_LOCK.lock().unwrap();
    let _prefix = GuidancePrefixOverrideGuard::set(Some(false));

    let result = ToolCallResult::success(json!({
        "items": [],
        "summary": {
            "nextStepHint": "Next step",
            "policyReminder": "Full policy",
            "serverDir": "C:/repo"
        }
    }).to_string());

    let rendered = render_guidance_prefix_if_enabled(result, "xray_grep");
    let output: Value = serde_json::from_str(&rendered.content[0].text).unwrap();
    assert_eq!(output["summary"]["nextStepHint"], "Next step");
    assert_eq!(output["summary"]["policyReminder"], "Full policy");
    assert!(!rendered.content[0].text.starts_with(GUIDANCE_PREFIX_HEADER));
}

#[test]
fn test_guidance_prefix_moves_fields_and_recomputes_metrics() {
    let _guard = STRICT_ARGS_ENV_LOCK.lock().unwrap();
    let _prefix = GuidancePrefixOverrideGuard::set(Some(true));

    let result = ToolCallResult::success(json!({
        "files": [],
        "summary": {
            "nextStepHint": "Specific next step",
            "policyReminder": "Full policy reminder text",
            "serverDir": "C:/repo",
            "unknownArgsWarning": "warning text",
            "toolSpecific": 42,
            "responseBytes": 1,
            "estimatedTokens": 0
        }
    }).to_string());

    let rendered = render_guidance_prefix_if_enabled(result, "xray_grep");
    let text = &rendered.content[0].text;
    let (prefix, output) = split_guidance_prefixed_text(text);
    assert!(prefix.starts_with(GUIDANCE_PREFIX_HEADER));
    assert!(prefix.contains("→ Specific next step"));
    assert!(prefix.contains(COMPACT_POLICY_GUIDANCE));
    // 2026-05-05: unknown-args warning must mirror into the prefix so the
    // hint about a silently-ignored argument is visible BEFORE the JSON
    // body. The summary copy is preserved (asserted below) for programmatic
    // clients that already parse `summary.unknownArgsWarning`.
    assert!(prefix.contains("⚠ warning text"),
        "prefix must mirror unknownArgsWarning, got prefix: {prefix}");
    assert!(prefix.ends_with(GUIDANCE_PREFIX_FOOTER));

    let summary = output["summary"].as_object().unwrap();
    assert!(!summary.contains_key("nextStepHint"));
    assert!(!summary.contains_key("policyReminder"));
    assert_eq!(summary["serverDir"], "C:/repo");
    assert_eq!(summary["unknownArgsWarning"], "warning text");
    assert_eq!(summary["toolSpecific"], 42);
    assert_eq!(summary["responseBytes"].as_u64().unwrap(), text.len() as u64);
    assert_eq!(summary["estimatedTokens"].as_u64().unwrap(), text.len() as u64 / 4);
}

#[test]
fn test_guidance_prefix_emitted_for_unknown_args_warning_only() {
    // Regression for 2026-05-05: even when no policyReminder / nextStepHint
    // are present, a non-empty unknownArgsWarning is enough to emit the
    // guidance prefix. Without this, the warning stays buried in summary
    // and agents miss it (the original failure mode that motivated topN
    // alias surfacing). The summary copy MUST be preserved untouched.
    let _guard = STRICT_ARGS_ENV_LOCK.lock().unwrap();
    let _prefix = GuidancePrefixOverrideGuard::set(Some(true));

    let result = ToolCallResult::success(json!({
        "items": [],
        "summary": {
            "serverDir": "C:/repo",
            "unknownArgsWarning": "Unknown args silently ignored (1): 'topN': Use 'top' instead.",
        }
    }).to_string());

    let rendered = render_guidance_prefix_if_enabled(result, "xray_git_authors");
    let text = &rendered.content[0].text;
    assert!(text.starts_with("⚠ Unknown args"),
        "compact prefix must be emitted for unknown-args-only case, got: {text}");
    assert!(!text.starts_with(GUIDANCE_PREFIX_HEADER));
    let (prefix, output) = split_guidance_prefixed_text(text);
    assert!(prefix.contains("⚠ Unknown args"),
        "prefix must surface the warning, got prefix: {prefix}");
    assert!(prefix.contains("'topN'"),
        "prefix must name the offending key, got prefix: {prefix}");
    let summary = output["summary"].as_object().unwrap();
    assert_eq!(
        summary["unknownArgsWarning"].as_str().unwrap(),
        "Unknown args silently ignored (1): 'topN': Use 'top' instead.",
        "summary copy must remain intact for programmatic clients"
    );
}

#[test]
fn test_guidance_prefix_uses_handler_specific_hint_after_guidance_injection() {
    let _guard = STRICT_ARGS_ENV_LOCK.lock().unwrap();
    let _prefix = GuidancePrefixOverrideGuard::set(Some(true));

    let ctx = HandlerContext { server_ext: "rs".to_string(), ..Default::default() };
    let result = ToolCallResult::success(json!({
        "definitions": [],
        "summary": { "nextStepHint": "Handler-specific hint" }
    }).to_string());

    let result = inject_response_guidance(result, "xray_grep", &ctx.server_ext, &ctx);
    let rendered = render_guidance_prefix_if_enabled(result, "xray_grep");
    let text = &rendered.content[0].text;
    let (prefix, output) = split_guidance_prefixed_text(text);
    assert!(prefix.contains("→ Handler-specific hint"));
    assert!(!prefix.contains("Next: use xray_definitions for AST structure"));
    assert!(output["summary"].get("serverDir").is_none());
    assert_eq!(
        output["analysisContext"]["source"]["targetKind"],
        "local_worktree"
    );
}

#[test]
fn test_guidance_prefix_applies_to_all_tools() {
    // 2026-04-30: previously xray_info/xray_help/xray_reindex/xray_reindex_definitions
    // were excluded from prefix rendering, leaking the full policyReminder into
    // the JSON suffix when XRAY_GUIDANCE_PREFIX=1. Contract is now uniform: every
    // JSON-producing tool with guidance fields gets the prefix treatment.
    let _guard = STRICT_ARGS_ENV_LOCK.lock().unwrap();
    let _prefix = GuidancePrefixOverrideGuard::set(Some(true));

    for tool_name in ["xray_info", "xray_help", "xray_reindex", "xray_reindex_definitions"] {
        let result = ToolCallResult::success(json!({
            "summary": {
                "policyReminder": "Full policy"
            }
        }).to_string());

        let rendered = render_guidance_prefix_if_enabled(result, tool_name);
        let text = &rendered.content[0].text;
        let (prefix, output) = split_guidance_prefixed_text(text);
        assert!(prefix.starts_with(GUIDANCE_PREFIX_HEADER), "{tool_name} must get guidance prefix");
        assert!(prefix.contains(COMPACT_POLICY_GUIDANCE), "{tool_name} prefix must carry compact policy");
        let summary = output["summary"].as_object().unwrap();
        assert!(!summary.contains_key("policyReminder"), "{tool_name} JSON suffix must drop policyReminder");
        assert!(!summary.contains_key("nextStepHint"), "{tool_name} JSON suffix must drop nextStepHint");
    }
}

#[test]
fn test_guidance_prefix_preserves_is_error() {
    let _guard = STRICT_ARGS_ENV_LOCK.lock().unwrap();
    let _prefix = GuidancePrefixOverrideGuard::set(Some(true));

    let result = ToolCallResult::error(json!({
        "error": "boom",
        "summary": { "policyReminder": "Full policy" }
    }).to_string());

    let rendered = render_guidance_prefix_if_enabled(result, "xray_grep");
    assert!(rendered.is_error);
    let (prefix, output) = split_guidance_prefixed_text(&rendered.content[0].text);
    assert!(prefix.contains(COMPACT_POLICY_GUIDANCE));
    assert_eq!(output["error"], "boom");
    assert!(output["summary"].get("policyReminder").is_none());
}



#[test]
fn test_truncate_definitions_array() {
    // Build a xray_definitions-style response with many definitions — way over budget
    let mut defs = Vec::new();
    for i in 0..5000 {
        defs.push(json!({
            "name": format!("SomeDefinitionName_{}", i),
            "kind": "property",
            "file": format!("/some/long/path/to/deeply/nested/file_{}.ts", i % 100),
            "lines": format!("{}-{}", i * 10, i * 10 + 5),
            "modifiers": ["public"],
            "parent": format!("SomeParentClass_{}", i % 50),
        }));
    }
    let output = json!({
        "definitions": defs,
        "summary": {
            "totalResults": 5000,
            "returned": 5000,
            "searchTimeMs": 1.23,
            "indexFiles": 500,
            "totalDefinitions": 50000,
        }
    });

    let initial_size = serde_json::to_string(&output).unwrap().len();
    assert!(initial_size > DEFAULT_MAX_RESPONSE_BYTES,
        "Test setup: definitions response should be over budget ({} bytes)", initial_size);

    let result = truncate_large_response(output, DEFAULT_MAX_RESPONSE_BYTES);
    let result_str = serde_json::to_string(&result).unwrap();

    // Definitions array should be truncated
    let result_defs = result.get("definitions").and_then(|d| d.as_array()).unwrap();
    assert!(result_defs.len() < 5000,
        "Definitions count should be reduced from 5000, got {}", result_defs.len());

    // Summary should indicate truncation
    let summary = result.get("summary").unwrap();
    assert_eq!(summary.get("responseTruncated").and_then(|v| v.as_bool()), Some(true));
    assert!(summary.get("truncationReason").is_some());
    let reason = summary["truncationReason"].as_str().unwrap();
    assert!(reason.contains("definitions"),
        "Truncation reason should mention 'definitions', got: {}", reason);

    // 'returned' in summary should reflect actual array length after truncation
    let returned = summary.get("returned").and_then(|v| v.as_u64()).unwrap() as usize;
    assert_eq!(returned, result_defs.len(),
        "summary.returned ({}) should match actual definitions array length ({})",
        returned, result_defs.len());

    // Hint should be definitions-specific (not grep-specific)
    let hint = summary.get("hint").and_then(|v| v.as_str()).unwrap();
    assert!(hint.contains("name") && hint.contains("kind") && hint.contains("file"),
        "Hint should mention definitions-specific filters, got: {}", hint);
    assert!(!hint.contains("countOnly"),
        "Hint should NOT mention countOnly (that's for grep), got: {}", hint);

    // Result should be reasonably close to budget
    assert!(result_str.len() <= DEFAULT_MAX_RESPONSE_BYTES * 2,
        "Response {} bytes should be near budget {}", result_str.len(), DEFAULT_MAX_RESPONSE_BYTES);
}

#[test]
fn test_truncate_preserves_result_status_request() {
    let definitions = (0..1000)
        .map(|i| json!({
            "name": format!("ProcessOrder{}", i),
            "kind": "method",
            "file": format!("src/services/order_{}.rs", i),
            "lines": "10-20",
        }))
        .collect::<Vec<_>>();
    let output = json!({
        "resultStatus": {
            "status": "complete",
            "complete": true,
            "safeForExhaustiveClaims": true,
            "safeForExactSemantics": true,
            "evidenceLevel": "full",
            "reasons": [],
            "request": {
                "name": ["ProcessOrder"],
                "exactNameOnly": true,
                "autoCorrect": false
            }
        },
        "definitions": definitions,
        "summary": {"totalResults": 1000, "returned": 1000}
    });

    let result = truncate_large_response(output, 1024);
    let status = &result["resultStatus"];

    assert_eq!(result["summary"]["responseTruncated"], true);
    assert_eq!(status["status"], "partial");
    assert_eq!(status["complete"], false);
    assert_eq!(status["safeForExhaustiveClaims"], false);
    assert_eq!(status["safeForExactSemantics"], false);
    assert_eq!(status["request"]["name"], json!(["ProcessOrder"]));
    assert_eq!(status["request"]["exactNameOnly"], true);
    assert_eq!(status["request"]["autoCorrect"], false);
    assert!(status["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason.as_str() == Some("response_truncated")));
}

#[test]
fn test_truncate_preserves_result_status_correction() {
    let definitions = (0..1000)
        .map(|i| json!({
            "name": format!("ProcessOrder{}", i),
            "kind": "method",
            "file": format!("src/services/order_{}.rs", i),
            "lines": "10-20",
        }))
        .collect::<Vec<_>>();
    let output = json!({
        "resultStatus": {
            "status": "corrected",
            "complete": true,
            "safeForExhaustiveClaims": true,
            "safeForExactSemantics": true,
            "evidenceLevel": "full",
            "reasons": ["auto_corrected"],
            "correction": {
                "applied": true,
                "originalName": "ProcesOrder",
                "correctedName": "ProcessOrder"
            }
        },
        "definitions": definitions,
        "summary": {"totalResults": 1000, "returned": 1000}
    });

    let result = truncate_large_response(output, 1024);
    let status = &result["resultStatus"];
    let reasons = status["reasons"].as_array().unwrap();

    assert_eq!(result["summary"]["responseTruncated"], true);
    assert_eq!(status["status"], "partial");
    assert_eq!(status["correction"]["applied"], true);
    assert_eq!(status["correction"]["originalName"], "ProcesOrder");
    assert_eq!(status["correction"]["correctedName"], "ProcessOrder");
    assert!(reasons
        .iter()
        .any(|reason| reason.as_str() == Some("auto_corrected")));
    assert!(reasons
        .iter()
        .any(|reason| reason.as_str() == Some("response_truncated")));
}

#[test]
fn test_truncate_preserves_result_status_scope() {
    let call_tree = (0..1000)
        .map(|i| json!({
            "method": format!("Caller{}", i),
            "class": "OrderController",
            "file": format!("src/controllers/order_{}.rs", i),
            "line": i + 1,
            "nodeKind": "caller",
            "callers": []
        }))
        .collect::<Vec<_>>();
    let output = json!({
        "resultStatus": {
            "status": "complete",
            "complete": true,
            "safeForExhaustiveClaims": true,
            "safeForExactSemantics": false,
            "evidenceLevel": "call_graph",
            "reasons": ["production_only_scope"],
            "scope": {
                "productionOnly": true,
                "includesTests": false,
                "builtInExcludes": ["test files", "test methods"]
            }
        },
        "callTree": call_tree,
        "summary": {"totalNodes": 1000}
    });

    let result = truncate_large_response(output, 1024);
    let status = &result["resultStatus"];
    let reasons = status["reasons"].as_array().unwrap();

    assert_eq!(result["summary"]["responseTruncated"], true);
    assert_eq!(status["status"], "partial");
    assert_eq!(status["scope"]["productionOnly"], true);
    assert_eq!(status["scope"]["includesTests"], false);
    assert_eq!(
        status["scope"]["builtInExcludes"],
        json!(["test files", "test methods"])
    );
    assert!(reasons
        .iter()
        .any(|reason| reason.as_str() == Some("production_only_scope")));
    assert!(reasons
        .iter()
        .any(|reason| reason.as_str() == Some("response_truncated")));
}

#[test]
fn test_truncate_grep_hint_unchanged() {
    // Verify grep-style responses still get the grep-specific hint
    let mut files = Vec::new();
    for i in 0..1000 {
        files.push(json!({
            "path": format!("/some/long/path/to/file_{}.cs", i),
            "score": 0.001,
            "occurrences": 1,
            "lines": [1],
        }));
    }
    let output = json!({
        "files": files,
        "summary": {"totalFiles": 1000, "totalOccurrences": 1000}
    });

    let result = truncate_large_response(output, DEFAULT_MAX_RESPONSE_BYTES);
    let summary = result.get("summary").unwrap();
    let hint = summary.get("hint").and_then(|v| v.as_str()).unwrap();
    assert!(hint.contains("countOnly"),
        "Grep hint should mention countOnly, got: {}", hint);
    assert!(!hint.contains("kind"),
        "Grep hint should NOT mention definitions filters, got: {}", hint);
}

#[test]
fn test_truncate_preserves_guidance_fields() {
    let mut files = Vec::new();
    for i in 0..1000 {
        files.push(json!({
            "path": format!("/some/long/path/to/file_{}.cs", i),
            "score": 0.001,
            "occurrences": 1,
            "lines": [1],
        }));
    }
    let output = json!({
        "files": files,
        "summary": {
            "totalFiles": 1000,
            "totalOccurrences": 1000,
            "policyReminder": "policy",
            "nextStepHint": "hint"
        }
    });

    let result = truncate_large_response(output, DEFAULT_MAX_RESPONSE_BYTES);
    let summary = result.get("summary").unwrap();
    assert_eq!(summary.get("policyReminder").and_then(|v| v.as_str()), Some("policy"));
    assert_eq!(summary.get("nextStepHint").and_then(|v| v.as_str()), Some("hint"));
}

/// Regression: a slow lineRegex scan emits `summary.perfHint` in
/// `build_grep_base_summary`, and a large response also triggers
/// `truncate_large_response` which writes its own `summary.hint`. The two
/// fields MUST coexist — overloading the same key would silently swallow the
/// perf guidance exactly when it matters most (broad/slow lineRegex queries
/// are the responses most likely to trip the byte cap). See user-story
/// `xray-grep-lineRegex-perf-hints_2026-04-26.md` AC-1 + commit-reviewer
/// finding #1 (2026-04-26).
#[test]
fn test_truncate_preserves_perf_hint_distinct_from_truncation_hint() {
    let mut files = Vec::new();
    for i in 0..1000 {
        files.push(json!({
            "path": format!("/some/long/path/to/file_{}.cs", i),
            "score": 0.001,
            "occurrences": 1,
            "lines": [1],
        }));
    }
    let perf_hint_text = "lineRegex took 5000ms over 60000 candidate files (no trigram prefilter ...)";
    let output = json!({
        "files": files,
        "summary": {
            "totalFiles": 1000,
            "totalOccurrences": 1000,
            "perfHint": perf_hint_text,
        }
    });

    let result = truncate_large_response(output, DEFAULT_MAX_RESPONSE_BYTES);
    let summary = result.get("summary").unwrap();
    assert_eq!(
        summary.get("perfHint").and_then(|v| v.as_str()),
        Some(perf_hint_text),
        "perfHint must survive truncation; the truncation pass writes summary.hint and \
         must not collide with the lineRegex perf field"
    );
    // Sanity: truncation's own hint is also present (proves both fields coexist).
    assert!(summary.get("hint").is_some(),
        "truncation should still set its own summary.hint");
}

// ─── best_match_tier relevance ranking tests ─────────────────────

#[test]
fn test_best_match_tier_exact_match_returns_0() {
    let terms = vec!["userservice".to_string()];
    assert_eq!(best_match_tier("UserService", &terms), 0);
}

#[test]
fn test_best_match_tier_exact_match_case_insensitive() {
    let terms = vec!["userservice".to_string()];
    assert_eq!(best_match_tier("USERSERVICE", &terms), 0);
    assert_eq!(best_match_tier("userservice", &terms), 0);
    assert_eq!(best_match_tier("UserService", &terms), 0);
}

#[test]
fn test_best_match_tier_prefix_match_returns_1() {
    let terms = vec!["userservice".to_string()];
    assert_eq!(best_match_tier("UserServiceFactory", &terms), 1);
}

#[test]
fn test_best_match_tier_contains_only_returns_2() {
    let terms = vec!["userservice".to_string()];
    assert_eq!(best_match_tier("IUserService", &terms), 2);
}

#[test]
fn test_best_match_tier_no_match_returns_2() {
    // The function is called only on already-filtered results,
    // so a non-matching name still returns 2 (contains/default tier).
    let terms = vec!["userservice".to_string()];
    assert_eq!(best_match_tier("OrderProcessor", &terms), 2);
}

#[test]
fn test_best_match_tier_multiple_terms_best_wins() {
    let terms = vec!["order".to_string(), "userservice".to_string()];
    // "UserService" is exact match for "userservice" → tier 0
    assert_eq!(best_match_tier("UserService", &terms), 0);
    // "OrderProcessor" is prefix match for "order" → tier 1
    assert_eq!(best_match_tier("OrderProcessor", &terms), 1);
    // "IUserService" contains "userservice" → tier 2
    assert_eq!(best_match_tier("IUserService", &terms), 2);
}

#[test]
fn test_best_match_tier_empty_terms_returns_2() {
    let terms: Vec<String> = vec![];
    assert_eq!(best_match_tier("UserService", &terms), 2);
}

#[test]
fn test_best_match_tier_exact_beats_prefix_with_multiple_terms() {
    // When one term is exact and another is prefix, exact wins (tier 0)
    let terms = vec!["iuserservice".to_string(), "userservice".to_string()];
    // "UserService" is exact for "userservice" → 0
    assert_eq!(best_match_tier("UserService", &terms), 0);
    // "IUserService" is exact for "iuserservice" → 0
    assert_eq!(best_match_tier("IUserService", &terms), 0);
}

// ─── matches_ext_filter tests ────────────────────────────────────

#[test]
fn test_matches_ext_filter_single() {
    assert!(matches_ext_filter("src/file.cs", "cs"));
    assert!(!matches_ext_filter("src/file.ts", "cs"));
}

#[test]
fn test_matches_ext_filter_multi() {
    assert!(matches_ext_filter("src/file.cs", "cs,sql"));
    assert!(matches_ext_filter("src/file.sql", "cs,sql"));
    assert!(!matches_ext_filter("src/file.ts", "cs,sql"));
}

#[test]
fn test_matches_ext_filter_case_insensitive() {
    assert!(matches_ext_filter("src/file.CS", "cs"));
    assert!(matches_ext_filter("src/file.cs", "CS"));
}

#[test]
fn test_matches_ext_filter_with_spaces() {
    assert!(matches_ext_filter("src/file.cs", " cs , sql "));
    assert!(matches_ext_filter("src/file.sql", " cs , sql "));
}

#[test]
fn test_matches_ext_filter_no_extension() {
    assert!(!matches_ext_filter("Makefile", "cs"));
}

#[test]
fn test_best_match_tier_prefix_beats_contains() {
    let terms = vec!["user".to_string()];
    // "UserService" starts with "user" → tier 1
    assert_eq!(best_match_tier("UserService", &terms), 1);
    // "IUserService" contains "user" but doesn't start with it → tier 2
    assert_eq!(best_match_tier("IUserService", &terms), 2);
}

// ─── branch_warning tests ─────────────────────────────────────────

/// Helper: create a minimal HandlerContext with a given current_branch.
fn make_ctx_with_branch(branch: Option<&str>) -> HandlerContext {

    use crate::ContentIndex;

    let _index = ContentIndex {
        root: ".".to_string(),
        ..Default::default()
    };
    HandlerContext {
        current_branch: branch.map(|s| s.to_string()),
        ..Default::default()
    }
}

#[test]
fn test_branch_warning_feature_branch() {
    let ctx = make_ctx_with_branch(Some("feature/xyz"));
    let warning = branch_warning(&ctx);
    assert!(warning.is_some());
    let msg = warning.unwrap();
    assert!(msg.contains("feature/xyz"));
    assert!(msg.contains("not on main/master"));
}

#[test]
fn test_branch_warning_main_branch() {
    let ctx = make_ctx_with_branch(Some("main"));
    assert!(branch_warning(&ctx).is_none());
}

#[test]
fn test_branch_warning_master_branch() {
    let ctx = make_ctx_with_branch(Some("master"));
    assert!(branch_warning(&ctx).is_none());
}

#[test]
fn test_branch_warning_none_branch() {
    let ctx = make_ctx_with_branch(None);
    assert!(branch_warning(&ctx).is_none());
}

#[test]
fn test_inject_branch_warning_adds_field() {
    let ctx = make_ctx_with_branch(Some("users/dev/my-feature"));
    let mut summary = json!({"totalFiles": 5});
    inject_branch_warning(&mut summary, &ctx);
    assert!(summary.get("branchWarning").is_some());
    let warning = summary["branchWarning"].as_str().unwrap();
    assert!(warning.contains("users/dev/my-feature"));
}

#[test]
fn test_inject_branch_warning_skips_main() {
    let ctx = make_ctx_with_branch(Some("main"));
    let mut summary = json!({"totalFiles": 5});
    inject_branch_warning(&mut summary, &ctx);
    assert!(summary.get("branchWarning").is_none());
}

#[test]
fn test_inject_branch_warning_skips_none() {
    let ctx = make_ctx_with_branch(None);
    let mut summary = json!({"totalFiles": 5});
    inject_branch_warning(&mut summary, &ctx);
    assert!(summary.get("branchWarning").is_none());
}


// ─── Doc comment scanning tests ─────────────────────────────────────

#[test]
fn test_find_doc_comment_start_csharp_triple_slash() {
    let lines = vec![
        "using System;",           // 0
        "",                         // 1
        "/// <summary>",           // 2
        "/// Validates the order.", // 3
        "/// </summary>",          // 4
        "public bool ValidateOrder(Order order)", // 5
        "{",                        // 6
    ];
    // decl_start_idx = 5 (0-based)
    let result = find_doc_comment_start(&lines, 5);
    assert_eq!(result, 2, "Should find first /// line at index 2");
}

#[test]
fn test_find_doc_comment_start_typescript_jsdoc() {
    let lines = vec![
        "import { Service } from './service';", // 0
        "",                                      // 1
        "/**",                                   // 2
        " * Gets the user by ID.",               // 3
        " * @param id - The user identifier",    // 4
        " * @returns The user model",            // 5
        " */",                                   // 6
        "async function getUser(id: string) {",  // 7
    ];
    let result = find_doc_comment_start(&lines, 7);
    assert_eq!(result, 2, "Should find /** start at index 2");
}

#[test]
fn test_find_doc_comment_start_no_comment() {
    let lines = vec![
        "using System;",       // 0
        "",                     // 1
        "public class Foo {",  // 2
        "    public void Bar()", // 3
    ];
    let result = find_doc_comment_start(&lines, 3);
    assert_eq!(result, 3, "Should return decl_start_idx when no doc comment");
}

#[test]
fn test_find_doc_comment_start_separated_by_code() {
    let lines = vec![
        "/// <summary>Doc for something else</summary>", // 0
        "private int _field;",                            // 1
        "public void Method()",                           // 2
    ];
    let result = find_doc_comment_start(&lines, 2);
    assert_eq!(result, 2, "Should NOT capture comment separated by code line");
}

#[test]
fn test_find_doc_comment_start_with_blank_line_between() {
    let lines = vec![
        "/// <summary>",           // 0
        "/// Doc comment.",        // 1
        "/// </summary>",          // 2
        "",                         // 3 - blank line
        "public void Method()",    // 4
    ];
    let result = find_doc_comment_start(&lines, 4);
    assert_eq!(result, 0, "Should skip blank line and capture doc comment");
}

#[test]
fn test_find_doc_comment_start_rust_doc() {
    let lines = vec![
        "use std::io;",            // 0
        "",                         // 1
        "/// Creates a new instance.", // 2
        "/// With multiple lines.",    // 3
        "pub fn new() -> Self {",      // 4
    ];
    let result = find_doc_comment_start(&lines, 4);
    assert_eq!(result, 2, "Should capture Rust /// doc comments");
}

#[test]
fn test_find_doc_comment_start_at_file_start() {
    let lines = vec![
        "/// Doc at very start.", // 0
        "pub fn first() {}",     // 1
    ];
    let result = find_doc_comment_start(&lines, 1);
    assert_eq!(result, 0, "Should capture doc comment at first line of file");
}

#[test]
fn test_find_doc_comment_start_decl_at_zero() {
    let lines = vec![
        "pub fn first() {}", // 0
    ];
    let result = find_doc_comment_start(&lines, 0);
    assert_eq!(result, 0, "Should return 0 when decl is at line 0");
}

// ─── looks_like_file_path tests ────────────────────────────────────────

#[test]
fn test_looks_like_file_path_rust_file() {
    assert!(looks_like_file_path("src/main.rs"));
    assert!(looks_like_file_path("C:/Repos/project/src/lib.rs"));
}

#[test]
fn test_looks_like_file_path_various_extensions() {
    assert!(looks_like_file_path("file.cs"));
    assert!(looks_like_file_path("file.ts"));
    assert!(looks_like_file_path("file.py"));
    assert!(looks_like_file_path("file.json"));
    assert!(looks_like_file_path("file.xml"));
    assert!(looks_like_file_path("file.sql"));
    assert!(looks_like_file_path("file.md"));
    assert!(looks_like_file_path("file.toml"));
    assert!(looks_like_file_path("file.yaml"));
    assert!(looks_like_file_path("file.config"));
    assert!(looks_like_file_path("file.csproj"));
}

#[test]
fn test_looks_like_file_path_case_insensitive() {
    assert!(looks_like_file_path("file.RS"));
    assert!(looks_like_file_path("file.Json"));
    assert!(looks_like_file_path("file.CS"));
}

#[test]
fn test_looks_like_file_path_directories_return_false() {
    assert!(!looks_like_file_path("src/definitions"));
    assert!(!looks_like_file_path("C:/Repos/project"));
    assert!(!looks_like_file_path("some/path/without/ext"));
}

#[test]
fn test_looks_like_file_path_unknown_extension_returns_false() {
    assert!(!looks_like_file_path("file.xyz"));
}

// ─── ExcludePatterns tests ─────────────────────────────────────────────

/// Helper: normalize path (lowercase + forward slashes) as production code does
fn normalize_path(p: &str) -> String {
    p.to_lowercase().replace('\\', "/")
}

#[test]
fn test_exclude_patterns_segment_match() {
    let excl = vec!["test".to_string()];
    let patterns = ExcludePatterns::from_dirs(&excl);
    assert!(patterns.matches(&normalize_path("src/test/Service.cs")));
    assert!(patterns.matches(&normalize_path("test/Service.cs")));
}

#[test]
fn test_exclude_patterns_not_substring() {
    // "test" should NOT match "contest" (substring but not segment)
    let excl = vec!["test".to_string()];
    let patterns = ExcludePatterns::from_dirs(&excl);
    assert!(!patterns.matches(&normalize_path("src/contest/Service.cs")));
    assert!(!patterns.matches(&normalize_path("src/latest/file.rs")));
}

#[test]
fn test_exclude_patterns_backslash_paths() {
    // Windows paths with backslashes — normalize_path converts to forward slashes
    let excl = vec!["test".to_string()];
    let patterns = ExcludePatterns::from_dirs(&excl);
    assert!(patterns.matches(&normalize_path("src\\test\\Service.cs")));
    assert!(!patterns.matches(&normalize_path("src\\contest\\Service.cs")));
}

#[test]
fn test_exclude_patterns_case_insensitive() {
    let excl = vec!["Test".to_string()];
    let patterns = ExcludePatterns::from_dirs(&excl);
    assert!(patterns.matches(&normalize_path("src/test/Service.cs")));
    assert!(patterns.matches(&normalize_path("src/TEST/Service.cs")));
}

#[test]
fn test_exclude_patterns_empty() {
    let excl: Vec<String> = vec![];
    let patterns = ExcludePatterns::from_dirs(&excl);
    assert!(patterns.is_empty());
    assert!(!patterns.matches(&normalize_path("src/test/Service.cs")));
}

#[test]
fn test_exclude_patterns_multiple() {
    let excl = vec!["test".to_string(), "mock".to_string()];
    let patterns = ExcludePatterns::from_dirs(&excl);
    assert!(patterns.matches(&normalize_path("src/test/Service.cs")));
    assert!(patterns.matches(&normalize_path("src/mock/Helper.cs")));
    assert!(!patterns.matches(&normalize_path("src/main/Service.cs")));
}

#[test]
fn test_is_doc_comment_line_variants() {
    assert!(is_doc_comment_line("    /// <summary>"));
    assert!(is_doc_comment_line("///"));
    assert!(is_doc_comment_line("/// text"));
    assert!(is_doc_comment_line("    /**"));
    assert!(is_doc_comment_line("     * continuation"));
    assert!(is_doc_comment_line("     */"));
    assert!(is_doc_comment_line("  *"));
    assert!(!is_doc_comment_line("  // regular comment"));
    assert!(!is_doc_comment_line("  public void Method()"));
    assert!(!is_doc_comment_line(""));
    assert!(!is_doc_comment_line("   "));
}

#[test]
fn test_inject_body_with_doc_comments_csharp() {
    // Create a temp file with C# code
    let content = "using System;\n\
                   \n\
                   /// <summary>\n\
                   /// Validates the order.\n\
                   /// </summary>\n\
                   [Authorize]\n\
                   public bool ValidateOrder(Order order)\n\
                   {\n\
                       return true;\n\
                   }\n";
    let dir = std::env::temp_dir().join("search_test_doc_comments_cs");
    let _ = std::fs::create_dir_all(&dir);
    let file_path = dir.join("test.cs");
    std::fs::write(&file_path, content).unwrap();
    let file_str = file_path.to_string_lossy().to_string();

    let mut obj = json!({});
    let mut cache: HashMap<String, Option<BodySource>> = HashMap::new();
    let mut total = 0usize;

    // line_start=6 (1-based, [Authorize] line), line_end=10
    inject_body_into_obj(
        &mut obj, &file_str, 6, 10, &mut cache, &mut total, 100, 500, true,
        None, None,
    );

    // Body should start at the /// line (line 3, 1-based)
    assert_eq!(obj["bodyStartLine"], 3, "bodyStartLine should be 3 (first /// line)");
    assert_eq!(obj["docCommentLines"], 3, "docCommentLines should be 3");
    let body = obj["body"].as_array().unwrap();
    assert!(body[0].as_str().unwrap().contains("/// <summary>"),
        "First body line should be the doc comment");

    // Cleanup
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_inject_body_without_doc_comments_flag() {
    let content = "/// <summary>\n\
                   /// Doc text.\n\
                   /// </summary>\n\
                   public void Method()\n\
                   {\n\
                   }\n";
    let dir = std::env::temp_dir().join("search_test_no_doc_flag");
    let _ = std::fs::create_dir_all(&dir);
    let file_path = dir.join("test.cs");
    std::fs::write(&file_path, content).unwrap();
    let file_str = file_path.to_string_lossy().to_string();

    let mut obj = json!({});
    let mut cache: HashMap<String, Option<BodySource>> = HashMap::new();
    let mut total = 0usize;

    // line_start=4, line_end=6, include_doc_comments=false
    inject_body_into_obj(
        &mut obj, &file_str, 4, 6, &mut cache, &mut total, 100, 500, false,
        None, None,
    );

    assert_eq!(obj["bodyStartLine"], 4, "bodyStartLine should be 4 (no expansion)");
    assert!(obj.get("docCommentLines").is_none(), "No docCommentLines when flag is false");
    let body = obj["body"].as_array().unwrap();
    assert!(body[0].as_str().unwrap().contains("public void Method"),
        "First line should be the method declaration");

    let _ = std::fs::remove_dir_all(&dir);
}

// ─── Phase 5a: strip bodies before truncation tests ─────────────

#[test]
fn test_truncate_phase5a_strips_bodies_preserves_signatures() {
    // Build a definitions response with body fields that's over budget
    let mut defs = Vec::new();
    for i in 0..20 {
        let body_lines: Vec<String> = (0..50).map(|j| format!("    code line {} in method {}", j, i)).collect();
        defs.push(json!({
            "name": format!("Method_{}", i),
            "kind": "method",
            "file": format!("file_{}.cs", i),
            "lines": format!("{}-{}", i * 100, i * 100 + 50),
            "parent": "MyClass",
            "body": body_lines,
            "bodyStartLine": i * 100,
            "bodyTruncated": false,
        }));
    }
    let output = json!({
        "definitions": defs,
        "summary": {
            "totalResults": 20,
            "returned": 20,
        }
    });

    let initial_size = serde_json::to_string(&output).unwrap().len();
    // Use a budget small enough to trigger Phase 5a but large enough
    // that stripping bodies alone should suffice (signatures are small)
    let budget = 2000;
    assert!(initial_size > budget, "Test setup: should exceed budget ({} > {})", initial_size, budget);

    let result = truncate_large_response(output, budget);

    // All 20 definitions should be preserved (signatures only)
    let result_defs = result.get("definitions").and_then(|d| d.as_array()).unwrap();
    // If budget is small enough, phase 5b may still truncate some, but should keep MORE than without 5a
    // The key check: remaining entries should NOT have body fields
    for def in result_defs {
        assert!(def.get("body").is_none(),
            "Body should be stripped from definitions entries");
        assert!(def.get("bodyStartLine").is_none(),
            "bodyStartLine should be stripped");
        // Signatures should be preserved
        assert!(def.get("name").is_some(),
            "name (signature) should be preserved");
        assert!(def.get("kind").is_some(),
            "kind (signature) should be preserved");
    }

    // Summary should indicate bodies were stripped
    let summary = result.get("summary").unwrap();
    assert_eq!(summary.get("bodiesStrippedForSize").and_then(|v| v.as_bool()), Some(true),
        "summary.bodiesStrippedForSize should be true");
}

#[test]
fn test_truncate_phase5a_no_body_fields_noop() {
    // Definitions without body fields — Phase 5a should be a no-op
    let mut defs = Vec::new();
    for i in 0..500 {
        defs.push(json!({
            "name": format!("LongDefinitionName_{}", i),
            "kind": "property",
            "file": format!("/some/very/long/path/to/deep/file_{}.cs", i),
            "lines": format!("{}-{}", i * 10, i * 10 + 5),
            "parent": format!("SomeParentClass_{}", i % 50),
        }));
    }
    let output = json!({
        "definitions": defs,
        "summary": {
            "totalResults": 500,
            "returned": 500,
        }
    });

    let initial_size = serde_json::to_string(&output).unwrap().len();
    assert!(initial_size > DEFAULT_MAX_RESPONSE_BYTES, "Test setup: should exceed budget");

    let result = truncate_large_response(output, DEFAULT_MAX_RESPONSE_BYTES);

    // Phase 5a should not have set bodiesStrippedForSize (no bodies to strip)
    let summary = result.get("summary").unwrap();
    assert!(summary.get("bodiesStrippedForSize").is_none(),
        "bodiesStrippedForSize should not be set when no bodies were stripped");

    // Phase 5b should have truncated the array
    let result_defs = result.get("definitions").and_then(|d| d.as_array()).unwrap();
    assert!(result_defs.len() < 500, "Definitions should be truncated by Phase 5b");
}

#[test]
fn test_truncate_phase5a_strips_nested_caller_bodies() {
    // callTree with nested callers that have body fields
    let call_tree = vec![json!({
        "method": "ProcessOrder",
        "class": "OrderService",
        "line": 10,
        "callSite": 25,
        "body": (0..100).map(|i| format!("  line {}", i)).collect::<Vec<_>>(),
        "bodyStartLine": 10,
        "callers": [
            {
                "method": "HandleRequest",
                "class": "Controller",
                "line": 50,
                "callSite": 60,
                "body": (0..100).map(|i| format!("  nested line {}", i)).collect::<Vec<_>>(),
                "bodyStartLine": 50,
            }
        ]
    })];
    let output = json!({
        "callTree": call_tree,
        "summary": { "totalNodes": 2 }
    });

    let budget = 500; // Very small budget to force truncation
    let result = truncate_large_response(output, budget);

    // Body should be stripped from both root and nested callers
    if let Some(tree) = result.get("callTree").and_then(|t| t.as_array()) {
        for node in tree {
            assert!(node.get("body").is_none(), "Root node body should be stripped");
            assert!(node.get("bodyStartLine").is_none(), "Root node bodyStartLine should be stripped");
            if let Some(callers) = node.get("callers").and_then(|c| c.as_array()) {
                for caller in callers {
                    assert!(caller.get("body").is_none(), "Nested caller body should be stripped");
                    assert!(caller.get("bodyStartLine").is_none(), "Nested caller bodyStartLine should be stripped");
                }
            }
            // Method/class metadata should be preserved
            assert!(node.get("method").is_some(), "method should be preserved");
        }
    }
}

// ─── Unit tests for extracted phase functions ──────────────────

#[test]
fn test_phase_measure_json_size() {
    let v = json!({"key": "value"});
    let size = measure_json_size(&v);
    assert!(size > 0, "measure_json_size should return positive size");
    assert_eq!(size, serde_json::to_string(&v).unwrap().len());
}

#[test]
fn test_phase_cap_lines_per_file_truncates() {
    let many_lines: Vec<u32> = (1..=200).collect();
    let mut output = json!({
        "files": [
            {
                "path": "a.cs",
                "lines": many_lines,
                "lineContent": [{
                    "startLine": 1,
                    "lines": (0..200).map(|j| format!("code line {}", j)).collect::<Vec<_>>(),
                    "matchIndices": (0..200).collect::<Vec<_>>(),
                }]
            }
        ],
        "summary": {"totalFiles": 1}
    });
    let mut reasons = Vec::new();

    phase_cap_lines_per_file(&mut output, &mut reasons);

    let files = output["files"].as_array().unwrap();
    let lines = files[0]["lines"].as_array().unwrap();
    assert!(lines.len() <= MAX_LINES_PER_FILE,
        "Lines should be capped to {}, got {}", MAX_LINES_PER_FILE, lines.len());
    assert!(files[0]["linesOmitted"].as_u64().unwrap() > 0,
        "linesOmitted should be set");
    assert!(files[0].get("lineContent").is_some(),
        "lineContent should be preserved as a capped preview");
    assert!(files[0].get("lineContentOmitted").is_none(),
        "lineContentOmitted should only be set when preview is fully removed");
    assert!(files[0]["lineContentLinesOmitted"].as_u64().unwrap() > 0,
        "lineContentLinesOmitted should be set");
    let preview_lines = files[0]["lineContent"][0]["lines"].as_array().unwrap();
    assert!(preview_lines.len() <= MAX_LINE_CONTENT_LINES_PER_FILE,
        "lineContent preview should be capped");
    assert!(!reasons.is_empty(), "Should add a reason");
}

#[test]
fn test_phase_cap_lines_per_file_truncates_line_content_across_groups() {
    let many_lines: Vec<u32> = (1..=200).collect();
    let mut output = json!({
        "files": [{
            "path": "a.cs",
            "lines": many_lines,
            "lineContent": [
                {
                    "startLine": 1,
                    "lines": (0..30).map(|j| format!("group 1 line {}", j)).collect::<Vec<_>>(),
                    "matchIndices": [0, 10, 20],
                },
                {
                    "startLine": 100,
                    "lines": (0..30).map(|j| format!("group 2 line {}", j)).collect::<Vec<_>>(),
                    "matchIndices": [0, 10, 20],
                },
                {
                    "startLine": 200,
                    "lines": (0..30).map(|j| format!("group 3 line {}", j)).collect::<Vec<_>>(),
                    "matchIndices": [0, 10, 20],
                }
            ]
        }],
        "summary": {"totalFiles": 1}
    });
    let mut reasons = Vec::new();

    phase_cap_lines_per_file(&mut output, &mut reasons);

    let file = &output["files"][0];
    let line_content = file["lineContent"].as_array().unwrap();
    assert_eq!(line_content.len(), 2, "third preview group should be dropped");
    assert_eq!(line_content[0]["lines"].as_array().unwrap().len(), 30);
    assert_eq!(line_content[1]["lines"].as_array().unwrap().len(), 20,
        "second preview group should be partially kept");
    assert_eq!(line_content[1]["matchIndices"], json!([0, 10]),
        "match indices beyond the kept source lines should be pruned");
    assert_eq!(file["lineContentLinesOmitted"], json!(40));
    assert!(file.get("lineContentOmitted").is_none());
    assert!(!reasons.is_empty(), "Should add a reason");
}

#[test]
fn test_phase_cap_lines_per_file_noop_when_small() {
    let mut output = json!({
        "files": [{"path": "a.cs", "lines": [1, 2, 3]}],
        "summary": {"totalFiles": 1}
    });
    let mut reasons = Vec::new();

    phase_cap_lines_per_file(&mut output, &mut reasons);

    let files = output["files"].as_array().unwrap();
    assert_eq!(files[0]["lines"].as_array().unwrap().len(), 3,
        "Small lines array should be unchanged");
    assert!(files[0].get("linesOmitted").is_none(),
        "linesOmitted should not be set for small arrays");
}

#[test]
fn test_phase_cap_matched_tokens_truncates() {
    let many_tokens: Vec<String> = (0..500).map(|i| format!("token_{}", i)).collect();
    let mut output = json!({
        "files": [],
        "summary": {"totalFiles": 0, "matchedTokens": many_tokens}
    });
    let mut reasons = Vec::new();

    phase_cap_matched_tokens(&mut output, &mut reasons);

    let tokens = output["summary"]["matchedTokens"].as_array().unwrap();
    assert!(tokens.len() <= MAX_MATCHED_TOKENS,
        "matchedTokens should be capped to {}, got {}", MAX_MATCHED_TOKENS, tokens.len());
    assert!(output["summary"]["matchedTokensOmitted"].as_u64().unwrap() > 0);
    assert!(!reasons.is_empty());
}

#[test]
fn test_phase_cap_matched_tokens_noop_when_small() {
    let mut output = json!({
        "summary": {"matchedTokens": ["a", "b"]}
    });
    let mut reasons = Vec::new();

    phase_cap_matched_tokens(&mut output, &mut reasons);

    let tokens = output["summary"]["matchedTokens"].as_array().unwrap();
    assert_eq!(tokens.len(), 2);
    assert!(reasons.is_empty(), "Should not add a reason when no truncation");
}

#[test]
fn test_phase_remove_lines_arrays() {
    let mut output = json!({
        "files": [
            {"path": "a.cs", "lines": [1, 2, 3]},
            {"path": "b.cs", "lines": [4, 5]}
        ],
        "summary": {"totalFiles": 2}
    });
    let mut reasons = Vec::new();

    phase_remove_lines_arrays(&mut output, &mut reasons);

    let files = output["files"].as_array().unwrap();
    for file in files {
        assert!(file.get("lines").is_none(), "lines array should be removed");
    }
    assert!(!reasons.is_empty());
}

#[test]
fn test_phase_reduce_file_count() {
    let mut files = Vec::new();
    for i in 0..100 {
        files.push(json!({"path": format!("file_{}.cs", i), "score": 0.1}));
    }
    let mut output = json!({
        "files": files,
        "summary": {"totalFiles": 100}
    });
    let mut reasons = Vec::new();

    // Use a small budget so files must be reduced
    phase_reduce_file_count(&mut output, 500, &mut reasons);

    let result_files = output["files"].as_array().unwrap();
    assert!(result_files.len() < 100,
        "File count should be reduced from 100, got {}", result_files.len());
    assert!(!result_files.is_empty(), "Should keep at least 1 file");
    assert!(!reasons.is_empty());
}

#[test]
fn test_phase_strip_body_fields_strips_definitions() {
    let mut output = json!({
        "definitions": [
            {
                "name": "Method1",
                "kind": "method",
                "body": ["line1", "line2"],
                "bodyStartLine": 10,
                "bodyTruncated": false,
                "totalBodyLines": 2,
                "docCommentLines": 0
            }
        ],
        "summary": {"returned": 1}
    });
    let mut reasons = Vec::new();

    phase_strip_body_fields(&mut output, &mut reasons);

    let defs = output["definitions"].as_array().unwrap();
    assert!(defs[0].get("body").is_none(), "body should be stripped");
    assert!(defs[0].get("bodyStartLine").is_none(), "bodyStartLine should be stripped");
    assert!(defs[0].get("bodyTruncated").is_none(), "bodyTruncated should be stripped");
    assert!(defs[0].get("totalBodyLines").is_none(), "totalBodyLines should be stripped");
    assert!(defs[0].get("docCommentLines").is_none(), "docCommentLines should be stripped");
    assert!(defs[0].get("name").is_some(), "name should be preserved");
    assert!(defs[0].get("kind").is_some(), "kind should be preserved");
    assert!(!reasons.is_empty());
    assert_eq!(output["summary"]["bodiesStrippedForSize"], true);
}

#[test]
fn test_phase_strip_body_fields_noop_without_bodies() {
    let mut output = json!({
        "definitions": [
            {"name": "Method1", "kind": "method"}
        ],
        "summary": {"returned": 1}
    });
    let mut reasons = Vec::new();

    phase_strip_body_fields(&mut output, &mut reasons);

    assert!(reasons.is_empty(), "Should not add a reason when no bodies stripped");
    assert!(output["summary"].get("bodiesStrippedForSize").is_none());
}

#[test]
fn test_phase_truncate_largest_array_definitions() {
    let mut defs = Vec::new();
    for i in 0..100 {
        defs.push(json!({"name": format!("Def_{}", i), "kind": "method"}));
    }
    let mut output = json!({
        "definitions": defs,
        "summary": {"returned": 100}
    });
    let mut reasons = Vec::new();

    // Budget smaller than total size
    phase_truncate_largest_array(&mut output, 500, &mut reasons);

    let result_defs = output["definitions"].as_array().unwrap();
    assert!(result_defs.len() < 100,
        "Definitions should be truncated, got {}", result_defs.len());
    assert!(!reasons.is_empty());
    assert!(output["summary"]["returned"].as_u64().is_some(),
        "summary.returned should be updated");
}

#[test]
fn test_phase_truncate_largest_array_noop_when_under_budget() {
    let mut output = json!({
        "definitions": [{"name": "A"}],
        "summary": {"returned": 1}
    });
    let mut reasons = Vec::new();

    // Very large budget — no truncation needed
    phase_truncate_largest_array(&mut output, 100_000, &mut reasons);

    assert_eq!(output["definitions"].as_array().unwrap().len(), 1);
    assert!(reasons.is_empty(), "Should not add reason when under budget");
}

#[test]
fn test_continuation_token_rejects_query_and_generation_drift() {
    let ctx = HandlerContext::default();
    let first = parse_page_request(
        &ctx,
        "xray_definitions",
        &json!({ "name": ["Service"], "maxResults": 2, "offset": 0 }),
    ).unwrap();
    let token = continuation_token(
        first.index_epoch,
        2,
        &first.query_fingerprint,
    );
    let continued = parse_page_request(
        &ctx,
        "xray_definitions",
        &json!({
            "name": ["Service"],
            "maxResults": 2,
            "continuationToken": token,
        }),
    ).unwrap();
    assert_eq!(continued.offset, 2);

    let query_error = parse_page_request(
        &ctx,
        "xray_definitions",
        &json!({
            "name": ["Other"],
            "maxResults": 2,
            "continuationToken": continuation_token(
                first.index_epoch,
                2,
                &first.query_fingerprint,
            ),
        }),
    ).unwrap_err();
    assert!(query_error.contains("does not match"), "{query_error}");

    ctx.index_epoch.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    let stale_error = parse_page_request(
        &ctx,
        "xray_definitions",
        &json!({
            "name": ["Service"],
            "maxResults": 2,
            "continuationToken": continuation_token(
                first.index_epoch,
                2,
                &first.query_fingerprint,
            ),
        }),
    ).unwrap_err();
    assert!(stale_error.contains("stale"), "{stale_error}");
}


#[test]
fn test_call_tree_continuation_token_carries_root_and_node_offsets() {
    let ctx = HandlerContext::default();
    let args = json!({ "method": ["process"], "maxResults": 2 });
    let first = parse_page_request(&ctx, "xray_callers", &args).unwrap();
    let token = call_tree_node_continuation_token(
        first.index_epoch,
        3,
        7,
        &first.query_fingerprint,
    );
    let continued = parse_page_request(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["process"],
            "maxResults": 2,
            "continuationToken": token,
        }),
    ).unwrap();
    assert_eq!(continued.offset, 3);
    assert_eq!(continued.node_offset, Some(7));

    let malformed = parse_page_request(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["process"],
            "maxResults": 2,
            "continuationToken": format!(
                "xrt1.{}.3.bad.{}",
                first.index_epoch,
                first.query_fingerprint,
            ),
        }),
    ).unwrap_err();
    assert!(malformed.contains("malformed"), "{malformed}");

    let definition_args = json!({ "name": ["Service"], "maxResults": 2 });
    let definition_page =
        parse_page_request(&ctx, "xray_definitions", &definition_args).unwrap();
    let wrong_tool = parse_page_request(
        &ctx,
        "xray_definitions",
        &json!({
            "name": ["Service"],
            "maxResults": 2,
            "continuationToken": call_tree_node_continuation_token(
                definition_page.index_epoch,
                0,
                1,
                &definition_page.query_fingerprint,
            ),
        }),
    ).unwrap_err();
    assert!(wrong_tool.contains("only valid for xray_callers"), "{wrong_tool}");
}


#[test]
fn test_content_index_publication_invalidates_continuation_token() {
    let ctx = HandlerContext::default();
    let first = parse_page_request(
        &ctx,
        "xray_callers",
        &json!({ "method": ["process"], "maxResults": 2 }),
    ).unwrap();
    let token = continuation_token(first.index_epoch, 2, &first.query_fingerprint);

    *ctx.index.write().unwrap() = crate::ContentIndex {
        total_tokens: 1,
        ..Default::default()
    };
    record_content_index_publish(&ctx.index_epoch);

    let stale_error = parse_page_request(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["process"],
            "maxResults": 2,
            "continuationToken": token,
        }),
    ).unwrap_err();
    assert!(stale_error.contains("stale"), "{stale_error}");
}

#[test]
fn test_page_request_nulls_are_unset_and_fingerprint_is_key_order_independent() {
    let ctx = HandlerContext::default();
    let mut first_args = serde_json::Map::new();
    first_args.insert("name".to_string(), json!(["Service"]));
    first_args.insert("maxResults".to_string(), json!(2));
    first_args.insert("offset".to_string(), Value::Null);
    first_args.insert("continuationToken".to_string(), Value::Null);
    let mut second_args = serde_json::Map::new();
    second_args.insert("continuationToken".to_string(), Value::Null);
    second_args.insert("offset".to_string(), Value::Null);
    second_args.insert("maxResults".to_string(), json!(2));
    second_args.insert("name".to_string(), json!(["Service"]));

    let first = parse_page_request(
        &ctx,
        "xray_definitions",
        &Value::Object(first_args),
    ).unwrap();
    let second = parse_page_request(
        &ctx,
        "xray_definitions",
        &Value::Object(second_args),
    ).unwrap();
    assert_eq!(first.offset, 0);
    assert!(!first.requested);
    assert_eq!(first.query_fingerprint, second.query_fingerprint);
    assert_eq!(read_non_negative_usize(&json!({ "maxResults": null }), "maxResults", 7).unwrap(), 7);
}

#[test]
fn test_body_stripping_lowers_evidence_level() {
    let mut output = json!({
        "definitions": [{ "name": "Run", "body": ["line"] }],
        "summary": { "totalBodyLinesReturned": 8 },
        "resultStatus": {
            "evidenceLevel": "full_body",
            "safeForExactSemantics": true,
            "shown": { "nodes": 1, "bodyLines": 8 },
            "total": { "nodes": 3, "bodyLines": 12 },
            "omitted": { "nodes": 2, "bodyLines": 4 },
            "page": { "totalKnown": false },
        },
    });
    let mut reasons = Vec::new();
    phase_strip_body_fields(&mut output, &mut reasons);
    assert_eq!(output["resultStatus"]["evidenceLevel"], "index_map");
    assert_eq!(output["resultStatus"]["safeForExactSemantics"], false);
    assert_eq!(output["summary"]["totalBodyLinesReturned"], 0);
    assert_eq!(output["resultStatus"]["shown"]["bodyLines"], 0);
    assert_eq!(output["resultStatus"]["total"]["bodyLines"], 12);
    assert_eq!(output["resultStatus"]["omitted"]["bodyLines"], 12);
}

#[test]
fn test_recoverable_page_truncation_advances_by_actual_prefix() {
    let page_request = PageRequest {
        offset: 4,
        node_offset: None,
        requested: true,
        workspace_generation: 7,
        index_epoch: 7,
        query_fingerprint: "a".repeat(64),
    };
    let definitions: Vec<Value> = (0..10)
        .map(|index| json!({
            "name": format!("Definition{index}"),
            "signature": "x".repeat(240 + index * 17),
        }))
        .collect();
    let mut status = build_result_status(
        "partial",
        false,
        true,
        false,
        "index_map",
        vec!["max_results_limit".to_string()],
    );
    attach_page_status(&mut status, "definitions", &page_request, definitions.len(), 30);
    let output = json!({
        "definitions": definitions,
        "summary": { "returned": 10 },
        "resultStatus": status,
    });

    let truncated = truncate_large_response(output, 1_600);
    let returned = truncated["definitions"].as_array().unwrap().len();
    assert!(returned > 0 && returned < 10, "{truncated:#}");
    assert_eq!(truncated["resultStatus"]["page"]["returned"], returned);
    assert_eq!(truncated["resultStatus"]["page"]["nextOffset"], 4 + returned);
    assert!(truncated["resultStatus"]["page"]["continuationToken"].as_str().is_some());
    assert!(serde_json::to_vec(&truncated).unwrap().len() <= 1_600, "{truncated:#}");
}

#[test]
fn test_recoverable_page_hint_priority_at_fixed_16k_budget() {
    let budget = 16 * 1024;
    for (entry_bytes, hint_bytes, compact_wins) in [(2_000, 4_000, true), (10_000, 100, false)] {
        let page_request = PageRequest {
            offset: 4,
            node_offset: None,
            requested: true,
            workspace_generation: 7,
            index_epoch: 7,
            query_fingerprint: "a".repeat(64),
        };
        let definitions: Vec<Value> = (0..10).map(|index| json!({
            "name": format!("Definition{index}"),
            "signature": "x".repeat(entry_bytes),
        })).collect();
        let mut status = build_result_status(
            "partial", false, true, false, "index_map",
            vec!["max_results_limit".to_string()],
        );
        attach_page_status(&mut status, "definitions", &page_request, definitions.len(), 30);
        let query = json!({
            "tool": "xray_definitions",
            "args": { "file": ["src/example.rs"], "containsLine": 1, "includeBody": true },
            "reason": "x".repeat(hint_bytes),
        });
        let output = json!({
            "definitions": definitions,
            "summary": { "returned": 10, "nextStepQuery": query, "nextStepHint": "Read selected definition." },
            "recommendedNextQueries": [query],
            "resultStatus": status,
        });
        let mut bare = output.clone();
        bare.as_object_mut().unwrap().remove("recommendedNextQueries");
        bare["summary"].as_object_mut().unwrap().remove("nextStepQuery");
        bare["summary"].as_object_mut().unwrap().remove("nextStepHint");
        let original_bytes = measure_json_size(&output);
        let fitted = try_fit_recoverable_page(&output, "definitions", budget, &[], original_bytes).unwrap();
        let bare_fitted = try_fit_recoverable_page(&bare, "definitions", budget, &[], original_bytes).unwrap();
        let returned = fitted["definitions"].as_array().unwrap().len();
        assert_eq!(returned, bare_fitted["definitions"].as_array().unwrap().len());
        assert_eq!(fitted["definitions"].as_array().unwrap().as_slice(), &output["definitions"].as_array().unwrap()[..returned]);
        assert!(measure_json_size(&fitted) <= budget);
        assert_eq!(fitted["resultStatus"]["page"]["nextOffset"], 4 + returned);
        if compact_wins {
            assert!(returned > 1);
            assert!(fitted.get("recommendedNextQueries").is_none());
            assert!(fitted["summary"].get("nextStepQuery").is_none());
            assert!(fitted["summary"].get("nextStepHint").is_none());
        } else {
            assert_eq!(returned, 1);
            assert_eq!(fitted["recommendedNextQueries"], output["recommendedNextQueries"]);
            assert_eq!(fitted["summary"]["nextStepQuery"], query);
            assert_eq!(fitted["summary"]["nextStepHint"], output["summary"]["nextStepHint"]);
        }
    }
}

#[test]
fn test_recoverable_page_oversized_first_item_returns_bounded_error() {
    let page_request = PageRequest {
        offset: 0,
        node_offset: None,
        requested: false,
        workspace_generation: 1,
        index_epoch: 1,
        query_fingerprint: "b".repeat(64),
    };
    let mut status = build_result_status(
        "complete",
        true,
        true,
        true,
        "index_map",
        Vec::new(),
    );
    attach_page_status(&mut status, "definitions", &page_request, 1, 1);
    let output = json!({
        "definitions": [{
            "name": "HugeDefinition",
            "signature": "x".repeat(20_000),
        }],
        "summary": { "returned": 1 },
        "resultStatus": status,
    });

    let truncated = truncate_large_response(output, 800);
    assert_eq!(truncated["error"]["code"], "single_item_exceeds_response_budget");
    assert_eq!(truncated["error"]["itemOffset"], 0);
    assert!(serde_json::to_vec(&truncated).unwrap().len() <= 800, "{truncated:#}");
}

#[test]
fn test_recoverable_grep_preview_uses_serialized_byte_boundary() {
    let short = "target \u{754c}\"\\\t";
    let input = json!({
        "files": [{
            "path": "target.rs",
            "occurrences": 2,
            "lines": [1, 2],
            "lineContent": [{
                "startLine": 1,
                "lines": ["x".repeat(10_000), short],
                "matchIndices": [0, 1],
            }],
        }],
        "summary": {"totalFiles": 1, "totalOccurrences": 2},
        "resultStatus": {"page": {"unit": "files", "offset": 0, "total": 1, "returned": 1}},
    });

    let run = |budget| {
        let fitted = truncate_large_response(input.clone(), budget);
        let mut result = ToolCallResult::success(format!("Guidance\n\n{}", json_to_string(&fitted)));
        restore_grep_response_previews(&mut result, &json_to_string(&input), budget);
        let text = &result.content[0].text;
        assert!(text.len() <= budget);
        (serde_json::from_str::<Value>(text.rsplit_once("\n\n").unwrap().1).unwrap(), text.len())
    };
    let (fitted, exact) = run(4_000);
    assert_eq!(fitted["files"][0]["lineContent"][0]["lines"][0], short);
    for budget in [exact - 1, exact, exact + 1] {
        let (output, _) = run(budget);
        let file = &output["files"][0];
        if budget < exact {
            assert_eq!(file["lineContentOmitted"], true);
            assert!(file.get("lineContent").is_none());
        } else {
            assert_eq!(output, fitted);
        }
    }
}

#[test]
fn test_recoverable_grep_page_strips_oversized_details_and_advances_cursor() {
    let first_path = "a".repeat(200);
    let second_path = "b".repeat(800);
    let output = json!({
        "files": [
            {
                "path": first_path,
                "occurrences": 10_000,
                "lines": (1..=10_000).collect::<Vec<u32>>(),
                "lineContent": [{ "lines": ["x".repeat(20_000)] }],
            },
            {
                "path": second_path,
                "occurrences": 1,
                "lines": [1],
            },
        ],
        "summary": {
            "totalFiles": 2,
            "totalOccurrences": 10_001,
        },
        "resultStatus": {
            "status": "partial",
            "complete": false,
            "safeForExhaustiveClaims": false,
            "safeForExactSemantics": true,
            "totalKnown": true,
            "evidenceLevel": "snippet",
            "reasons": ["max_results"],
            "shown": { "files": 2, "occurrences": 10_001 },
            "total": { "files": 2, "occurrences": 10_001 },
            "omitted": { "files": 0, "occurrences": 0 },
            "page": {
                "unit": "files",
                "offset": 0,
                "returned": 2,
                "total": 2,
                "totalKnown": true,
                "workspaceGeneration": 1,
                "indexEpoch": 1,
                "queryFingerprint": "c".repeat(64),
            },
        },
    });

    let truncated = truncate_large_response(output, 1_600);
    assert!(truncated.get("error").is_none(), "{truncated:#}");
    let files = truncated["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{truncated:#}");
    assert_eq!(files[0]["path"], first_path);
    assert!(files[0].get("lines").is_none());
    assert!(files[0].get("lineContent").is_none());
    assert_eq!(files[0]["lineContentOmitted"], true);
    assert_eq!(truncated["resultStatus"]["page"]["returned"], 1);
    assert_eq!(truncated["resultStatus"]["page"]["nextOffset"], 1);
    assert!(truncated["resultStatus"]["page"]["continuationToken"].is_string());
    assert!(measure_json_size(&truncated) <= 1_600);
}

#[test]
fn test_single_file_compact_page_does_not_advertise_missing_cursor() {
    let _prefix = GuidancePrefixOverrideGuard::set(Some(true));
    let output = json!({
        "execution": { "details": "x".repeat(500) },
        "analysisContext": { "details": "x".repeat(500) },
        "files": [{
            "path": "only.rs",
            "occurrences": 10_000,
            "lines": (1..=10_000).collect::<Vec<u32>>(),
            "lineContent": [{ "lines": ["x".repeat(20_000)] }],
        }],
        "summary": {
            "totalFiles": 1,
            "totalOccurrences": 10_000,
            "nextStepHint": "Narrow the query with file or directory filters.",
            "hint": "Use countOnly=true or narrow the query.",
        },
        "resultStatus": {
            "status": "complete",
            "complete": true,
            "safeForExhaustiveClaims": true,
            "safeForExactSemantics": true,
            "totalKnown": true,
            "evidenceLevel": "snippet",
            "reasons": [],
            "shown": { "files": 1, "occurrences": 10_000 },
            "total": { "files": 1, "occurrences": 10_000 },
            "omitted": { "files": 0, "occurrences": 0 },
            "page": {
                "unit": "files",
                "offset": 0,
                "returned": 1,
                "total": 1,
                "totalKnown": true,
                "workspaceGeneration": 1,
                "indexEpoch": 1,
                "queryFingerprint": "d".repeat(64),
            },
        },
    });

    let truncated = truncate_large_response(output, 1_600);
    assert!(truncated.get("error").is_none(), "{truncated:#}");
    assert!(truncated["resultStatus"]["page"].get("continuationToken").is_none());
    assert!(!truncated["summary"]["nextStepHint"]
        .as_str()
        .unwrap_or("")
        .contains("continuationToken"));
    assert!(truncated["summary"]["hint"].as_str().is_some());
    assert!(measure_json_size(&truncated) <= 1_600);
}

#[test]
fn test_empty_grep_page_truncation_preserves_provenance() {
    let output = json!({
        "files": [],
        "summary": {
            "totalFiles": 0,
            "totalOccurrences": 0,
            "termsSearched": (0..500)
                .map(|index| format!("oversized_term_{index:03}_{}", "x".repeat(40)))
                .collect::<Vec<_>>(),
        },
        "resultStatus": {
            "status": "complete",
            "complete": true,
            "safeForExhaustiveClaims": true,
            "safeForExactSemantics": true,
            "totalKnown": true,
            "evidenceLevel": "snippet",
            "reasons": [],
            "shown": { "files": 0, "occurrences": 0 },
            "total": { "files": 0, "occurrences": 0 },
            "omitted": { "files": 0, "occurrences": 0 },
            "page": {
                "unit": "files",
                "offset": 0,
                "returned": 0,
                "total": 0,
                "totalKnown": true,
                "workspaceGeneration": 1,
                "indexEpoch": 1,
                "queryFingerprint": "e".repeat(64),
            },
        },
    });
    let original_bytes = measure_json_size(&output);

    let truncated = truncate_large_response(output, 1_200);
    assert!(truncated.get("error").is_none(), "{truncated:#}");
    assert_eq!(truncated["summary"]["responseTruncated"], true);
    assert_eq!(truncated["summary"]["originalResponseBytes"], original_bytes);
    assert_eq!(truncated["resultStatus"]["status"], "partial");
    assert!(truncated["resultStatus"]["truncationDetails"].is_array());
}

#[test]
fn test_oversized_call_tree_node_pages_reconstruct_original_tree() {
    fn make_node(method: String, callers: Vec<Value>) -> Value {
        let mut node = json!({
            "nodeKind": "caller",
            "method": method,
            "file": "LargeGraph.cs",
            "line": 10,
            "signature": "x".repeat(180),
        });
        if !callers.is_empty() {
            node["callers"] = json!(callers);
        }
        node
    }

    fn reconstruct(node_id: &str, records: &[Value]) -> Value {
        let record = records
            .iter()
            .find(|record| record["nodeId"] == node_id)
            .unwrap();
        let mut node = record["node"].clone();
        for relation in ["callers", "callees", "children", "parents"] {
            let mut children: Vec<&Value> = records
                .iter()
                .filter(|candidate| {
                    candidate["parentNodeId"] == node_id
                        && candidate["relation"] == relation
                })
                .collect();
            children.sort_by_key(|child| child["ordinal"].as_u64().unwrap());
            if !children.is_empty() {
                node[relation] = Value::Array(
                    children
                        .into_iter()
                        .map(|child| reconstruct(child["nodeId"].as_str().unwrap(), records))
                        .collect(),
                );
            }
        }
        node
    }

    let children: Vec<Value> = (0..20)
        .map(|child| {
            let grandchildren = (0..2)
                .map(|grandchild| make_node(format!("Leaf{child}_{grandchild}"), Vec::new()))
                .collect();
            make_node(format!("Child{child}"), grandchildren)
        })
        .collect();
    let root = make_node("Root".to_string(), children);
    let total_nodes = count_tree_nodes(std::slice::from_ref(&root));
    assert_eq!(total_nodes, 61);

    let page_request = PageRequest {
        offset: 0,
        node_offset: None,
        requested: false,
        workspace_generation: 1,
        index_epoch: 1,
        query_fingerprint: "d".repeat(64),
    };
    let mut status = build_result_status(
        "complete",
        true,
        true,
        true,
        "ast_call_graph",
        Vec::new(),
    );
    add_collection_accounting(
        &mut status,
        json!({ "nodes": total_nodes }),
        json!({ "nodes": total_nodes }),
    );
    attach_page_status(&mut status, "topLevelRoots", &page_request, 1, 1);
    let tests_covering: Vec<Value> = (0..50)
        .map(|index| json!({ "method": format!("Test{index}"), "detail": "x".repeat(200) }))
        .collect();
    let original = json!({
        "callTree": [root.clone()],
        "rootMethod": { "method": "Root", "signature": "x".repeat(500) },
        "testsCovering": tests_covering,
        "grepReferences": [{ "file": "Other.cs", "lineContent": "x".repeat(500) }],
        "query": { "method": "Root", "depth": 3 },
        "summary": { "totalNodes": total_nodes },
        "resultStatus": status,
    });

    let max_bytes = 1_800usize;
    let mut node_offset = 0usize;
    let mut all_records = Vec::new();
    for _ in 0..100 {
        let mut request_output = original.clone();
        if node_offset > 0 {
            request_output["resultStatus"]["page"]["nodeOffset"] = json!(node_offset);
        }
        let page = truncate_large_response(request_output, max_bytes);
        assert!(measure_json_size(&page) <= max_bytes, "{page:#}");
        assert_eq!(page["resultStatus"]["page"]["unit"], "callTreeNodes", "{page:#}");
        assert!(page.get("rootMethod").is_none());
        assert!(page.get("testsCovering").is_none());
        assert!(page.get("grepReferences").is_none());
        let omitted_fields = page["summary"]["nodePageOmittedFields"].as_array().unwrap();
        assert!(omitted_fields.iter().any(|field| field == "testsCovering"));
        assert!(page["resultStatus"]["reasons"].as_array().unwrap().iter()
            .any(|reason| reason == "node_page_omits_auxiliary_fields"));
        let records = page["callTreeNodes"].as_array().unwrap();
        assert!(!records.is_empty(), "{page:#}");
        all_records.extend(records.iter().cloned());

        let Some(next_offset) = page["resultStatus"]["page"]["nextOffset"].as_u64() else {
            assert!(page["resultStatus"]["page"].get("continuationToken").is_none());
            break;
        };
        assert!(page["resultStatus"]["page"]["continuationToken"]
            .as_str()
            .unwrap()
            .starts_with("xrt1."));
        node_offset = next_offset as usize;
    }

    assert_eq!(all_records.len(), total_nodes);
    let unique_ids: std::collections::HashSet<_> = all_records
        .iter()
        .map(|record| record["nodeId"].as_str().unwrap())
        .collect();
    assert_eq!(unique_ids.len(), total_nodes);
    let root_record = all_records
        .iter()
        .find(|record| record["parentNodeId"].is_null())
        .unwrap();
    for record in &all_records {
        if let Some(parent) = record["parentNodeId"].as_str() {
            assert!(unique_ids.contains(parent));
        }
        for relation in ["callers", "callees", "children", "parents"] {
            assert!(record["node"].get(relation).is_none());
        }
    }
    let reconstructed = reconstruct(root_record["nodeId"].as_str().unwrap(), &all_records);
    assert_eq!(reconstructed, root);

    let mut out_of_range = original.clone();
    out_of_range["resultStatus"]["page"]["nodeOffset"] = json!(total_nodes);
    let error = truncate_large_response(out_of_range.clone(), max_bytes);
    assert_eq!(error["error"]["code"], "continuation_offset_out_of_range");
    assert_eq!(error["error"]["unit"], "callTreeNodes");
    assert_eq!(error["error"]["rootOffset"], 0);
    assert_eq!(error["error"]["nodeOffset"], total_nodes);
    let result = truncate_response_if_needed(
        ToolCallResult::success(json_to_string(&out_of_range)),
        max_bytes,
    );
    assert!(result.is_error);
}

#[test]
fn test_oversized_single_call_tree_node_error_is_bounded() {
    let page_request = PageRequest {
        offset: 0,
        node_offset: None,
        requested: false,
        workspace_generation: 1,
        index_epoch: 1,
        query_fingerprint: "e".repeat(64),
    };
    let mut status = build_result_status(
        "complete",
        true,
        true,
        true,
        "ast_call_graph",
        Vec::new(),
    );
    add_collection_accounting(
        &mut status,
        json!({ "nodes": 1 }),
        json!({ "nodes": 1 }),
    );
    attach_page_status(&mut status, "topLevelRoots", &page_request, 1, 1);
    let output = json!({
        "callTree": [{
            "nodeKind": "caller",
            "method": "Huge",
            "signature": "x".repeat(20_000),
        }],
        "summary": { "totalNodes": 1 },
        "resultStatus": status,
    });

    let error = truncate_large_response(output.clone(), 1_600);
    assert_eq!(error["error"]["code"], "single_item_exceeds_response_budget");
    assert_eq!(error["error"]["unit"], "callTreeNodes");
    assert_eq!(error["error"]["rootOffset"], 0);
    assert_eq!(error["error"]["nodeOffset"], 0);
    assert!(measure_json_size(&error) <= 1_600);

    for budget in [1usize, 2, 10, 50] {
        let bounded = truncate_large_response(output.clone(), budget);
        assert!(measure_json_size(&bounded) <= budget, "budget={budget}: {bounded:#}");
        let result = truncate_response_if_needed(
            ToolCallResult::success(json_to_string(&output)),
            budget,
        );
        assert!(result.is_error, "budget={budget}: {}", result.content[0].text);
    }
}

#[test]
fn test_recoverable_page_tiny_budgets_remain_bounded() {
    let page_request = PageRequest {
        offset: 0,
        node_offset: None,
        requested: false,
        workspace_generation: 1,
        index_epoch: 1,
        query_fingerprint: "c".repeat(64),
    };
    let mut status = build_result_status(
        "complete",
        true,
        true,
        true,
        "index_map",
        Vec::new(),
    );
    attach_page_status(&mut status, "definitions", &page_request, 1, 1);
    let output = json!({
        "definitions": [{ "name": "Huge", "signature": "x".repeat(20_000) }],
        "summary": { "returned": 1 },
        "resultStatus": status,
    });

    for budget in [1usize, 2, 10, 50] {
        let truncated = truncate_large_response(output.clone(), budget);
        assert!(serde_json::to_vec(&truncated).unwrap().len() <= budget, "budget={budget}: {truncated:#}");
        assert!(is_response_truncation_error(&truncated, true));

        let result = truncate_response_if_needed(
            ToolCallResult::success(json_to_string(&output)),
            budget,
        );
        assert!(result.is_error, "budget={budget}: {}", result.content[0].text);
    }
    assert!(!is_response_truncation_error(&json!({
        "error": { "code": "domain_specific_error" },
        "results": [],
    }), false));
    assert!(!is_response_truncation_error(&json!({}), false));
    let unlimited = inject_metrics(
        ToolCallResult::success("{}".to_string()),
        &HandlerContext::default(),
        std::time::Instant::now(),
    );
    assert!(!unlimited.is_error);
}


#[test]
fn test_inject_body_with_doc_comments_jsdoc() {
    let content = "import { User } from './types';\n\
                   \n\
                   /**\n\
                   * Gets user by ID.\n\
                   * @param id - user ID\n\
                   */\n\
                   export async function getUser(id: string): Promise<User> {\n\
                       return fetch(`/users/${id}`);\n\
                   }\n";
    let dir = std::env::temp_dir().join("search_test_doc_comments_ts");
    let _ = std::fs::create_dir_all(&dir);
    let file_path = dir.join("test.ts");
    std::fs::write(&file_path, content).unwrap();
    let file_str = file_path.to_string_lossy().to_string();

    let mut obj = json!({});
    let mut cache: HashMap<String, Option<BodySource>> = HashMap::new();
    let mut total = 0usize;

    // line_start=7 (export async function), line_end=9
    inject_body_into_obj(
        &mut obj, &file_str, 7, 9, &mut cache, &mut total, 100, 500, true,
        None, None,
    );

    assert_eq!(obj["bodyStartLine"], 3, "bodyStartLine should be 3 (/** line)");
    assert_eq!(obj["docCommentLines"], 4, "docCommentLines should be 4 (/** through */)");
    let body = obj["body"].as_array().unwrap();
    assert!(body[0].as_str().unwrap().contains("/**"),
        "First body line should be the JSDoc start");

    let _ = std::fs::remove_dir_all(&dir);
}

// ─── bodyLineStart / bodyLineEnd tests ──────────────────────────────

#[test]
fn test_inject_body_reuses_source_snapshot_and_hash() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("snapshot.rs");
    std::fs::write(&path, "first\nsecond\n").unwrap();
    let path = path.to_str().unwrap();
    let mut cache = HashMap::new();
    let mut emitted = 0;
    let mut first = json!({});
    inject_body_into_obj(&mut first, path, 1, 1, &mut cache, &mut emitted, 0, 0, false, None, None);
    std::fs::write(path, "changed\nchanged\n").unwrap();
    let mut second = json!({});
    inject_body_into_obj(&mut second, path, 2, 2, &mut cache, &mut emitted, 0, 0, false, None, None);
    assert_eq!(cache.len(), 1);
    assert_eq!(first["body"], json!(["first"]));
    assert_eq!(second["body"], json!(["second"]));
    assert_eq!(first["bodySourceHash"], second["bodySourceHash"]);
    assert_eq!(emitted, 2);
}

#[test]
fn test_inject_body_anchor_window() {
    let content = (1..=100).map(|line| format!("line {line}")).collect::<Vec<_>>().join("\n");
    for (anchor, per_body, total_limit, expected_start, expected_end) in [
        (50, 8, 0, 47, 54),
        (10, 8, 0, 10, 17),
        (90, 8, 0, 83, 90),
        (50, 1, 0, 50, 50),
        (50, 8, 3, 49, 51),
        (50, 0, 0, 10, 90),
    ] {
        let mut cache = HashMap::from([("anchor.rs".to_string(), Some(BodySource::new(content.clone())))]);
        let mut obj = json!({"bodyAnchorLine": anchor});
        let mut total = 0;
        inject_body_into_obj(
            &mut obj, "anchor.rs", 10, 90, &mut cache, &mut total,
            per_body, total_limit, false, None, None,
        );
        assert_eq!(obj["bodyStartLine"], expected_start);
        assert_eq!(obj["bodyEndLine"], expected_end);
        assert_eq!(obj["bodyAnchorVisible"], true);
        assert_eq!(obj["body"][0], format!("line {expected_start}"));
        assert_eq!(obj["body"].as_array().unwrap().last().unwrap(), &json!(format!("line {expected_end}")));
        assert_eq!(total, (expected_end - expected_start + 1) as usize);
        assert_eq!(obj["bodyComplete"], expected_start == 10 && expected_end == 90);
    }
}

#[test]
fn test_inject_body_anchor_explicit_range_wins() {
    let content = (1..=100).map(|line| format!("line {line}")).collect::<Vec<_>>().join("\n");
    let mut cache = HashMap::from([("anchor.rs".to_string(), Some(BodySource::new(content)))]);
    let mut obj = json!({"bodyAnchorLine": 50});
    let mut total = 0;
    inject_body_into_obj(
        &mut obj, "anchor.rs", 10, 90, &mut cache, &mut total,
        8, 0, false, Some(20), Some(25),
    );
    assert_eq!(obj["bodyStartLine"], 20);
    assert_eq!(obj["bodyEndLine"], 25);
    assert_eq!(obj["bodyAnchorVisible"], false);
    assert_eq!(obj["bodyAnchorReason"], "outside_requested_range");
    assert_eq!(obj["bodyComplete"], false);
    assert_eq!(obj["bodyRangeComplete"], true);
}

#[test]
fn test_inject_body_body_line_range_filter() {
    // Create a 10-line file
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.cs");
    let content = (1..=10).map(|i| format!("line {}", i)).collect::<Vec<_>>().join("\n");
    std::fs::write(&file, &content).unwrap();
    let file_str = file.to_string_lossy().to_string();

    // Method spans lines 3-8 (1-based)
    let mut obj = json!({});
    let mut cache: HashMap<String, Option<BodySource>> = HashMap::new();
    let mut total = 0usize;

    // Request only lines 5-7 from the body
    inject_body_into_obj(
        &mut obj, &file_str, 3, 8, &mut cache, &mut total, 0, 0, false,
        Some(5), Some(7),
    );

    let body = obj["body"].as_array().unwrap();
    assert_eq!(body.len(), 3, "Should return 3 lines (5,6,7)");
    assert_eq!(body[0].as_str().unwrap(), "line 5");
    assert_eq!(body[1].as_str().unwrap(), "line 6");
    assert_eq!(body[2].as_str().unwrap(), "line 7");
    assert_eq!(obj["bodyStartLine"], 5, "bodyStartLine should be 5 (filtered)");
}

#[test]
fn test_inject_body_body_line_start_only() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big2.cs");
    let content = (1..=10).map(|i| format!("line {}", i)).collect::<Vec<_>>().join("\n");
    std::fs::write(&file, &content).unwrap();
    let file_str = file.to_string_lossy().to_string();

    // Method spans lines 2-9, request bodyLineStart=6 (no end)
    let mut obj = json!({});
    let mut cache: HashMap<String, Option<BodySource>> = HashMap::new();
    let mut total = 0usize;

    inject_body_into_obj(
        &mut obj, &file_str, 2, 9, &mut cache, &mut total, 0, 0, false,
        Some(6), None,
    );

    let body = obj["body"].as_array().unwrap();
    assert_eq!(body.len(), 4, "Should return lines 6-9 (4 lines)");
    assert_eq!(body[0].as_str().unwrap(), "line 6");
    assert_eq!(body[3].as_str().unwrap(), "line 9");
    assert_eq!(obj["bodyStartLine"], 6);
}

#[test]
fn test_inject_body_body_line_end_only() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big3.cs");
    let content = (1..=10).map(|i| format!("line {}", i)).collect::<Vec<_>>().join("\n");
    std::fs::write(&file, &content).unwrap();
    let file_str = file.to_string_lossy().to_string();

    // Method spans lines 2-9, request bodyLineEnd=5 (no start)
    let mut obj = json!({});
    let mut cache: HashMap<String, Option<BodySource>> = HashMap::new();
    let mut total = 0usize;

    inject_body_into_obj(
        &mut obj, &file_str, 2, 9, &mut cache, &mut total, 0, 0, false,
        None, Some(5),
    );

    let body = obj["body"].as_array().unwrap();
    assert_eq!(body.len(), 4, "Should return lines 2-5 (4 lines)");
    assert_eq!(body[0].as_str().unwrap(), "line 2");
    assert_eq!(body[3].as_str().unwrap(), "line 5");
    assert_eq!(obj["bodyStartLine"], 2);
}

#[test]
fn test_inject_body_body_line_range_outside_method() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big4.cs");
    let content = (1..=10).map(|i| format!("line {}", i)).collect::<Vec<_>>().join("\n");
    std::fs::write(&file, &content).unwrap();
    let file_str = file.to_string_lossy().to_string();

    // Method spans lines 3-5, request lines 7-9 (completely outside)
    let mut obj = json!({});
    let mut cache: HashMap<String, Option<BodySource>> = HashMap::new();
    let mut total = 0usize;

    inject_body_into_obj(
        &mut obj, &file_str, 3, 5, &mut cache, &mut total, 0, 0, false,
        Some(7), Some(9),
    );

    let body = obj["body"].as_array().unwrap();
    assert_eq!(body.len(), 0, "Should return empty body when range is outside method");
}

#[test]
fn test_inject_body_body_line_range_with_none_is_full_body() {

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big5.cs");
    let content = (1..=10).map(|i| format!("line {}", i)).collect::<Vec<_>>().join("\n");
    std::fs::write(&file, &content).unwrap();
    let file_str = file.to_string_lossy().to_string();

    // Method spans lines 3-8, no body line filter
    let mut obj = json!({});
    let mut cache: HashMap<String, Option<BodySource>> = HashMap::new();
    let mut total = 0usize;

    inject_body_into_obj(
        &mut obj, &file_str, 3, 8, &mut cache, &mut total, 0, 0, false,
        None, None,
    );

    let body = obj["body"].as_array().unwrap();
    assert_eq!(body.len(), 6, "Should return full body (lines 3-8)");
    assert_eq!(body[0].as_str().unwrap(), "line 3");
    assert_eq!(body[5].as_str().unwrap(), "line 8");
}

// ─── PERF-08: ensure_file_index single-flight gate tests ────────────

mod ensure_file_index_tests {
    use super::super::ensure_file_index;
    use crate::FileIndex;
    use crate::mcp::handlers::HandlerContext;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Barrier, Mutex};
    use std::thread;
    use std::time::Duration;

    /// Build a fresh `FileIndex` with no entries — cheap, suitable for
    /// the single-flight tests where the *count* of build invocations
    /// is the only thing under test, not the index contents themselves.
    fn empty_index(root: &str) -> FileIndex {
        FileIndex {
            root: root.to_string(),
            format_version: crate::FILE_INDEX_VERSION,
            created_at: 0,
            max_age_secs: 0,
            entries: Vec::new(),
            respect_git_exclude: false,
            hidden: false,
            no_ignore: false,
        }
    }

    /// PERF-08 AC #1 — single-flight on cold start under contention.
    /// Spawn 16 threads against a brand-new (`file_index = None`,
    /// `dirty = true`) `HandlerContext`. They all race into
    /// `ensure_file_index` simultaneously. Exactly one of them must
    /// run the build closure; the other 15 must observe the freshly
    /// built index without invoking `build_fn`. This pins the
    /// single-flight contract — without the gate, every thread would
    /// see `needs_rebuild=true` and run a parallel walk + 8 MB
    /// allocation + on-disk save.
    ///
    /// A `Barrier` is used to maximise the race window, and a small
    /// `sleep` inside the build closure widens it further so that
    /// even on a fast machine the late waiters reliably arrive while
    /// the slot is taken.
    #[test]
    fn test_ensure_file_index_single_flight_cold_start_16_threads() {
        let ctx = Arc::new(HandlerContext::default());
        let build_count = Arc::new(AtomicU64::new(0));
        let barrier = Arc::new(Barrier::new(16));

        let mut handles = Vec::with_capacity(16);
        for _ in 0..16 {
            let ctx = ctx.clone();
            let build_count = build_count.clone();
            let barrier = barrier.clone();
            handles.push(thread::spawn(move || {
                barrier.wait();
                ensure_file_index(&ctx, || {
                    build_count.fetch_add(1, Ordering::SeqCst);
                    // Hold the slot long enough for late waiters to arrive
                    // and find `building=true` — without this, fast machines
                    // could let each thread complete in turn and the
                    // single-flight semantics would never be exercised.
                    thread::sleep(Duration::from_millis(50));
                    Ok(empty_index("/tmp/perf08-cold"))
                })
            }));
        }
        for h in handles {
            h.join().expect("worker thread panicked").expect("ensure_file_index failed");
        }

        let actual = build_count.load(Ordering::SeqCst);
        assert_eq!(
            actual, 1,
            "PERF-08 single-flight: expected exactly 1 build invocation under 16-thread contention, got {}",
            actual
        );
        assert!(
            ctx.file_index.read().unwrap().is_some(),
            "file_index must be populated after the cold-start race"
        );
        assert!(
            !ctx.file_index_dirty.load(Ordering::Relaxed),
            "dirty flag must be cleared after a successful build"
        );
    }

    /// PERF-08 AC #2 — exactly one extra build per dirty signal.
    ///
    /// Sequence:
    /// 1. Cold-start race with 16 threads → 1 build (the cold one).
    /// 2. Watcher signals invalidation by setting `file_index_dirty=true`.
    /// 3. 16 fresh threads race again → exactly 1 *additional* build.
    ///
    /// Total build count must be 2, proving the gate correctly resets
    /// after each invalidation cycle (rejecting the `OnceCell` design
    /// which lacks reset semantics).
    #[test]
    fn test_ensure_file_index_single_flight_after_dirty_signal() {
        let ctx = Arc::new(HandlerContext::default());
        let build_count = Arc::new(AtomicU64::new(0));

        // Phase 1: cold-start race
        let barrier1 = Arc::new(Barrier::new(16));
        let mut handles = Vec::with_capacity(16);
        for _ in 0..16 {
            let ctx = ctx.clone();
            let build_count = build_count.clone();
            let barrier = barrier1.clone();
            handles.push(thread::spawn(move || {
                barrier.wait();
                ensure_file_index(&ctx, || {
                    build_count.fetch_add(1, Ordering::SeqCst);
                    thread::sleep(Duration::from_millis(30));
                    Ok(empty_index("/tmp/perf08-dirty-1"))
                })
            }));
        }
        for h in handles {
            h.join().unwrap().unwrap();
        }
        assert_eq!(build_count.load(Ordering::SeqCst), 1, "phase 1: cold build must run exactly once");

        // Phase 2: simulate watcher invalidation
        ctx.file_index_dirty.store(true, Ordering::Relaxed);

        // Phase 3: rebuild race
        let barrier2 = Arc::new(Barrier::new(16));
        let mut handles = Vec::with_capacity(16);
        for _ in 0..16 {
            let ctx = ctx.clone();
            let build_count = build_count.clone();
            let barrier = barrier2.clone();
            handles.push(thread::spawn(move || {
                barrier.wait();
                ensure_file_index(&ctx, || {
                    build_count.fetch_add(1, Ordering::SeqCst);
                    thread::sleep(Duration::from_millis(30));
                    Ok(empty_index("/tmp/perf08-dirty-2"))
                })
            }));
        }
        for h in handles {
            h.join().unwrap().unwrap();
        }
        assert_eq!(
            build_count.load(Ordering::SeqCst),
            2,
            "PERF-08 reset semantics: cold build (1) + one rebuild after dirty signal (1) = 2 total; \
             extra builds would mean the gate failed to suppress the second-wave race"
        );
    }

    /// PERF-08 AC #3 — panic recovery.
    ///
    /// If the first build closure panics, the RAII guard inside the gate
    /// must clear `building=false` and `notify_all` waiters so the next
    /// caller can take over the slot — otherwise the gate would deadlock
    /// permanently after any build failure that unwinds.
    ///
    /// We trigger a panic on the first call, catch it via
    /// `catch_unwind`, then verify a fresh call succeeds and the index
    /// is populated.
    #[test]
    fn test_ensure_file_index_recovers_after_builder_panic() {
        let ctx = Arc::new(HandlerContext::default());
        let attempt = Arc::new(Mutex::new(0u32));

        let attempt_clone = attempt.clone();
        let ctx_clone = ctx.clone();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ensure_file_index(&ctx_clone, || {
                *attempt_clone.lock().unwrap() += 1;
                panic!("PERF-08 simulated builder panic");
            })
        }));
        assert!(result.is_err(), "first call must propagate the panic");
        assert_eq!(*attempt.lock().unwrap(), 1, "panicking closure ran once");
        // Gate must be released even though build_fn unwound.
        assert!(
            !*ctx.file_index_build_gate.building.lock().unwrap(),
            "RAII guard must reset building=false after a panic — otherwise next caller deadlocks"
        );
        // Index is still missing, dirty is still effectively true.
        assert!(
            ctx.file_index.read().unwrap().is_none(),
            "panicking build must not have published an index"
        );

        // Second call must succeed (gate accepted a new builder).
        ensure_file_index(&ctx, || {
            *attempt.lock().unwrap() += 1;
            Ok(empty_index("/tmp/perf08-recovery"))
        })
        .expect("second call must succeed after panic recovery");
        assert_eq!(*attempt.lock().unwrap(), 2, "recovery build ran exactly once");
        assert!(
            ctx.file_index.read().unwrap().is_some(),
            "recovery call must populate the index"
        );
    }

    /// Defensive guard: when the index is already fresh
    /// (`file_index = Some`, `dirty = false`), `ensure_file_index`
    /// must return immediately without invoking `build_fn`. Without
    /// this fast-path the gate would defeat the whole purpose of the
    /// in-memory cache.
    #[test]
    fn test_ensure_file_index_skips_build_when_fresh() {
        let ctx = Arc::new(HandlerContext::default());
        // Pre-populate as if a previous build already ran.
        *ctx.file_index.write().unwrap() = Some(empty_index("/tmp/perf08-fresh"));
        ctx.file_index_dirty.store(false, Ordering::Relaxed);

        let build_count = Arc::new(AtomicU64::new(0));
        let bc = build_count.clone();
        ensure_file_index(&ctx, || {
            bc.fetch_add(1, Ordering::SeqCst);
            Ok(empty_index("/tmp/perf08-should-not-run"))
        })
        .expect("ensure_file_index must succeed");
        assert_eq!(
            build_count.load(Ordering::SeqCst),
            0,
            "build closure must NOT run when the index is fresh and not dirty"
        );
    }

    /// PERF-08 follow-up regression — mid-build invalidation must NOT be lost.
    ///
    /// Pre-fix the builder did `file_index_dirty.store(false)` *after*
    /// publishing the index. If a watcher set `dirty=true` *during* the
    /// in-flight build, that signal was unconditionally erased: a single
    /// AtomicBool slot, builder writes `false` last → the next caller
    /// observed `dirty=false, file_index=Some` and **skipped** the
    /// rebuild despite a stale snapshot. Post-fix the builder swaps
    /// `dirty=false` *before* running `build_fn`, so any signal arriving
    /// during the build is preserved as a fresh `true` and triggers one
    /// more rebuild on the next call.
    ///
    /// We exercise this by injecting `dirty=true` from inside the build
    /// closure (the simplest way to model "watcher signal arriving while
    /// the build is still running"). After the first call returns, dirty
    /// MUST be observable as `true` so the next caller rebuilds.
    #[test]
    fn test_ensure_file_index_preserves_mid_build_dirty_signal() {
        let ctx = Arc::new(HandlerContext::default());
        let build_count = Arc::new(AtomicU64::new(0));

        // First build: simulate a watcher signal landing mid-build.
        let bc = build_count.clone();
        let ctx2 = ctx.clone();
        ensure_file_index(&ctx, || {
            bc.fetch_add(1, Ordering::SeqCst);
            // Watcher signals invalidation *during* the build.
            ctx2.file_index_dirty.store(true, Ordering::Relaxed);
            thread::sleep(Duration::from_millis(10));
            Ok(empty_index("/tmp/perf08-mid-build-dirty"))
        })
        .unwrap();

        assert!(
            ctx.file_index_dirty.load(Ordering::Relaxed),
            "mid-build watcher signal MUST survive the builder's pre-build dirty clear — \
             pre-fix the unconditional `store(false)` *after* publish erased this signal, \
             leaving the cache stale until the next watcher event"
        );

        // Second call: dirty was preserved, so build_fn must run again.
        let bc = build_count.clone();
        ensure_file_index(&ctx, || {
            bc.fetch_add(1, Ordering::SeqCst);
            Ok(empty_index("/tmp/perf08-mid-build-dirty-2"))
        })
        .unwrap();
        assert_eq!(
            build_count.load(Ordering::SeqCst),
            2,
            "second call MUST rebuild because mid-build dirty signal was preserved"
        );
        assert!(
            !ctx.file_index_dirty.load(Ordering::Relaxed),
            "after the second build (no further mid-build signal) dirty must be back to false"
        );
    }

    /// PERF-08 follow-up regression — failed build restores dirty flag.
    ///
    /// The pre-build dirty swap means a failed build that returns
    /// `Err(...)` must put `dirty` back to its pre-build value,
    /// otherwise the next caller could see `dirty=false,
    /// file_index=None` and the distinction between 'never built' and
    /// 'built and stale' would collapse. The `DirtyRestoreGuard` RAII
    /// type guarantees restoration on `?` / panic / any non-success exit.
    #[test]
    fn test_ensure_file_index_restores_dirty_on_build_error() {
        let ctx = Arc::new(HandlerContext::default());
        // Cold start: dirty starts true via Default. Confirm this assumption
        // explicitly so the test fails loudly if the default ever changes.
        assert!(
            ctx.file_index_dirty.load(Ordering::Relaxed),
            "HandlerContext::default() must start with dirty=true"
        );

        let result = ensure_file_index(&ctx, || {
            Err::<crate::FileIndex, _>("PERF-08 simulated build failure".to_string())
        });
        assert!(result.is_err(), "build error must propagate");

        assert!(
            ctx.file_index_dirty.load(Ordering::Relaxed),
            "DirtyRestoreGuard must put dirty=true back after a failed build, otherwise \
             a subsequent caller could observe `dirty=false, file_index=None` and the \
             distinction between 'never built' and 'built and stale' would collapse"
        );
        assert!(
            ctx.file_index.read().unwrap().is_none(),
            "failed build must not have published any index"
        );
    }

}


// ─── name_similarity tests ─────────────────────────────────────────

#[test]
fn test_name_similarity_identical() {
    let score = name_similarity("handle_search", "handle_search");
    assert!((score - 1.0).abs() < 0.001, "Identical strings should have score 1.0, got {}", score);
}

#[test]
fn test_name_similarity_completely_different() {
    let score = name_similarity("abc", "xyz");
    assert!(score < 0.3, "Completely different strings should score low, got {}", score);
}

#[test]
fn test_name_similarity_partial_match() {
    let score = name_similarity("handle_xray_callers", "handle_xray_definitions");
    assert!(score > 0.5, "Partial match should score above 0.5, got {}", score);
    assert!(score < 1.0, "Partial match should not be 1.0, got {}", score);
}

#[test]
fn test_name_similarity_typo() {
    let score = name_similarity("userservice", "userservise");
    assert!(score > 0.8, "Typo should have high similarity, got {}", score);
}


// ─── resolve_dir_to_absolute tests ────────────────────────────────────────

#[test]
fn test_resolve_dir_to_absolute_absolute_path_passthrough() {
    // Create a real absolute temp dir so canonicalize works on Windows
    let tmp = tempfile::tempdir().unwrap();
    let abs_path = tmp.path().to_string_lossy().to_string();
    let result = resolve_dir_to_absolute(&abs_path, "/server/dir");
    // Absolute path should not be prefixed with server_dir
    assert!(!result.contains("server"), "Result '{}' should not contain server_dir", result);
    // Should contain the original path components
    let result_norm = result.replace('\\', "/").to_lowercase();
    let abs_norm = abs_path.replace('\\', "/").to_lowercase();
    assert!(result_norm.contains(&abs_norm.trim_start_matches("\\\\?\\").to_string())
        || result_norm == abs_norm,
        "Result '{}' should match input '{}'", result, abs_path);
}

#[test]
fn test_resolve_dir_to_absolute_relative_path_resolved() {
    // Create a real temp directory structure so canonicalize works
    let base = tempfile::tempdir().unwrap();
    let sub = base.path().join("subdir").join("nested");
    std::fs::create_dir_all(&sub).unwrap();

    let base_str = base.path().to_string_lossy().to_string();
    let result = resolve_dir_to_absolute("subdir/nested", &base_str);

    // Should be resolved to absolute path containing the base + subdir
    let result_norm = result.replace('\\', "/").to_lowercase();
    let base_norm = base_str.replace('\\', "/").to_lowercase();
    assert!(result_norm.contains(&base_norm.trim_end_matches('/').to_string()),
        "Result '{}' should contain server_dir '{}'", result, base_str);
    assert!(result_norm.contains("subdir/nested") || result_norm.contains("subdir\\nested"),
        "Result '{}' should contain 'subdir/nested'", result);
}

#[test]
fn test_resolve_dir_to_absolute_dot_path() {
    let result = resolve_dir_to_absolute(".", "/server/dir");
    assert_eq!(result, "/server/dir");
}

#[test]
fn test_resolve_dir_to_absolute_nonexistent_relative_fallback() {
    // When canonicalize fails (path doesn't exist), should still return resolved string
    let result = resolve_dir_to_absolute("nonexistent/path", "/server/dir");
    assert!(result.contains("server/dir"), "Should contain server_dir");
    assert!(result.contains("nonexistent/path"), "Should contain relative path");
}

#[test]
fn test_resolve_dir_to_absolute_windows_backslashes() {
    let result = resolve_dir_to_absolute("sub\\nested", "/server/dir");
    // Should normalize backslashes
    assert!(result.contains("sub") && result.contains("nested"));
}

// ─── validate_search_dir with relative paths ────────────────────────────────

#[test]
fn test_validate_search_dir_relative_subdir_resolved() {
    // Create a real directory structure
    let base = tempfile::tempdir().unwrap();
    let sub = base.path().join("src").join("models");
    std::fs::create_dir_all(&sub).unwrap();

    let base_str = base.path().to_string_lossy().to_string();
    let result = validate_search_dir("src/models", &base_str);

    assert!(result.is_ok(), "Relative subdir should be accepted, got: {:?}", result);
    // Should return Some(canonical_path) since it's a proper subdirectory
    assert!(result.unwrap().is_some(), "Should return Some(subdir_filter)");
}

#[test]
fn test_validate_search_dir_relative_nonexistent_accepted_as_subdir() {
    let base = tempfile::tempdir().unwrap();
    let base_str = base.path().to_string_lossy().to_string();

    // Non-existent relative path — resolves to base_str/nonexistent/dir
    // This is WITHIN server_dir, so it should be accepted (returns Ok(Some(...)))
    // The directory doesn't exist, but validate_search_dir only checks path prefix
    let result = validate_search_dir("nonexistent/dir", &base_str);
    assert!(result.is_ok(), "Relative path within server_dir should be accepted: {:?}", result);
    assert!(result.unwrap().is_some(), "Should return Some(subdir_filter)");
}

#[cfg(windows)]
#[test]
fn test_validate_search_dir_8dot3_filter_matches_indexed_path() {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    let long_dir = root.join("directory-with-a-long-name");
    std::fs::create_dir_all(&long_dir).unwrap();
    let indexed_file = long_dir.join("sample.rs");
    std::fs::write(&indexed_file, "fn sample() {}\n").unwrap();

    let wide: Vec<u16> = long_dir.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut buffer = vec![0u16; 1024];
    let length = unsafe {
        unsafe extern "system" {
            fn GetShortPathNameW(long: *const u16, short: *mut u16, capacity: u32) -> u32;
        }
        GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32)
    };
    if length == 0 || length as usize >= buffer.len() {
        return;
    }

    let short_dir = std::ffi::OsString::from_wide(&buffer[..length as usize]);
    let short_dir = crate::clean_path(&short_dir.to_string_lossy());
    let long_dir = crate::clean_path(&long_dir.to_string_lossy());
    if short_dir.eq_ignore_ascii_case(&long_dir) {
        return;
    }

    let root = crate::clean_path(&root.to_string_lossy());
    let filter = validate_search_dir(&short_dir, &root).unwrap().unwrap();
    assert!(!filter.starts_with("//?/"));
    assert!(is_under_dir(
        &crate::clean_path(&indexed_file.to_string_lossy()),
        &filter,
    ));
}

// ─────────────────────────────────────────────────────────────────────
// Symlink-aware regression test for `validate_search_dir`.
//
// Bug: validate_search_dir used to canonicalize the requested dir before
// comparing against server_dir. For a symlinked subdirectory like
// `<root>/personal -> D:\Personal`, canonicalize resolved `personal` to
// `D:\Personal`, which does NOT start with `<root>`, so the validator
// returned an error refusing the search request. After the fix, the helper
// uses logical-path comparison (matching what the indexer sees via
// `WalkBuilder::follow_links`) and accepts the request.
// ─────────────────────────────────────────────────────────────────────

#[test]
fn test_validate_search_dir_through_symlinked_subdir() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let external = tmp.path().join("external");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    std::fs::write(external.join("note.md"), "x").unwrap();

    // root/personal -> external (the docs/personal pattern)
    #[cfg(windows)]
    if !crate::try_test_dir_symlink(&external, root.join("personal")) {
        return;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&external, root.join("personal")).unwrap();

    let symlinked_subdir = root.join("personal").to_string_lossy().to_string();
    let root_str = root.to_string_lossy().to_string();

    let result = validate_search_dir(&symlinked_subdir, &root_str);
    assert!(
        result.is_ok(),
        "Symlinked subdir must be accepted (regression for `docs/personal` use case). \
         Got error: {:?}",
        result
    );
    let filter = result.unwrap();
    assert!(
        filter.is_some(),
        "Symlinked subdir should produce a Some(subdir_filter), not None."
    );
    // The returned filter must reflect the LOGICAL path (under root), not the
    // canonicalized symlink target — otherwise downstream filters would not
    // match indexed entries.
    let filter_str = filter.unwrap().to_lowercase().replace('\\', "/");
    let expected = symlinked_subdir.to_lowercase().replace('\\', "/");
    assert_eq!(
        filter_str.trim_end_matches('/'),
        expected.trim_end_matches('/'),
        "Returned subdir filter must be the logical path, not the symlink target."
    );
}



// ─────────────────────────────────────────────────────────────────────
// Phase 2 regression: `resolve_dir_to_absolute` must NEVER call canonicalize.
// Symlinked subdirectories (e.g. docs/personal -> D:\Personal\…) must
// resolve to the LOGICAL path under server_dir, not to the symlink target.
// Pre-fix the function called `std::fs::canonicalize`, returning the
// external target — which then mismatched indexed entries (recorded by
// `WalkBuilder::follow_links` as logical paths under server_dir) and
// downstream filters/validations silently produced wrong results.
// ─────────────────────────────────────────────────────────────────────
#[test]
fn test_resolve_dir_to_absolute_through_symlinked_subdir() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let external = tmp.path().join("external");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    std::fs::write(external.join("note.md"), "x").unwrap();

    // root/personal -> external (the docs/personal pattern)
    #[cfg(windows)]
    if !crate::try_test_dir_symlink(&external, root.join("personal")) {
        return;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&external, root.join("personal")).unwrap();

    let symlinked_subdir = root.join("personal").to_string_lossy().to_string();
    let root_str = root.to_string_lossy().to_string();
    let external_str = external.to_string_lossy().to_string();

    // Call as ABSOLUTE input — exercises the absolute-path branch which
    // previously canonicalized to the symlink target.
    let resolved_abs = resolve_dir_to_absolute(&symlinked_subdir, &root_str);

    let resolved_norm = resolved_abs.to_lowercase().replace('\\', "/");
    let expected_norm = symlinked_subdir.to_lowercase().replace('\\', "/");
    let external_norm = external_str.to_lowercase().replace('\\', "/");

    assert_eq!(
        resolved_norm.trim_end_matches('/'),
        expected_norm.trim_end_matches('/'),
        "resolve_dir_to_absolute MUST return the LOGICAL path under server_dir, \
         not the symlink target. Got '{}', expected '{}'.",
        resolved_abs, symlinked_subdir
    );
    assert!(
        !resolved_norm.contains(external_norm.trim_end_matches('/').trim_start_matches("/")),
        "Returned path must NOT contain the symlink target ('{}'). Got: '{}'",
        external_str, resolved_abs
    );

    // Call as RELATIVE input — exercises the relative-path branch which
    // previously canonicalized the joined path to the symlink target.
    let resolved_rel = resolve_dir_to_absolute("personal", &root_str);
    let rel_norm = resolved_rel.to_lowercase().replace('\\', "/");
    let expected_rel_norm = format!(
        "{}/personal",
        root_str.to_lowercase().replace('\\', "/").trim_end_matches('/')
    );
    assert_eq!(
        rel_norm.trim_end_matches('/'),
        expected_rel_norm.trim_end_matches('/'),
        "Relative input must be joined to server_dir as logical text — got '{}', expected '{}'.",
        resolved_rel, expected_rel_norm
    );
}

// ─── §4.2 read_string_array / read_kind_array (2026-04-25 migration) ────

#[test]
fn read_string_array_absent_returns_empty() {
    let args = json!({});
    assert_eq!(read_string_array(&args, "terms").unwrap(), Vec::<String>::new());
}

#[test]
fn read_string_array_null_returns_empty() {
    let args = json!({ "terms": null });
    assert_eq!(read_string_array(&args, "terms").unwrap(), Vec::<String>::new());
}

#[test]
fn read_string_array_happy_path() {
    let args = json!({ "terms": ["foo", "bar"] });
    assert_eq!(
        read_string_array(&args, "terms").unwrap(),
        vec!["foo".to_string(), "bar".to_string()]
    );
}

#[test]
fn read_string_array_skips_empty_preserves_inner_whitespace() {
    // Whitespace-only entries are skipped (treated as absent), but inner
    // leading/trailing whitespace inside non-empty entries is PRESERVED —
    // it is significant for regex patterns (e.g. `"^## "` differs
    // semantically from `"^##"`).
    let args = json!({ "terms": ["  foo  ", "", "   ", "bar"] });
    assert_eq!(
        read_string_array(&args, "terms").unwrap(),
        vec!["  foo  ".to_string(), "bar".to_string()]
    );
}

#[test]
fn read_string_array_preserves_literal_comma_in_entry() {
    // Core motivation for the migration: literal `,` inside an entry must
    // survive untouched (regex CSV patterns, log prefixes, etc.).
    let args = json!({ "terms": ["^[^,]+,[^,]+$"] });
    assert_eq!(
        read_string_array(&args, "terms").unwrap(),
        vec!["^[^,]+,[^,]+$".to_string()]
    );
}

#[test]
fn read_string_array_rejects_string_form_with_actionable_message() {
    let args = json!({ "terms": "a,b" });
    let err = read_string_array(&args, "terms").unwrap_err();
    assert!(err.contains("array of strings"), "err = {err}");
    assert!(err.contains("[\"a\",\"b\"]"), "err = {err}");
    assert!(err.contains("'terms'"), "err = {err}");
}

#[test]
fn read_string_array_rejects_number() {
    let args = json!({ "terms": 42 });
    let err = read_string_array(&args, "terms").unwrap_err();
    assert!(err.contains("array of strings"), "err = {err}");
    assert!(err.contains("number"), "err = {err}");
}

#[test]
fn read_string_array_rejects_non_string_element() {
    let args = json!({ "terms": ["foo", 7, "bar"] });
    let err = read_string_array(&args, "terms").unwrap_err();
    assert!(err.contains("element [1]"), "err = {err}");
    assert!(err.contains("number"), "err = {err}");
}

#[test]
fn read_kind_array_accepts_known_kinds() {
    let args = json!({ "kind": ["class", "interface", "enum"] });
    assert_eq!(
        read_kind_array(&args).unwrap(),
        vec!["class".to_string(), "interface".to_string(), "enum".to_string()]
    );
}

#[test]
fn read_kind_array_rejects_unknown_kind() {
    let args = json!({ "kind": ["class", "banana"] });
    let err = read_kind_array(&args).unwrap_err();
    assert!(err.contains("banana"), "err = {err}");
    assert!(err.contains("Valid values"), "err = {err}");
}

#[test]
fn read_kind_array_empty_when_absent() {
    let args = json!({});
    assert_eq!(read_kind_array(&args).unwrap(), Vec::<String>::new());
}

#[test]
fn read_kind_array_inherits_string_form_rejection() {
    let args = json!({ "kind": "class,interface" });
    let err = read_kind_array(&args).unwrap_err();
    assert!(err.contains("array of strings"), "err = {err}");
}

// ─── read_string / read_required_string / read_enum_string_* ───────────
//
// Coverage for the 2026-04-25 strict-typing migration of OPTIONAL and REQUIRED
// single-string MCP parameters. Symmetric to `read_string_array` above.
//
// What we pin:
//  * happy path  (string -> Some / String / default)
//  * absence    (None | Null -> Ok(None) for read_string,
//                              Err("Missing") for read_required_string,
//                              default for read_enum_string_with_default)
//  * empty / whitespace -> hard Err (NOT silently absent — see
//                                    `read_string` doc comment)
//  * wrong type (Array, Number, Bool, Object) -> Err naming the type
//  * enum non-member -> Err with `must be one of` + `'<key>'`
//
// The empty-string-is-Err contract is non-negotiable: it is the whole point of
// the migration (close the "silent filter dropped" failure mode). If a future
// caller adds back "empty == absent" coercion, these tests fail loudly.

#[test]
fn read_string_returns_none_when_missing() {
    let args = json!({});
    assert_eq!(read_string(&args, "class").unwrap(), None);
}

#[test]
fn read_string_returns_none_when_null() {
    let args = json!({ "class": null });
    assert_eq!(read_string(&args, "class").unwrap(), None);
}

#[test]
fn read_string_returns_value_when_string() {
    let args = json!({ "class": "UserService" });
    assert_eq!(read_string(&args, "class").unwrap(), Some("UserService".to_string()));
}

#[test]
fn read_string_preserves_internal_whitespace() {
    // Symmetric with `read_string_array` element-skip: only outer trim()
    // governs absent-vs-present; internal whitespace is significant.
    let args = json!({ "class": "  My Service  " });
    assert_eq!(read_string(&args, "class").unwrap(),
        Some("  My Service  ".to_string()));
}

#[test]
fn read_string_rejects_empty_string() {
    let args = json!({ "class": "" });
    let err = read_string(&args, "class").unwrap_err();
    assert!(err.contains("'class'"), "err = {err}");
    assert!(err.contains("non-empty"), "err = {err}");
    assert!(err.contains("2026-04-25"), "err = {err}");
}

#[test]
fn read_string_rejects_whitespace_only() {
    let args = json!({ "class": "   \t  " });
    let err = read_string(&args, "class").unwrap_err();
    assert!(err.contains("non-empty"), "err = {err}");
}

#[test]
fn read_string_rejects_array() {
    let args = json!({ "class": ["UserService"] });
    let err = read_string(&args, "class").unwrap_err();
    assert!(err.contains("'class'"), "err = {err}");
    assert!(err.contains("must be a string"), "err = {err}");
    assert!(err.contains("array"), "err = {err}");
    assert!(err.contains("2026-04-25"), "err = {err}");
}

#[test]
fn read_string_rejects_number() {
    let args = json!({ "class": 42 });
    let err = read_string(&args, "class").unwrap_err();
    assert!(err.contains("must be a string"), "err = {err}");
    assert!(err.contains("number"), "err = {err}");
}

#[test]
fn read_string_rejects_bool() {
    let args = json!({ "class": true });
    let err = read_string(&args, "class").unwrap_err();
    assert!(err.contains("boolean"), "err = {err}");
}

#[test]
fn read_string_rejects_object() {
    let args = json!({ "class": {"name": "X"} });
    let err = read_string(&args, "class").unwrap_err();
    assert!(err.contains("object"), "err = {err}");
}

#[test]
fn read_required_string_returns_value() {
    let args = json!({ "repo": "." });
    assert_eq!(read_required_string(&args, "repo").unwrap(), ".".to_string());
}

#[test]
fn read_required_string_missing_yields_clear_error() {
    let args = json!({});
    let err = read_required_string(&args, "repo").unwrap_err();
    assert!(err.contains("Missing required parameter"), "err = {err}");
    assert!(err.contains("'repo'"), "err = {err}");
}

#[test]
fn read_required_string_null_yields_clear_error() {
    let args = json!({ "repo": null });
    let err = read_required_string(&args, "repo").unwrap_err();
    assert!(err.contains("Missing required parameter"), "err = {err}");
}

#[test]
fn read_required_string_wrong_type_distinguishes_from_missing() {
    // The whole point of `read_required_string` over the legacy
    // `args.get(K).and_then(|v| v.as_str()).ok_or("Missing required")`:
    // wrong-type input must NOT show up as "missing".
    let args = json!({ "repo": ["."] });
    let err = read_required_string(&args, "repo").unwrap_err();
    assert!(!err.contains("Missing required"),
        "wrong-type input must NOT collapse to Missing: err = {err}");
    assert!(err.contains("must be a string"), "err = {err}");
    assert!(err.contains("array"), "err = {err}");
}

#[test]
fn read_required_string_rejects_empty() {
    let args = json!({ "repo": "" });
    let err = read_required_string(&args, "repo").unwrap_err();
    // Empty string is rejected by `read_string` first; either error shape
    // ("non-empty" or "Missing required") is acceptable as long as the key
    // is named and the call returns Err.
    assert!(err.contains("'repo'"), "err = {err}");
}

#[test]
fn read_enum_string_with_default_returns_default_when_absent() {
    let args = json!({});
    assert_eq!(
        read_enum_string_with_default(&args, "direction", &["up", "down"], "up").unwrap(),
        "up".to_string()
    );
}

#[test]
fn read_enum_string_with_default_accepts_member() {
    let args = json!({ "direction": "down" });
    assert_eq!(
        read_enum_string_with_default(&args, "direction", &["up", "down"], "up").unwrap(),
        "down".to_string()
    );
}

#[test]
fn read_enum_string_with_default_is_case_insensitive() {
    let args = json!({ "direction": "DOWN" });
    let v = read_enum_string_with_default(&args, "direction", &["up", "down"], "up").unwrap();
    // Returns the user-supplied casing; downstream callers .to_lowercase() if needed.
    assert_eq!(v, "DOWN".to_string());
}

#[test]
fn read_enum_string_with_default_rejects_non_member() {
    let args = json!({ "direction": "sideways" });
    let err = read_enum_string_with_default(&args, "direction", &["up", "down"], "up").unwrap_err();
    assert!(err.contains("'direction'"), "err = {err}");
    assert!(err.contains("must be one of"), "err = {err}");
}

#[test]
fn read_enum_string_with_default_rejects_wrong_type() {
    let args = json!({ "direction": ["up"] });
    let err = read_enum_string_with_default(&args, "direction", &["up", "down"], "up").unwrap_err();
    assert!(err.contains("must be a string"), "err = {err}");
}

#[test]
fn read_enum_string_opt_returns_none_when_absent() {
    let args = json!({});
    assert_eq!(
        read_enum_string_opt(&args, "sortBy", &["lines", "callCount"]).unwrap(),
        None
    );
}

#[test]
fn read_enum_string_opt_accepts_member() {
    let args = json!({ "sortBy": "lines" });
    assert_eq!(
        read_enum_string_opt(&args, "sortBy", &["lines", "callCount"]).unwrap(),
        Some("lines".to_string())
    );
}

#[test]
fn read_enum_string_opt_rejects_non_member() {
    let args = json!({ "sortBy": "chaos" });
    let err = read_enum_string_opt(&args, "sortBy", &["lines", "callCount"]).unwrap_err();
    assert!(err.contains("'sortBy'"), "err = {err}");
    assert!(err.contains("must be one of"), "err = {err}");
}

// ─── Drift-guards for the const-slice enum domains ────────────────────
//
// `direction`, `mode`, `sortBy` are not backed by Rust enums (they are bare
// strings inside the JSON request). The compile-time exhaustive-match guard
// used for `kind` (DefinitionKind <-> ALL_KINDS) is therefore not available.
// These runtime drift-guards pin the slice contents AND verify each entry
// flows through the matching downstream branch — if a developer adds a
// variant to ALL_X without wiring up the consumer, these fire.

mod drift_guards {
    use crate::mcp::handlers::callers::ALL_DIRECTIONS;
    use crate::mcp::handlers::definitions::ALL_SORT_FIELDS;
    use crate::mcp::handlers::grep::ALL_GREP_MODES;

    #[test]
    fn all_directions_pinned_to_up_down() {
        assert_eq!(ALL_DIRECTIONS, &["up", "down"],
            "ALL_DIRECTIONS drift: handler `direction` branches assume exactly up/down. \
             If you add a value, audit handle_xray_callers + handle_multi_method_callers.");
    }

    #[test]
    fn all_grep_modes_pinned_to_or_and() {
        assert_eq!(ALL_GREP_MODES, &["or", "and"],
            "ALL_GREP_MODES drift: handler `mode_and` consumer assumes binary or/and. \
             If you add a value, audit handle_xray_grep term-combining logic.");
    }

    #[test]
    fn all_sort_fields_validated_via_read_enum_string_opt() {
        // Drift-guard: every entry in ALL_SORT_FIELDS must round-trip cleanly
        // through `read_enum_string_opt` against the live `ALL_SORT_FIELDS`
        // constant, and a non-member string must produce the new
        // "must be one of [...]" error containing the full slice.
        //
        // NOTE: this guard validates the parser-level contract only — it does
        // NOT prove that every entry is wired into the downstream sort
        // function (`get_sort_value` in definitions.rs). Adding a new field
        // to `ALL_SORT_FIELDS` without a matching `get_sort_value` arm would
        // PASS this test but silently degrade the new field to a constant
        // sort key at runtime. Tracking item: see
        // `docs/user-stories/todo_2026-04-25_xray-edit-and-response-ux.md`
        // (out-of-band) and the broader sort-field coverage gap.
        use serde_json::json;
        // Drift-guard: exercise read_enum_string_opt with each field of
        // ALL_SORT_FIELDS so adding a value (or renaming one) without
        // updating the validator is caught at compile-time-of-tests.
        for &field in ALL_SORT_FIELDS {
            let args = json!({ "sortBy": field });
            let r = super::super::read_enum_string_opt(&args, "sortBy", ALL_SORT_FIELDS);
            assert!(r.is_ok(), "ALL_SORT_FIELDS entry {field:?} must parse OK");
            assert_eq!(r.unwrap(), Some(field.to_string()));
        }
        let args = json!({ "sortBy": "definitelyNotASortField" });
        let err = super::super::read_enum_string_opt(&args, "sortBy", ALL_SORT_FIELDS).unwrap_err();
        for &field in ALL_SORT_FIELDS {
            assert!(err.contains(field), "error must enumerate slice; missing {field:?}: {err}");
        }
    }
}


#[test]
fn test_response_provenance_added_only_to_index_backed_data_tools() {
    let ctx = make_ctx_with_branch(Some("feature/provenance"));
    let long_workspace_root = format!("C:/{}repo", "nested/".repeat(35));
    {
        let mut workspace = ctx.workspace.write().unwrap();
        workspace.dir = "repo-root".to_string();
        workspace.canonical_dir = long_workspace_root.clone();
        workspace.status = super::super::WorkspaceStatus::Resolved;
        workspace.generation = 7;
    }

    for tool in ["xray_grep", "xray_definitions", "xray_callers", "xray_fast"] {
        let result = ToolCallResult::success(json!({
            "resultStatus": {"status": "partial", "reasons": ["max_results"]},
            "summary": {"totalFiles": 1}
        }).to_string());
        let result = inject_response_guidance_with_args(
            result,
            tool,
            &ctx.server_ext,
            &ctx,
            None,
        );
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let source = &output["analysisContext"]["source"];
        assert_eq!(output["analysisContext"]["schemaVersion"], 1, "{tool}");
        assert!(
            serde_json::to_vec(&output["analysisContext"]).unwrap().len() <= 1_024,
            "{tool} analysisContext exceeds 1KB with a long workspace path: {}",
            output["analysisContext"]
        );
        assert_eq!(source["targetKind"], "local_worktree", "{tool}");
        assert_eq!(source["workspaceRoot"], long_workspace_root, "{tool}");
        assert_eq!(source["workspaceStatus"], "resolved", "{tool}");
        assert_eq!(source["workspaceBindingMode"], "pinned_cli", "{tool}");
        assert_eq!(source["workspaceBindingGeneration"], 7, "{tool}");
        assert_eq!(source["branch"]["name"], "feature/provenance", "{tool}");
        assert_eq!(source["branch"]["source"], "startup", "{tool}");
        assert_eq!(source["revisionEvidence"], "not_verified", "{tool}");
        assert_eq!(output["resultStatus"]["status"], "partial", "{tool}");
        assert_eq!(output["resultStatus"]["reasons"], json!(["max_results"]), "{tool}");
        for legacy_field in [
            "serverDir",
            "workspaceStatus",
            "workspaceSource",
            "workspaceGeneration",
        ] {
            assert!(
                output["summary"].get(legacy_field).is_none(),
                "{tool} retained legacy summary field {legacy_field}: {}",
                output["summary"]
            );
        }
    }

    for tool in ["xray_help", "xray_info", "xray_branch_status", "xray_git_history"] {
        let result = ToolCallResult::success(json!({"summary": {}}).to_string());
        let result = inject_response_guidance_with_args(
            result,
            tool,
            &ctx.server_ext,
            &ctx,
            None,
        );
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert!(output.get("analysisContext").is_none(), "{tool}: {output}");
    }
}

#[test]
fn test_response_provenance_added_to_plain_text_error_with_unknown_branch() {
    let ctx = make_ctx_with_branch(None);
    let result = inject_response_guidance_with_args(
        ToolCallResult::error("synthetic failure".to_string()),
        "xray_grep",
        &ctx.server_ext,
        &ctx,
        None,
    );
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["error"], "synthetic failure");
    let branch = &output["analysisContext"]["source"]["branch"];
    assert!(branch["name"].is_null());
    assert_eq!(branch["source"], "unknown");
    assert_eq!(
        output["analysisContext"]["source"]["revisionEvidence"],
        "not_verified"
    );
}

#[test]
fn test_response_provenance_survives_truncation() {
    let ctx = make_ctx_with_branch(Some("feature/provenance"));
    let files: Vec<Value> = (0..100)
        .map(|index| json!({
            "path": format!("src/file_{index}.rs"),
            "occurrences": 1,
            "lines": [index + 1],
            "lineContent": [{
                "startLine": index + 1,
                "matchIndices": [0],
                "lines": ["a deliberately long line used to force response truncation"]
            }]
        }))
        .collect();
    let result = ToolCallResult::success(json!({
        "files": files,
        "summary": {"totalFiles": 100, "totalOccurrences": 100}
    }).to_string());
    let result = inject_response_guidance_with_args(
        result,
        "xray_grep",
        &ctx.server_ext,
        &ctx,
        None,
    );
    let result = truncate_response_if_needed(result, 700);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["responseTruncated"], true);
    assert_eq!(output["analysisContext"]["schemaVersion"], 1);
    assert_eq!(
        output["analysisContext"]["source"]["revisionEvidence"],
        "not_verified"
    );
}

#[test]
fn test_response_provenance_uses_live_branch_cache() {
    let mut ctx = make_ctx_with_branch(Some("startup-branch"));
    ctx.live_branch_probe_enabled = true;
    let workspace = ctx.server_dir();
    ctx.current_branch_cache.write().unwrap().insert(
        workspace,
        (std::time::Instant::now(), Some("live-branch".to_string())),
    );

    let result = inject_response_guidance_with_args(
        ToolCallResult::success(json!({"summary": {}}).to_string()),
        "xray_grep",
        &ctx.server_ext,
        &ctx,
        None,
    );
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let branch = &output["analysisContext"]["source"]["branch"];
    assert_eq!(branch["name"], "live-branch");
    assert_eq!(branch["source"], "live_or_cached");
    assert_eq!(ctx.current_branch_cache.read().unwrap().len(), 1);
}

#[test]
fn test_response_provenance_reuses_branch_cache_without_refresh() {
    let mut ctx = make_ctx_with_branch(Some("startup-branch"));
    ctx.live_branch_probe_enabled = true;
    let workspace = ctx.server_dir();
    let cached_at = std::time::Instant::now();
    ctx.current_branch_cache.write().unwrap().insert(
        workspace,
        (cached_at, Some("cached-branch".to_string())),
    );
    for _ in 0..1_000 {
        let result = inject_response_guidance_with_args(
            ToolCallResult::success(json!({"summary": {}}).to_string()),
            "xray_grep",
            &ctx.server_ext,
            &ctx,
            None,
        );
        assert_eq!(
            serde_json::from_str::<Value>(&result.content[0].text).unwrap()
                ["analysisContext"]["source"]["branch"]["name"],
            "cached-branch"
        );
    }
    let cache = ctx.current_branch_cache.read().unwrap();
    assert_eq!(cache.len(), 1);
    assert_eq!(cache.values().next().unwrap().0, cached_at);
}

#[test]
fn test_response_provenance_unresolved_success_does_not_probe_live_branch() {
    let mut ctx = make_ctx_with_branch(Some("startup-branch"));
    ctx.live_branch_probe_enabled = true;
    ctx.workspace.write().unwrap().status = super::super::WorkspaceStatus::Unresolved;
    assert!(ctx.current_branch_cache.read().unwrap().is_empty());

    let result = inject_response_guidance_with_args(
        ToolCallResult::success(json!({"summary": {}}).to_string()),
        "xray_grep",
        &ctx.server_ext,
        &ctx,
        None,
    );
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(
        output["analysisContext"]["source"]["workspaceStatus"],
        "unresolved"
    );
    assert_eq!(
        output["analysisContext"]["source"]["branch"],
        json!({"name": "startup-branch", "source": "startup"})
    );
    assert!(ctx.current_branch_cache.read().unwrap().is_empty());
}


#[test]
fn test_response_provenance_cached_none_without_startup_is_unknown() {
    let mut ctx = make_ctx_with_branch(None);
    ctx.live_branch_probe_enabled = true;
    let workspace = ctx.server_dir();
    ctx.current_branch_cache.write().unwrap().insert(
        workspace,
        (std::time::Instant::now(), None),
    );

    let result = inject_response_guidance_with_args(
        ToolCallResult::success(json!({"summary": {}}).to_string()),
        "xray_grep",
        &ctx.server_ext,
        &ctx,
        None,
    );
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let branch = &output["analysisContext"]["source"]["branch"];
    assert!(branch["name"].is_null());
    assert_eq!(branch["source"], "unknown");
}

#[test]
fn test_response_provenance_error_does_not_probe_live_branch() {
    let mut ctx = make_ctx_with_branch(Some("startup-branch"));
    ctx.live_branch_probe_enabled = true;
    assert!(ctx.current_branch_cache.read().unwrap().is_empty());

    let result = inject_response_guidance_with_args(
        ToolCallResult::error("synthetic failure".to_string()),
        "xray_grep",
        &ctx.server_ext,
        &ctx,
        None,
    );
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let branch = &output["analysisContext"]["source"]["branch"];
    assert_eq!(branch["name"], "startup-branch");
    assert_eq!(branch["source"], "startup");
    assert!(ctx.current_branch_cache.read().unwrap().is_empty());
}

#[test]
fn test_trigram_runtime_snapshot_status_precedence() {
    let gate = TrigramRebuildGate::new();
    let index = std::sync::RwLock::new(crate::ContentIndex::default());

    assert_eq!(gate.snapshot(&index).status, TrigramReadiness::Ready);

    index.write().unwrap().trigram_dirty = true;
    assert_eq!(gate.snapshot(&index).status, TrigramReadiness::Dirty);

    *gate.building.lock().unwrap() = true;
    assert_eq!(gate.snapshot(&index).status, TrigramReadiness::Building);
}

#[test]
fn test_trigram_runtime_snapshot_tracks_transition_metadata() {
    let gate = TrigramRebuildGate::new();
    let index = std::sync::RwLock::new(crate::ContentIndex::default());

    let initial = gate.snapshot(&index);
    assert_eq!(initial.last_dirty_trigger, TrigramDirtyTrigger::Unknown);
    assert_eq!(initial.last_build_trigger, TrigramBuildTrigger::Unknown);
    assert_eq!(initial.last_build_ms, None);
    assert_eq!(initial.last_ready_at_ms, None);

    gate.mark_dirty(TrigramDirtyTrigger::Watcher);
    index.write().unwrap().trigram_dirty = true;
    let dirty = gate.snapshot(&index);
    assert_eq!(dirty.status, TrigramReadiness::Dirty);
    assert_eq!(dirty.last_dirty_trigger, TrigramDirtyTrigger::Watcher);

    gate.record_build_completed(TrigramBuildTrigger::Query, 12.5);
    index.write().unwrap().trigram_dirty = false;
    let ready = gate.snapshot(&index);
    assert_eq!(ready.status, TrigramReadiness::Ready);
    assert_eq!(ready.last_build_trigger, TrigramBuildTrigger::Query);
    assert_eq!(ready.last_build_ms, Some(12.5));
    assert!(ready.last_ready_at_ms.is_some_and(|timestamp| timestamp > 0));
}
