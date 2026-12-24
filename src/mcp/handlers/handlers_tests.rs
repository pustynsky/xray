//! Tests for MCP handlers -- core tests (tools, dispatch, context, readiness).
//! Grep/fast/find/git/misc tests are in separate handlers_tests_*.rs files.
//! C#-specific tests are in handlers_tests_csharp.rs.

#![allow(clippy::field_reassign_with_default)] // tests prefer mutate-after-default for readability

use super::*;
use super::handlers_test_utils::{make_ctx_with_defs, make_isolated_ctx};
use crate::Posting;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
#[test]
fn test_tool_definitions_count() {
    let tools = tool_definitions(&["cs".to_string()]);
    assert_eq!(tools.len(), TOOL_DEFINITION_COUNT);
}

#[test]
fn test_tool_definitions_names() {
    let tools = tool_definitions(&["cs".to_string()]);
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert!(names.contains(&"xray_grep"));
    assert!(names.contains(&"xray_fast"));
    assert!(names.contains(&"xray_info"));
    assert!(names.contains(&"xray_reindex"));
    assert!(names.contains(&"xray_reindex_definitions"));
    assert!(names.contains(&"xray_definitions"));
    assert!(names.contains(&"xray_callers"));
    assert!(names.contains(&"xray_edit"));
    assert!(names.contains(&"xray_help"));
}

#[test]
fn test_tool_definitions_have_schemas() {
    let tools = tool_definitions(&["cs".to_string()]);
    for tool in &tools {
        assert!(tool.input_schema.is_object(), "Tool {} should have an object schema", tool.name);
        assert_eq!(tool.input_schema["type"], "object");
    }
}

#[test]
fn test_all_tools_have_required_field() {
    let tools = tool_definitions(&["cs".to_string()]);
    for tool in &tools {
        assert!(
            tool.input_schema.get("required").is_some(),
            "Tool '{}' inputSchema is missing 'required' field. \
             MCP clients (e.g. MS-Roo-Code) expect 'required' to always be present, \
             even as an empty array. Without it, JSON.parse() fails with \
             'Unexpected end of JSON input' during auto-approve toggle.",
            tool.name
        );
        assert!(
            tool.input_schema["required"].is_array(),
            "Tool '{}' 'required' field must be an array, got: {}",
            tool.name,
            tool.input_schema["required"]
        );
    }
}

#[test]
fn test_xray_grep_required_fields() {
    let tools = tool_definitions(&["cs".to_string()]);
    let grep = tools.iter().find(|t| t.name == "xray_grep").unwrap();
    let required = grep.input_schema["required"].as_array().unwrap();
    assert_eq!(required.len(), 1);
    assert_eq!(required[0], "terms");
}


/// Compile-time guard: lists ALL HandlerContext fields explicitly.
/// If a new field is added to HandlerContext, this test will fail to compile,
/// reminding the developer to update `impl Default` and this guard.
#[test]
fn test_handler_context_field_count_guard() {
    let _guard = HandlerContext {
        index: Arc::new(RwLock::new(ContentIndex::default())),
        def_index: None,
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(".".to_string()))),
        server_ext: "cs".to_string(),
        metrics: false,
        index_base: PathBuf::from("."),
        max_response_bytes: 0,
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
        file_index_build_gate: Arc::new(crate::mcp::handlers::utils::FileIndexBuildGate::new()),
        trigram_build_gate: Arc::new(crate::mcp::handlers::utils::TrigramRebuildGate::new()),
        autosave_dirty: Arc::new(AtomicBool::new(false)),
        policy_reminder_mode: crate::mcp::handlers::utils::policy_reminder_mode(),
        policy_reminder_state: Arc::new(
            crate::mcp::handlers::utils::PolicyReminderState::new(),
        ),
        updates: crate::mcp::updates::Session::default(),
    };
    drop(_guard);
}

#[test]
fn test_handler_context_default_respect_git_exclude_false() {
    let ctx = HandlerContext::default();
    assert!(!ctx.respect_git_exclude,
        "HandlerContext::default() must set respect_git_exclude to false to match CLI/MCP defaults");
}

#[test]
fn test_handler_context_respect_git_exclude_settable() {
    // Ensures the field is publicly settable so serve.rs can initialize it
    // from ServeArgs.respect_git_exclude (guards against accidental private visibility).
    let mut ctx = HandlerContext::default();
    ctx.respect_git_exclude = true;
    assert!(ctx.respect_git_exclude);
}

/// Verify that Default creates correct values for test-critical fields.
#[test]
fn test_handler_context_default_values() {
    let ctx = HandlerContext::default();
    assert_eq!(ctx.server_dir(), ".");
    assert_eq!(ctx.server_ext, "cs");
    assert!(!ctx.metrics);
    assert_eq!(ctx.index_base, PathBuf::from("."));
    assert_eq!(ctx.max_response_bytes, crate::mcp::handlers::utils::DEFAULT_MAX_RESPONSE_BYTES);
    assert!(ctx.content_ready.load(std::sync::atomic::Ordering::Relaxed), "content_ready should default to true");
    assert!(ctx.def_ready.load(std::sync::atomic::Ordering::Relaxed), "def_ready should default to true");
    assert!(!ctx.git_cache_ready.load(std::sync::atomic::Ordering::Relaxed), "git_cache_ready should default to false");
    assert!(ctx.def_index.is_none());
    assert!(ctx.current_branch.is_none());
    assert!(ctx.def_extensions.is_empty(), "def_extensions should default to empty Vec");
    assert!(ctx.file_index.read().unwrap().is_none(), "file_index should default to None");
    assert!(ctx.file_index_dirty.load(std::sync::atomic::Ordering::Relaxed), "file_index_dirty should default to true");
}

fn make_empty_ctx() -> HandlerContext {
    HandlerContext::default()
}

#[test]
fn test_dispatch_unknown_tool() {
    let ctx = make_empty_ctx();
    let result = dispatch_tool(&ctx, "nonexistent_tool", &json!({}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("Unknown tool"));
}

#[test]
fn test_dispatch_grep_missing_terms() {
    let ctx = make_empty_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("must contain at least one entry"));
}

#[test]
fn test_dispatch_grep_empty_index() {
    let ctx = make_empty_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["HttpClient"]}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 0);
}

#[test]
fn test_dispatch_grep_unknown_arg_warning_in_summary() {
    // Default (no env): unknown args are surfaced as a warning in summary,
    // but the tool still runs successfully so existing scripts don't break.
    let _guard = STRICT_ARGS_ENV_LOCK.lock().unwrap();
    let _strict_env = EnvVarGuard::remove("XRAY_STRICT_ARGS");
    let ctx = make_empty_ctx();
    let result = dispatch_tool(
        &ctx,
        "xray_grep",
        &json!({"terms": ["HttpClient"], "isRegexp": true}),
    );
    assert!(!result.is_error, "default mode should not hard-fail on unknown arg");
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let summary = output["summary"].as_object().expect("summary present");
    let warning = summary
        .get("unknownArgsWarning")
        .and_then(|v| v.as_str())
        .expect("unknownArgsWarning should be set");
    assert!(warning.contains("'isRegexp'"), "warning should mention the bad key, got: {warning}");
    assert!(warning.contains("Use 'regex' instead"), "warning should suggest fix, got: {warning}");
}

#[test]
fn test_dispatch_grep_unknown_arg_strict_mode_hard_errors() {
    let _guard = STRICT_ARGS_ENV_LOCK.lock().unwrap();
    let _strict_env = EnvVarGuard::set("XRAY_STRICT_ARGS", "1");
    let ctx = make_empty_ctx();
    let result = dispatch_tool(
        &ctx,
        "xray_grep",
        &json!({"terms": ["HttpClient"], "includePattern": "src/**"}),
    );
    assert!(result.is_error, "strict mode should hard-error on unknown arg");
    let body: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(body["error"], "UNKNOWN_ARGS");
    let message = body["message"].as_str().unwrap();
    assert!(message.contains("Unknown args rejected (1)"));
    assert!(!message.contains("silently ignored"));
    let unknown = body["unknownArgs"].as_array().unwrap();
    assert_eq!(unknown.len(), 1);
    assert_eq!(unknown[0]["key"], "includePattern");
}

#[test]
fn test_dispatch_edit_failed_unknown_arg_is_not_reported_as_ignored() {
    let _guard = STRICT_ARGS_ENV_LOCK.lock().unwrap();
    let _strict_env = EnvVarGuard::remove("XRAY_STRICT_ARGS");
    let ctx = make_empty_ctx();
    let result = dispatch_tool(
        &ctx,
        "xray_edit",
        &json!({
            "path": "unused.txt",
            "dryRun": true,
            "expectedMatchCount": 1,
            "edits": [{
                "search": "old",
                "replace": "new",
                "expectedMatchCount": 1
            }]
        }),
    );

    assert!(result.is_error);
    let body: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let error = body["error"].as_str().expect("primary error");
    assert!(error.contains("Unknown parameter 'expectedMatchCount'"), "{error}");
    let summary = body["summary"].as_object().expect("summary");
    let warning = summary["unknownArgsWarning"].as_str().expect("warning");
    assert!(warning.contains("present in a failed request"), "{warning}");
    assert!(!warning.contains("silently ignored"), "{warning}");
    let unknown = summary["unknownArgs"].as_array().expect("unknownArgs");
    assert_eq!(unknown.len(), 1);
    assert_eq!(unknown[0]["key"], "expectedMatchCount");
    assert!(!unknown[0]["hint"].as_str().unwrap().is_empty());
}

use super::arg_validation::STRICT_ARGS_ENV_LOCK;
use super::tests_misc::EnvVarGuard;

#[test]
fn test_dispatch_grep_with_results() {
    let mut idx = HashMap::new();
    idx.insert("httpclient".to_string(), vec![Posting {
        file_id: 0,
        lines: vec![5, 12],
    }]);
    let index = ContentIndex {
        root: ".".to_string(),
        files: vec!["C:\\test\\Program.cs".to_string()],
        index: idx,
        total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50],
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(index)),
        ..Default::default()
    };
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["HttpClient"], "substring": false}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);
    assert_eq!(output["files"][0]["path"], "C:\\test\\Program.cs");
    assert_eq!(output["files"][0]["occurrences"], 2);
}

// --- xray_callers error tests (general) ---

#[test]
fn test_xray_callers_no_def_index() {
    let ctx = make_empty_ctx();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({"method": ["Foo"]}));
    assert!(result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["error"].as_str().unwrap().contains("Definition index not available"));
    assert_eq!(
        output["analysisContext"]["source"]["targetKind"],
        "local_worktree"
    );
}

// --- xray_reindex_definitions tests ---

#[test]
fn test_reindex_definitions_no_def_index() {
    let ctx = make_empty_ctx();
    let result = dispatch_tool(&ctx, "xray_reindex_definitions", &json!({}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("Definition index not available"));
}

#[test]
fn test_reindex_definitions_has_schema() {
    let tools = tool_definitions(&["cs".to_string()]);
    let tool = tools.iter().find(|t| t.name == "xray_reindex_definitions").unwrap();
    let props = tool.input_schema["properties"].as_object().unwrap();
    assert!(props.contains_key("dir"), "Should have dir parameter");
    assert!(props.contains_key("ext"), "Should have ext parameter");
}

#[test]
fn test_reindex_tools_tell_pinned_callers_to_omit_dir() {
    let tools = tool_definitions(&["cs".to_string()]);
    for name in ["xray_reindex", "xray_reindex_definitions"] {
        let tool = tools.iter().find(|t| t.name == name).unwrap();
        assert!(
            tool.description.contains("omit dir"),
            "{} description must tell callers to omit dir for current pinned workspace; got: {}",
            name,
            tool.description
        );
        let dir_description = tool.input_schema["properties"]["dir"]["description"]
            .as_str()
            .unwrap();
        assert!(
            dir_description.contains("Omit this when rebuilding the current pinned --dir workspace."),
            "{} dir schema must include pinned-workspace omit-dir guidance; got: {}",
            name,
            dir_description
        );
    }
}

// --- containsLine error test (general) ---

#[test]
fn test_contains_line_requires_file() {
    let ctx = make_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "containsLine": 391
    }));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("containsLine requires 'file' parameter"));
}

// --- xray_callers schema tests ---

#[test]
fn test_xray_callers_has_required_params() {
    let tools = tool_definitions(&["cs".to_string()]);
    let callers = tools.iter().find(|t| t.name == "xray_callers").unwrap();
    assert!(callers.input_schema["required"].as_array().unwrap().is_empty());
    let alternatives = callers.input_schema["anyOf"].as_array().unwrap();
    assert_eq!(alternatives.len(), 2);
    assert_eq!(alternatives[0]["required"][0], "method");
    assert_eq!(alternatives[1]["required"][0], "targets");
}

#[test]
fn test_xray_callers_has_limit_params() {
    let tools = tool_definitions(&["cs".to_string()]);
    let callers = tools.iter().find(|t| t.name == "xray_callers").unwrap();
    let props = callers.input_schema["properties"].as_object().unwrap();
    assert!(props.contains_key("maxCallersPerLevel"), "Should have maxCallersPerLevel");
    assert!(props.contains_key("maxTotalNodes"), "Should have maxTotalNodes");
}

#[test]
fn test_xray_definitions_has_contains_line() {
    let tools = tool_definitions(&["cs".to_string()]);
    let defs = tools.iter().find(|t| t.name == "xray_definitions").unwrap();
    let props = defs.input_schema["properties"].as_object().unwrap();
    assert!(props.contains_key("containsLine"), "Should have containsLine parameter");

    let attribute_description = props["attribute"]["description"].as_str().unwrap();
    assert!(
        attribute_description.contains("Omit this parameter when unset; empty strings are invalid"),
        "attribute schema should tell callers to omit unset optional strings; got: {attribute_description}"
    );

    let base_type_description = props["baseType"]["description"].as_str().unwrap();
    assert!(
        base_type_description.contains("Omit this parameter when unset; empty strings are invalid"),
        "baseType schema should tell callers to omit unset optional strings; got: {base_type_description}"
    );
    assert!(base_type_description.contains("exact outer base-type"), "{base_type_description}");
    assert!(!base_type_description.contains("substring"), "{base_type_description}");

    let contains_line_description = props["containsLine"]["description"].as_str().unwrap();
    assert!(
        contains_line_description.contains("minimum 1"),
        "containsLine schema should name the minimum line number; got: {contains_line_description}"
    );
    assert!(
        contains_line_description.contains("one resolved file path"),
        "containsLine schema should require a real file path; got: {contains_line_description}"
    );
    assert!(
        contains_line_description.contains("Definitions containing this line"),
        "containsLine schema should explain lookup mode; got: {contains_line_description}"
    );
    assert!(contains_line_description.contains("For index-backed definitions"));
    assert!(contains_line_description.contains("Ignores name"));
}

// --- maxResults=0 means unlimited tests ---

#[test]
fn test_xray_definitions_max_results_zero_means_unlimited() {
    let ctx = make_ctx_with_defs();
    // maxResults=0 should return ALL definitions, not cap at 100
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "maxResults": 0
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let total = output["summary"]["totalResults"].as_u64().unwrap();
    let returned = output["definitions"].as_array().unwrap().len() as u64;
    assert!(total > 0, "Should have definitions in test context");
    assert_eq!(returned, total, "maxResults=0 should return ALL definitions (unlimited), got {}/{}", returned, total);
}

#[test]
fn test_xray_definitions_max_results_one_caps_output() {
    let ctx = make_ctx_with_defs();
    // Use name filter to bypass autoSummary (which triggers when results > maxResults without name filter)
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "maxResults": 1,
        "name": ["Service"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let returned = output["definitions"].as_array().unwrap().len();
    assert_eq!(returned, 1, "maxResults=1 with name filter should return exactly 1 definition");
}

#[test]
fn test_xray_definitions_max_results_default_is_100() {
    let ctx = make_ctx_with_defs();
    // When maxResults is omitted, default should be 100
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let total = output["summary"]["totalResults"].as_u64().unwrap();
    let returned = output["definitions"].as_array().unwrap().len() as u64;
    // Our test context has fewer than 100 definitions, so returned == total
    assert_eq!(returned, total, "With default maxResults (100), should return all definitions when total < 100");
}
// ─── Async startup: index-building readiness tests ──────────────────

#[test]
fn test_dispatch_grep_while_content_index_building() {
    let ctx = HandlerContext {
        content_ready: Arc::new(AtomicBool::new(false)),
        ..make_empty_ctx()
    };
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["foo"]}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("being built"),
        "Expected 'being built' message, got: {}", result.content[0].text);
}

#[test]
fn test_dispatch_index_building_does_not_wait_for_locked_indexes() {
    for metrics in [false, true] {
        for (tool, def_ready, phase) in [
            ("xray_definitions", false, "definition"),
            ("xray_callers", false, "definition"),
            ("xray_callers", true, "content"),
            ("xray_grep", false, "content"),
            ("xray_info", false, ""),
        ] {
            let ctx = HandlerContext {
                metrics,
                content_ready: Arc::new(AtomicBool::new(false)),
                def_ready: Arc::new(AtomicBool::new(def_ready)),
                def_index: Some(Arc::new(RwLock::new(Default::default()))),
                ..make_empty_ctx()
            };
            let (sender, receiver) = std::sync::mpsc::channel();
            let result = std::thread::scope(|scope| {
                let content_guard = ctx.index.write().unwrap();
                let definition_guard = ctx.def_index.as_ref().unwrap().write().unwrap();
                let request = scope.spawn(|| {
                    sender.send(dispatch_tool(&ctx, tool, &json!({}))).unwrap();
                });
                let response = receiver.recv_timeout(std::time::Duration::from_secs(2));
                drop(definition_guard);
                drop(content_guard);
                request.join().unwrap();
                response.unwrap_or_else(|error| {
                    panic!("{tool} with metrics={metrics} waited for a building index: {error}")
                })
            });

            let body: Value = serde_json::from_str(&result.content[0].text).unwrap();
            if tool == "xray_info" {
                assert!(!result.is_error);
                assert_eq!(body["trigram"]["status"], "busy");
                let indexes = body["indexes"].as_array().unwrap();
                for index_type in ["content", "definition"] {
                    assert!(indexes.iter().any(|index| {
                        index["type"] == index_type && index["status"] == "building"
                    }));
                }
            } else {
                assert!(result.is_error);
                assert_eq!(body["error"], "INDEX_BUILDING");
                assert_eq!(body["phase"], phase);
                assert_eq!(body["filesIndexedSoFar"], 0);
                assert!(body["hint"].as_str().unwrap().contains("xray_info"));
            }
            if metrics {
                assert!(body["summary"]["totalTimeMs"].is_number());
                assert!(body["summary"].get("indexFiles").is_none());
                assert!(body["summary"].get("indexTokens").is_none());
            }
        }
    }
}

#[test]
fn test_dispatch_callers_without_definitions_while_content_building() {
    let ctx = HandlerContext {
        content_ready: Arc::new(AtomicBool::new(false)),
        def_index: None,
        ..make_empty_ctx()
    };
    let result = dispatch_tool(&ctx, "xray_callers", &json!({"method": ["Run"]}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("--definitions"), "{}", result.content[0].text);
}

#[test]
fn test_dispatch_definitions_while_def_index_building() {
    let ctx = HandlerContext {
        def_ready: Arc::new(AtomicBool::new(false)),
        def_index: Some(Arc::new(RwLock::new(crate::definitions::DefinitionIndex {
            root: ".".to_string(),
            created_at: 0,
            extensions: vec!["cs".to_string()],
            files: Vec::new(),
            definitions: Vec::new(),
            name_index: HashMap::new(),
            kind_index: HashMap::new(),
            attribute_index: HashMap::new(),
            base_type_index: HashMap::new(),
            file_index: HashMap::new(),
            path_to_id: HashMap::new(),
            method_calls: HashMap::new(),
            ..Default::default()
        }))),
        ..make_empty_ctx()
    };
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({"name": "Foo"}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("being built"),
        "Expected 'being built' message, got: {}", result.content[0].text);
}

#[test]
fn test_dispatch_callers_while_def_index_building() {
    let ctx = HandlerContext {
        def_ready: Arc::new(AtomicBool::new(false)),
        def_index: Some(Arc::new(RwLock::new(crate::definitions::DefinitionIndex {
            root: ".".to_string(),
            created_at: 0,
            extensions: vec!["cs".to_string()],
            files: Vec::new(),
            definitions: Vec::new(),
            name_index: HashMap::new(),
            kind_index: HashMap::new(),
            attribute_index: HashMap::new(),
            base_type_index: HashMap::new(),
            file_index: HashMap::new(),
            path_to_id: HashMap::new(),
            method_calls: HashMap::new(),
            ..Default::default()
        }))),
        ..make_empty_ctx()
    };
    let result = dispatch_tool(&ctx, "xray_callers", &json!({"method": ["Foo"]}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("being built"),
        "Expected 'being built' message, got: {}", result.content[0].text);
}

// ─── INDEX_BUILDING JSON envelope shape ─────────────────────────────
//
// Regression suite for 2026-05-05 fix: the gate previously emitted a plain-
// text error (`"Content index is currently being built ..."`) which forced
// LLM agents into blind-retry loops with arbitrary sleep durations. The
// envelope is now structured so callers can read `phase` and poll
// `xray_info` for the matching index entry. These tests lock the envelope
// shape so future refactors don't regress to plain text.

#[test]
fn test_dispatch_grep_index_building_returns_structured_envelope() {
    let ctx = HandlerContext {
        content_ready: Arc::new(AtomicBool::new(false)),
        ..make_empty_ctx()
    };
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["foo"]}));
    assert!(result.is_error, "gate must mark response as error");
    let body: Value = serde_json::from_str(&result.content[0].text)
        .expect("INDEX_BUILDING envelope must be valid JSON, got: ");
    assert_eq!(body["error"], json!("INDEX_BUILDING"),
        "error field must be the structured tag, got: {body}");
    assert_eq!(body["phase"], json!("content"),
        "phase must identify the readiness flag that triggered the gate");
    assert!(body["filesIndexedSoFar"].is_u64(),
        "filesIndexedSoFar must be a non-negative integer, got: {}", body["filesIndexedSoFar"]);
    let hint = body["hint"].as_str().expect("hint must be a string");
    assert!(hint.contains("xray_info"),
        "hint must direct the agent to xray_info polling, got: {hint}");
    let message = body["message"].as_str().expect("message must be a string");
    assert!(message.contains("Content"),
        "message must mention which index is building, got: {message}");
}

#[test]
fn test_dispatch_definitions_index_building_returns_structured_envelope() {
    let ctx = HandlerContext {
        def_ready: Arc::new(AtomicBool::new(false)),
        def_index: Some(Arc::new(RwLock::new(crate::definitions::DefinitionIndex {
            root: ".".to_string(),
            created_at: 0,
            extensions: vec!["cs".to_string()],
            files: Vec::new(),
            definitions: Vec::new(),
            name_index: HashMap::new(),
            kind_index: HashMap::new(),
            attribute_index: HashMap::new(),
            base_type_index: HashMap::new(),
            file_index: HashMap::new(),
            path_to_id: HashMap::new(),
            method_calls: HashMap::new(),
            ..Default::default()
        }))),
        ..make_empty_ctx()
    };
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({"name": "Foo"}));
    assert!(result.is_error);
    let body: Value = serde_json::from_str(&result.content[0].text)
        .expect("INDEX_BUILDING envelope must be valid JSON");
    assert_eq!(body["error"], json!("INDEX_BUILDING"));
    assert_eq!(body["phase"], json!("definition"),
        "definition-index gate must report phase='definition'");
    assert!(body["filesIndexedSoFar"].is_u64());
    let message = body["message"].as_str().unwrap();
    assert!(message.contains("Definition"),
        "message must mention which index is building, got: {message}");
}

#[test]
fn test_dispatch_callers_index_building_returns_structured_envelope() {
    let ctx = HandlerContext {
        def_ready: Arc::new(AtomicBool::new(false)),
        def_index: Some(Arc::new(RwLock::new(crate::definitions::DefinitionIndex {
            root: ".".to_string(),
            created_at: 0,
            extensions: vec!["cs".to_string()],
            files: Vec::new(),
            definitions: Vec::new(),
            name_index: HashMap::new(),
            kind_index: HashMap::new(),
            attribute_index: HashMap::new(),
            base_type_index: HashMap::new(),
            file_index: HashMap::new(),
            path_to_id: HashMap::new(),
            method_calls: HashMap::new(),
            ..Default::default()
        }))),
        ..make_empty_ctx()
    };
    let result = dispatch_tool(&ctx, "xray_callers", &json!({"method": ["Foo"]}));
    assert!(result.is_error);
    let body: Value = serde_json::from_str(&result.content[0].text)
        .expect("INDEX_BUILDING envelope must be valid JSON");
    assert_eq!(body["error"], json!("INDEX_BUILDING"));
    assert_eq!(body["phase"], json!("definition"),
        "xray_callers shares the definition-index gate, must report phase='definition'");
}

#[test]
fn test_dispatch_surfaces_unknown_arg_warning_in_summary() {
    // Regression for 2026-05-05: integration check that the dispatch
    // pipeline (dispatch_tool → dispatch_inner → finalize_response →
    // inject_warning) actually delivers `summary.unknownArgsWarning` for an
    // unknown arg in default (non-strict) mode. The alias-resolution
    // semantics for specific keys (e.g. `topN` → `top` for
    // xray_git_authors) are unit-tested directly in
    // `arg_validation.rs::tests`; this test only locks the pipeline-level
    // contract that the warning IS surfaced via the summary path. We use
    // `topN` against `xray_grep` (which has no `top` arg) so the alias
    // schema-guard short-circuits to the generic Jaro-Winkler hint and we
    // can assert without touching git infrastructure.
    let _guard = STRICT_ARGS_ENV_LOCK.lock().unwrap();
    let _strict_env = EnvVarGuard::remove("XRAY_STRICT_ARGS");
    let ctx = make_empty_ctx();
    let result = dispatch_tool(
        &ctx,
        "xray_grep",
        &json!({"terms": ["x"], "topN": 15}),
    );
    assert!(!result.is_error,
        "unknown arg should warn, not hard-fail in default mode");
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let warning = output["summary"]["unknownArgsWarning"]
        .as_str()
        .expect("unknownArgsWarning must be present in summary");
    assert!(warning.contains("'topN'"),
        "warning must name the offending key, got: {warning}");
}

#[test]
fn test_dispatch_reindex_not_blocked_when_content_not_ready() {
    // After the pre-fix (Stage 0), xray_reindex is NOT blocked by content_ready=false.
    // It should proceed to execute (not return "already building").
    // This is critical for the workspace switch flow where content_ready=false
    // but no background build is running.
    let (_tmp, ctx) = make_isolated_ctx();
    let ctx = HandlerContext {
        content_ready: Arc::new(AtomicBool::new(false)),
        ..ctx
    };
    let result = dispatch_tool(&ctx, "xray_reindex", &json!({}));
    // Should succeed (not error), even though content_ready is false
    assert!(!result.is_error,
        "xray_reindex should NOT be blocked by content_ready=false, got: {}", result.content[0].text);
}

#[test]
fn test_dispatch_reindex_blocked_when_content_building() {
    // content_building=true means another build is in progress — should block.
    let ctx = HandlerContext {
        content_building: Arc::new(AtomicBool::new(true)),
        ..make_empty_ctx()
    };
    let result = dispatch_tool(&ctx, "xray_reindex", &json!({}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("already being built"),
        "Expected 'already being built' message, got: {}", result.content[0].text);
}

#[test]
fn test_dispatch_reindex_definitions_blocked_when_def_building() {
    // def_building=true means another build is in progress — should block.
    let ctx = HandlerContext {
        def_index: Some(Arc::new(RwLock::new(crate::definitions::DefinitionIndex::default()))),
        def_building: Arc::new(AtomicBool::new(true)),
        ..make_empty_ctx()
    };
    let result = dispatch_tool(&ctx, "xray_reindex_definitions", &json!({}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("already being built"),
        "Expected 'already being built' message, got: {}", result.content[0].text);
}

#[test]
fn test_reindex_sets_content_ready_true_after_completion() {
    // Regression test: when content_ready=false (e.g., after roots/list reset),
    // xray_reindex must set it back to true after loading the index.
    // Without this, xray_grep stays permanently blocked with "building" error.
    let (_tmp, ctx) = make_isolated_ctx();
    let ctx = HandlerContext {
        content_ready: Arc::new(AtomicBool::new(false)),
        ..ctx
    };
    assert!(!ctx.content_ready.load(std::sync::atomic::Ordering::Acquire));
    let result = dispatch_tool(&ctx, "xray_reindex", &json!({}));
    assert!(!result.is_error, "xray_reindex should succeed, got: {}", result.content[0].text);
    assert!(ctx.content_ready.load(std::sync::atomic::Ordering::Acquire),
        "content_ready must be true after xray_reindex completes");
}

#[test]
fn test_dispatch_fast_while_content_index_building() {
    // xray_fast uses its own file-list index, NOT the content index.
    // It should work even when content index is still building.
    let (_tmp, ctx) = make_isolated_ctx();
    let ctx = HandlerContext {
        content_ready: Arc::new(AtomicBool::new(false)),
        ..ctx
    };
    let result = dispatch_tool(&ctx, "xray_fast", &json!({"pattern": ["foo"]}));
    assert!(!result.is_error,
        "xray_fast should not be blocked by content_ready=false, got: {}",
        result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(
        output["analysisContext"]["source"]["targetKind"],
        "local_worktree"
    );
}

#[test]
fn test_dispatch_help_works_while_index_building() {
    let ctx = HandlerContext {
        content_ready: Arc::new(AtomicBool::new(false)),
        def_ready: Arc::new(AtomicBool::new(false)),
        ..make_empty_ctx()
    };
    let result = dispatch_tool(&ctx, "xray_help", &json!({}));
    assert!(!result.is_error, "xray_help should work during index build");

    let result = dispatch_tool(&ctx, "xray_info", &json!({}));
    assert!(!result.is_error, "xray_info should work during index build");
}


// ── P0-1a regression: reindex building flags must reset after handler panic ─

#[test]
fn test_building_flag_guard_resets_flag_on_panic() {
    use std::sync::atomic::{AtomicBool, Ordering};

    // Mirrors the production pattern inside handle_xray_reindex /
    // handle_xray_reindex_definitions: a panic inside the guarded scope
    // (caught later by dispatch_request_with_panic_guard) must NOT leave
    // the build flag stuck at true. Without the RAII guard the second
    // reindex call would return ALREADY_BUILDING_MSG forever.
    let flag = AtomicBool::new(false);
    assert!(flag
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok());

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _g = super::BuildingFlagGuard::new(&flag);
        panic!("simulated handler panic inside reindex inner");
    }));
    assert!(result.is_err(), "panic should have been caught");
    assert!(!flag.load(Ordering::Acquire),
        "BuildingFlagGuard must reset flag on unwind so the next reindex isn't blocked");

    // Sanity: a fresh compare_exchange now succeeds.
    assert!(flag
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok(),
        "next reindex must observe flag=false and acquire the build slot");
}
