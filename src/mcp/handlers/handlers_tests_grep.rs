//! Tests for grep/substring/phrase/truncation -- extracted from handlers_tests.rs.

use super::*;
use super::grep::handle_xray_grep;
use super::handlers_test_utils::{cleanup_tmp, make_empty_ctx, HandlerContextBuilder};
use crate::index::build_trigram_index;
use crate::Posting;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
// --- Substring search handler integration tests ---

fn regex_queue_output(ctx: &HandlerContext, args: &Value) -> Value {
    let mut request = args.clone();
    if args.get("__testTokenRegexStrategy").is_some() {
        request["ext"] = json!(["cs"]);
    }
    let result = dispatch_tool(ctx, "xray_grep", &request);
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    if let Some(strategy) = args.get("__testTokenRegexStrategy") {
        let expected = if strategy == "scoped" { "scopedFileTokens" } else { "globalVocabulary" };
        assert_eq!(output["summary"]["regexExpansion"]["strategy"], expected);
    }
    output
}

fn regex_queue_paths(output: &Value) -> Vec<String> {
    let mut paths: Vec<_> = output["files"].as_array().unwrap().iter()
        .map(|file| file["path"].as_str().unwrap().to_string()).collect();
    paths.sort();
    paths
}

fn regex_queue_fixture(tokens: Vec<(&str, u32, Vec<u32>)>, files: Vec<&str>) -> HandlerContext {
    let ctx = make_substring_ctx(tokens, files);
    {
        let mut index = ctx.index.write().unwrap();
        index.rebuild_file_tokens();
        index.file_tokens_authoritative = true;
    }
    ctx
}

fn regex_queue_ctx() -> HandlerContext {
    regex_queue_fixture(
        vec![
            ("httpclient", 0, vec![1]), ("12345", 1, vec![1]),
            ("alpha", 2, vec![1]), ("beta", 3, vec![1]),
            ("alphabet", 4, vec![1]), ("prebeta", 5, vec![1]),
            ("\u{e4}pfel", 6, vec![1]), ("outside", 7, vec![1]),
        ],
        vec!["letters.cs", "digits.cs", "alpha.cs", "beta.cs", "alphabet.cs", "prebeta.cs", "unicode.cs", "outside.txt"],
    )
}

#[test]
fn regex_queue_470_nondigit_source() {
    for strategy in ["global", "scoped"] {
        let output = regex_queue_output(&regex_queue_ctx(), &json!({
            "terms": [r"\D+"], "regex": true, "__testTokenRegexStrategy": strategy
        }));
        assert_eq!(regex_queue_paths(&output),
            ["alpha.cs", "alphabet.cs", "beta.cs", "letters.cs", "prebeta.cs", "unicode.cs"]);
        assert_eq!(output["summary"]["termsSearched"], json!([r"\D+"]));
    }
}

#[test]
fn regex_queue_470_complementary_and_duplicate_sources() {
    let ctx = regex_queue_fixture(
        vec![("alpha", 0, vec![1]), ("12345", 1, vec![1]),
            ("alpha", 2, vec![1]), ("12345", 2, vec![2]), ("outside", 3, vec![1])],
        vec!["letters.cs", "digits.cs", "mixed.cs", "outside.txt"],
    );
    for strategy in ["global", "scoped"] {
        for (mode, expected) in [
            ("or", vec!["digits.cs", "letters.cs", "mixed.cs"]),
            ("and", vec!["mixed.cs"]),
        ] {
            let output = regex_queue_output(&ctx, &json!({
                "terms": [r"\d+", r"\D+", r"\D+"], "regex": true,
                "mode": mode, "__testTokenRegexStrategy": strategy
            }));
            assert_eq!(regex_queue_paths(&output), expected, "{mode}/{strategy}");
            assert_eq!(output["summary"]["termsSearched"], json!([r"\d+", r"\D+"]));
        }
    }
}

#[test]
fn regex_queue_470_syntax_and_controls() {
    let ctx = regex_queue_ctx();
    for strategy in ["global", "scoped"] {
        for (pattern, expected) in [
            (r"\d+", vec!["digits.cs"]),
            (r"\S+", vec!["alpha.cs", "alphabet.cs", "beta.cs", "digits.cs", "letters.cs", "prebeta.cs", "unicode.cs"]),
            (r"\s+", vec![]), (r"\W+", vec![]), (r"\\D", vec![]),
            ("HTTPCLIENT", vec!["letters.cs"]),
            (r"\P{Nd}+", vec!["alpha.cs", "alphabet.cs", "beta.cs", "letters.cs", "prebeta.cs", "unicode.cs"]),
            ("\u{c4}PFEL", vec!["unicode.cs"]),
            ("(?i)ALPHA", vec!["alpha.cs"]),
            ("(?-i)ALPHA", vec![]),
            ("(?-i:ALPHA)|beta", vec!["beta.cs"]),
            ("(?x)alpha # trailing comment", vec!["alpha.cs"]),
        ] {
            let output = regex_queue_output(&ctx, &json!({
                "terms": [pattern], "regex": true, "__testTokenRegexStrategy": strategy
            }));
            assert_eq!(regex_queue_paths(&output), expected, "{pattern}/{strategy}");
            assert_eq!(output["summary"]["termsSearched"], json!([pattern]));
        }
    }
    for args in [
        json!({"terms": ["HTTPCLIENT"], "substring": false}),
        json!({"terms": ["CLIENT"], "substring": true}),
    ] {
        assert_eq!(regex_queue_paths(&regex_queue_output(&ctx, &args)), ["letters.cs"]);
    }
    let sources = ["ALPHA", "alpha", "(?P<Upper>alpha)", "(?P<upper>alpha)", "alpha"];
    let output = regex_queue_output(&ctx, &json!({"terms": sources, "regex": true}));
    assert_eq!(regex_queue_paths(&output), ["alpha.cs"]);
    assert_eq!(output["summary"]["termsSearched"],
        json!(["ALPHA", "alpha", "(?P<Upper>alpha)", "(?P<upper>alpha)"]));
}

#[test]
fn regex_queue_473_whole_alternation() {
    for strategy in ["global", "scoped"] {
        for pattern in ["alpha|beta", "(?:alpha|beta)", "(alpha)|(beta)",
            "^alpha$|^beta$", "alpha|(?:beta|absent)", "alpha|beta|"] {
            let output = regex_queue_output(&regex_queue_ctx(), &json!({
                "terms": [pattern], "regex": true, "__testTokenRegexStrategy": strategy
            }));
            assert_eq!(regex_queue_paths(&output), ["alpha.cs", "beta.cs"], "{pattern}/{strategy}");
        }
    }
}

#[test]
fn regex_queue_invalid_source_before_empty_scope() {
    for pattern in ["[", "\\", r"\q", "foo)|(?:bar", "(?x)alpha) # trailing comment"] {
        for scope in [json!({}), json!({"file": ["absent.cs"]})] {
            let mut args = json!({"terms": [pattern], "regex": true});
            args.as_object_mut().unwrap().extend(scope.as_object().unwrap().clone());
            let result = dispatch_tool(&regex_queue_ctx(), "xray_grep", &args);
            assert!(result.is_error, "{pattern}: {}", result.content[0].text);
            assert!(result.content[0].text.contains(pattern), "{}", result.content[0].text);
        }
    }
}

#[test]
fn regex_queue_cursor_uses_original_request() {
    let ctx = regex_queue_ctx();
    let original = json!({"terms": [r"\D+"], "regex": true, "maxResults": 1});
    let first = regex_queue_output(&ctx, &original);
    let token = first["resultStatus"]["page"]["continuationToken"].as_str().unwrap();
    for terms in [json!([r"\d+"]), json!([r"\D+", r"\D+"]), json!(["(?:\\D+)"])] {
        let mut changed = original.clone();
        changed["terms"] = terms;
        changed["continuationToken"] = json!(token);
        assert!(dispatch_tool(&ctx, "xray_grep", &changed).is_error);
    }
    let mut all = regex_queue_paths(&first);
    let mut current = first;
    while let Some(token) = current["resultStatus"]["page"]["continuationToken"].as_str() {
        let mut next = original.clone();
        next["continuationToken"] = json!(token);
        current = regex_queue_output(&ctx, &next);
        all.extend(regex_queue_paths(&current));
    }
    all.sort();
    let unpaged = regex_queue_output(&ctx, &json!({"terms": [r"\D+"], "regex": true, "maxResults": 0}));
    assert_eq!(all, regex_queue_paths(&unpaged));
}

fn make_substring_ctx(tokens_to_files: Vec<(&str, u32, Vec<u32>)>, files: Vec<&str>) -> HandlerContext {
    let mut index_map: HashMap<String, Vec<Posting>> = HashMap::new();
    for (token, file_id, lines) in &tokens_to_files {
        index_map.entry(token.to_string()).or_default().push(Posting { file_id: *file_id, lines: lines.clone() });
    }
    let file_token_counts: Vec<u32> = {
        let mut counts = vec![0u32; files.len()];
        for (_, file_id, lines) in &tokens_to_files {
            if (*file_id as usize) < counts.len() { counts[*file_id as usize] += lines.len() as u32; }
        }
        counts
    };
    let total_tokens: u64 = file_token_counts.iter().map(|&c| c as u64).sum();
    let trigram = build_trigram_index(&index_map);
    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files.iter().map(|s| s.to_string()).collect(), index: index_map,
        total_tokens, extensions: vec!["cs".to_string()], file_token_counts,
        trigram, ..Default::default()
    };
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .build();
    *ctx.file_index.write().unwrap() = Some(crate::FileIndex {
        root: ".".to_string(),
        format_version: 0,
        created_at: 0,
        max_age_secs: 3600,
        entries: files.iter().map(|path| crate::FileEntry {
            path: path.to_string(),
            size: 0,
            modified: 0,
            is_dir: false,
        }).collect(),
        respect_git_exclude: false,
        hidden: false,
        no_ignore: false,
    });
    ctx.file_index_dirty.store(false, std::sync::atomic::Ordering::Relaxed);
    ctx
}

fn make_common_token_ctx(file_count: usize) -> HandlerContext {
    let paths: Vec<String> = (0..file_count)
        .map(|index| format!("C:\\src\\Module_{index:02}\\Service.cs"))
        .collect();
    let file_refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    let postings = (0..file_count)
        .map(|index| ("commontoken", index as u32, vec![10]))
        .collect();
    make_substring_ctx(postings, file_refs)
}

#[test] fn test_substring_xray_finds_partial_match() {
    let ctx = make_substring_ctx(vec![("databaseconnectionfactory", 0, vec![10])], vec!["C:\\test\\Activity.cs"]);
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["databaseconn"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);
}

#[test] fn test_substring_search_no_match() {
    let ctx = make_substring_ctx(vec![("httpclient", 0, vec![5])], vec!["C:\\test\\Program.cs"]);
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["xyznonexistent"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 0);
}

#[test] fn test_substring_search_full_token_match() {
    let ctx = make_substring_ctx(vec![("httpclient", 0, vec![5, 12])], vec!["C:\\test\\Program.cs"]);
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["httpclient"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);
}

#[test] fn test_substring_search_case_insensitive() {
    let ctx = make_substring_ctx(vec![("httpclient", 0, vec![5])], vec!["C:\\test\\Program.cs"]);
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["HttpCli"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);
}

#[test] fn test_substring_search_short_query_warning() {
    let ctx = make_substring_ctx(vec![("ab_something", 0, vec![1])], vec!["C:\\test\\File.cs"]);
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["ab"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["summary"]["warnings"].is_array(),
        "Expected 'warnings' array in summary, got: {}", output["summary"]);
}

#[test] fn test_substring_search_mutually_exclusive_with_regex() {
    let ctx = make_substring_ctx(vec![("httpclient", 0, vec![5])], vec!["C:\\test\\Program.cs"]);
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["http"], "substring": true, "regex": true}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("mutually exclusive"));
}

#[test] fn test_substring_search_mutually_exclusive_with_phrase() {
    let ctx = make_substring_ctx(vec![("httpclient", 0, vec![5])], vec!["C:\\test\\Program.cs"]);
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["http"], "substring": true, "phrase": true}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("mutually exclusive"));
}

#[test] fn test_substring_search_multi_term_or() {
    let ctx = make_substring_ctx(vec![("httpclient", 0, vec![5]), ("grpchandler", 1, vec![10])], vec!["C:\\test\\Http.cs", "C:\\test\\Grpc.cs"]);
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["httpcli","grpchan"], "substring": true, "mode": "or"}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 2);
}

#[test] fn test_substring_search_multi_term_and() {
    let ctx = make_substring_ctx(vec![("httpclient", 0, vec![5]), ("grpchandler", 0, vec![10]), ("grpchandler", 1, vec![20])], vec!["C:\\test\\Both.cs", "C:\\test\\GrpcOnly.cs"]);
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["httpcli","grpchan"], "substring": true, "mode": "and"}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);

    let count_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["httpcli","grpchan"], "substring": true, "mode": "and", "countOnly": true
    }));
    let count_output: Value = serde_json::from_str(&count_result.content[0].text).unwrap();
    assert_eq!(count_output["summary"]["totalFiles"], output["summary"]["totalFiles"]);
    assert_eq!(count_output["summary"]["totalOccurrences"], output["summary"]["totalOccurrences"]);
}

#[test] fn test_substring_and_mode_no_false_positive_from_multi_token_match() {
    let ctx = make_substring_ctx(
        vec![
            ("userservice", 0, vec![10]),
            ("servicehelper", 0, vec![20]),
            ("servicemanager", 0, vec![30]),
        ],
        vec!["C:\\test\\ServiceFile.cs"],
    );
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["service","handler"],
        "substring": true,
        "mode": "and"
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 0,
        "AND mode should require ALL terms to match, not count per-token. Got: {}", output);
}

#[test] fn test_substring_and_mode_correct_when_both_terms_match() {
    let ctx = make_substring_ctx(
        vec![
            ("userservice", 0, vec![10]),
            ("servicehelper", 0, vec![20]),
            ("requesthandler", 0, vec![30]),
        ],
        vec!["C:\\test\\ServiceFile.cs"],
    );
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["service","handler"],
        "substring": true,
        "mode": "and"
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1,
        "AND mode should pass when all terms match. Got: {}", output);
}

#[test] fn test_substring_search_count_only() {
    let mut ctx = make_substring_ctx(vec![("httpclient", 0, vec![5, 12]), ("httpservice", 0, vec![20]), ("httphandler", 1, vec![3])], vec!["C:\\test\\Client.cs", "C:\\test\\Handler.cs"]);
    let detailed_result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["http"], "substring": true}));
    let detailed_output: Value = serde_json::from_str(&detailed_result.content[0].text).unwrap();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["http"], "substring": true, "countOnly": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], detailed_output["summary"]["totalFiles"]);
    assert_eq!(output["summary"]["totalOccurrences"], detailed_output["summary"]["totalOccurrences"]);
    assert!(output.get("files").is_none());

    let scoped_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["http"], "substring": true, "countOnly": true, "file": ["Client.cs"]
    }));
    let scoped_output: Value = serde_json::from_str(&scoped_result.content[0].text).unwrap();
    assert_eq!(scoped_output["summary"]["totalFiles"], 1);
    assert_eq!(scoped_output["summary"]["totalOccurrences"], 3);

    ctx.metrics = true;
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["http"], "substring": true, "countOnly": true}));
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["matchedTokenCount"], 3);
    assert_eq!(output["summary"]["postingEntriesChecked"], 3);
}

#[test]
fn test_substring_search_trigram_dirty_triggers_rebuild() {
    let mut index_map: HashMap<String, Vec<Posting>> = HashMap::new();
    index_map.insert("httpclient".to_string(), vec![Posting { file_id: 0, lines: vec![5] }]);
    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec!["C:\\test\\Program.cs".to_string()], index: index_map,
        total_tokens: 1, extensions: vec!["cs".to_string()], file_token_counts: vec![1],
        trigram_dirty: true,
        ..Default::default()
    };
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_metrics(true)
        .build();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["httpcli"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);
    assert!(output["summary"]["queryMs"].is_number());
    assert!(output["summary"]["waitForTrigramMs"].is_number());
    assert!(output["summary"]["trigramBuildMs"].is_number());
    assert!(
        output["summary"]["queryMs"].as_f64().unwrap()
            >= output["summary"]["trigramBuildMs"].as_f64().unwrap(),
    );
    let idx = ctx.index.read().unwrap();
    assert!(!idx.trigram_dirty);
    assert!(!idx.trigram.tokens.is_empty());
    drop(idx);

    let trigram = ctx.trigram_build_gate.snapshot(&ctx.index);
    assert_eq!(trigram.last_build_trigger, super::utils::TrigramBuildTrigger::Query);
    assert!(trigram.last_build_ms.is_some());
    assert!(trigram.last_ready_at_ms.is_some());
}

#[test]
fn test_trigram_rebuild_skipped_when_file_filter_narrows_scope() {
    // When file= is set, trigram prefilter adds no value (scope is already
    // narrow). The fix skips ensure_trigram_index, so trigram_dirty stays
    // true — the rebuild is deferred to a future unscoped query.
    let mut index_map: HashMap<String, Vec<Posting>> = HashMap::new();
    index_map.insert("httpclient".to_string(), vec![Posting { file_id: 0, lines: vec![5] }]);
    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec!["C:\\test\\Program.cs".to_string()], index: index_map,
        total_tokens: 1, extensions: vec!["cs".to_string()], file_token_counts: vec![1],
        trigram_dirty: true,
        ..Default::default()
    };
    let index_base = tempfile::tempdir().unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_index_base(index_base.path().to_path_buf())
        .build();
    // lineRegex with file= filter — should NOT trigger trigram rebuild
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["httpclient"],
        "lineRegex": true,
        "file": ["Program.cs"],
    }));
    assert!(!result.is_error, "grep should succeed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["summary"].get("queryMs").is_none());
    assert!(output["summary"].get("waitForTrigramMs").is_none());
    assert!(output["summary"].get("trigramBuildMs").is_none());
    // trigram_dirty must still be true — rebuild was skipped
    assert!(ctx.index.read().unwrap().trigram_dirty,
        "trigram_dirty must remain true when file= narrows scope");
}

#[test]
fn test_trigram_rebuild_skipped_when_auto_phrase_switch_predictable() {
    // When ALL terms contain non-token chars (spaces, dots), substring
    // will return 0 and auto-switch to phrase. Trigram rebuild is wasted
    // because phrase doesn't use it. The fix skips ensure_trigram_index.
    let mut index_map: HashMap<String, Vec<Posting>> = HashMap::new();
    index_map.insert("namespace".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
    index_map.insert("contoso".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec!["C:\\test\\Program.cs".to_string()], index: index_map,
        total_tokens: 2, extensions: vec!["cs".to_string()], file_token_counts: vec![2],
        trigram_dirty: true,
        ..Default::default()
    };
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .build();
    // Term with dots → auto-switch to phrase is predictable
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["namespace Contoso.Test"],
    }));
    assert!(!result.is_error, "grep should succeed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["summary"].get("queryMs").is_none());
    assert!(output["summary"].get("waitForTrigramMs").is_none());
    assert!(output["summary"].get("trigramBuildMs").is_none());
    // trigram_dirty must still be true — rebuild was skipped
    assert!(ctx.index.read().unwrap().trigram_dirty,
        "trigram_dirty must remain true when auto-phrase switch is predictable");
    // Verify it actually ran as phrase mode
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["searchMode"], "phrase",
        "search must auto-switch to phrase mode");
}

#[test]
fn test_scoped_grep_finds_new_token_despite_stale_trigram() {
    // Regression test: after xray_edit adds a NEW token to the index and
    // sets trigram_dirty=true, a scoped grep (file=) must still find the
    // new token. Previously, the stale trigram prefilter could reject it.
    let mut index_map: HashMap<String, Vec<Posting>> = HashMap::new();
    index_map.insert("existingtoken".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
    // Simulate a token added by edit (in inverted index but NOT in trigram)
    index_map.insert("brandnewtoken".to_string(), vec![Posting { file_id: 0, lines: vec![5] }]);
    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec!["C:\\test\\Edited.cs".to_string()], index: index_map,
        total_tokens: 2, extensions: vec!["cs".to_string()], file_token_counts: vec![2],
        trigram_dirty: true, // simulates post-edit state
        // trigram is DEFAULT (empty) — simulates "stale" trigram
        ..Default::default()
    };
    let index_base = tempfile::tempdir().unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_index_base(index_base.path().to_path_buf())
        .build();

    // Scoped substring grep for the new token — must find it
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["brandnewtoken"],
        "file": ["Edited.cs"],
        "substring": true,
    }));
    assert!(!result.is_error, "grep should succeed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1,
        "scoped substring must find the new token despite stale trigram");

    // Scoped lineRegex grep — must also find it
    let result2 = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["brandnewtoken"],
        "lineRegex": true,
        "file": ["Edited.cs"],
    }));
    assert!(!result2.is_error);
    // lineRegex reads file from disk — file doesn't exist in test, so 0 results
    // is acceptable. The key assertion is that it didn't ERROR and trigram_dirty
    // stayed true (trigram rebuild was skipped).
    assert!(ctx.index.read().unwrap().trigram_dirty,
        "trigram_dirty must remain true — rebuild was skipped for narrow scope");
}

#[test]
fn test_narrow_substring_treats_inflight_trigram_rebuild_as_stale() {
    let ctx = make_substring_ctx(
        vec![("newneedle", 0, vec![1])],
        vec!["C:\\test\\Edited.cs"],
    );
    {
        let mut idx = ctx.index.write().unwrap();
        idx.trigram = Default::default();
        idx.trigram_dirty = false;
    }
    {
        let mut building = ctx.trigram_build_gate.building.lock().unwrap();
        *building = true;
    }

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["newneedle"],
        "file": ["Edited.cs"],
        "substring": true,
    }));

    {
        let mut building = ctx.trigram_build_gate.building.lock().unwrap();
        *building = false;
        ctx.trigram_build_gate.done.notify_all();
    }

    assert!(!result.is_error, "grep should succeed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);
}

fn selective_substring_fixture() -> (HandlerContext, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::clean_path(&tmp.path().canonicalize().unwrap().to_string_lossy());
    std::fs::create_dir(tmp.path().join("projects")).unwrap();
    std::fs::write(tmp.path().join("projects/A.csproj"), "BrandNewNeedle\n").unwrap();
    std::fs::write(tmp.path().join("projects/B.csproj"), "RunThing(17)\n").unwrap();
    let mut files = vec![format!("{root}/projects/A.csproj"), format!("{root}/projects/B.csproj")];
    files.extend((0..32).map(|id| format!("{root}/src/{id}.cs")));
    let mut ctx = make_substring_ctx(
        vec![("runthing", 1, vec![1]), ("17", 1, vec![1]), ("outsideneedle", 2, vec![1])],
        files.iter().map(String::as_str).collect(),
    );
    ctx.workspace = Arc::new(RwLock::new(WorkspaceBinding::pinned(root)));
    ctx.metrics = true;
    {
        let mut index = ctx.index.write().unwrap();
        index.extensions.push("csproj".to_string());
        index.index.insert("brandnewneedle".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
        index.file_token_counts[0] += 1;
        index.total_tokens += 1;
        index.trigram_dirty = true;
    }
    (ctx, tmp)
}

#[test]
fn trigram_race_parallel_queries_share_watcher_build() {
    let (ctx, _tmp) = trigram_race_fixture();
    let (started, entered) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    *ctx.trigram_build_gate.after_snapshot.lock().unwrap() = Some(Box::new(move || {
        started.send(()).unwrap();
        resume.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    }));
    watcher_save(&ctx, "UpdatedFromWatcher");
    entered.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    let barrier = std::sync::Barrier::new(5);
    std::thread::scope(|threads| {
        for _ in 0..4 {
            threads.spawn(|| {
                barrier.wait();
                let out = regex_queue_output(&ctx, &json!({"terms":["fromwatcher"], "substring":true}));
                assert_eq!(out["files"].as_array().unwrap().len(), 1);
            });
        }
        barrier.wait();
        release.send(()).unwrap();
    });
    wait_for_watcher_trigram(&ctx, 1);
}

#[test]
fn trigram_race_switch_cancels_pending_and_shutdown_joins() {
    let (ctx, _tmp) = trigram_race_fixture();
    watcher_save(&ctx, "OldWorkspace");
    let gate = &ctx.trigram_build_gate;
    gate.stop_worker(false);
    assert_eq!(gate.attempts.load(std::sync::atomic::Ordering::Relaxed), 0);
    let (started, entered) = std::sync::mpsc::channel();
    *gate.after_snapshot.lock().unwrap() = Some(Box::new(move || started.send(()).unwrap()));
    watcher_save(&ctx, "NewWorkspace");
    entered.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    crate::mcp::server::save_indexes_on_shutdown(&ctx);
    assert!(!gate.is_building());
    assert_eq!(Arc::strong_count(gate), 1);
    assert!(!ctx.index.read().unwrap().trigram_dirty);
}

#[test]
fn trigram_race_wide_query_uses_current_snapshot_after_discard() {
    for request in [
        json!({"terms":["duringbuild"], "substring":true}),
        json!({"terms":["^AddedDuringBuild$"], "lineRegex":true}),
    ] {
        let (ctx, _tmp) = trigram_race_fixture();
        let ctx = Arc::new(ctx);
        let writer = Arc::clone(&ctx);
        *ctx.trigram_build_gate.after_snapshot.lock().unwrap() = Some(Box::new(move || {
            watcher_save(&writer, "AddedDuringBuild");
        }));
        let out = regex_queue_output(&ctx, &request);
        assert_eq!(out["files"].as_array().unwrap().len(), 1, "{request}: {out}");
        let gate = &ctx.trigram_build_gate;
        assert_eq!(gate.attempts.load(std::sync::atomic::Ordering::Relaxed), 1);
        gate.stop_worker(true);
        assert!(ctx.index.read().unwrap().trigram_dirty);
        assert_eq!(Arc::strong_count(gate), 1);
    }
}

fn trigram_race_fixture() -> (HandlerContext, tempfile::TempDir) {
    let (mut ctx, tmp) = selective_substring_fixture();
    ctx.index_base = tmp.path().join("indexes");
    ctx.index.write().unwrap().format_version = code_xray::CONTENT_INDEX_VERSION;
    ctx.index.write().unwrap().root = crate::clean_path(&tmp.path().canonicalize().unwrap().to_string_lossy());
    (ctx, tmp)
}

fn watcher_save(ctx: &HandlerContext, token: &str) {
    let path = std::path::PathBuf::from(&ctx.index.read().unwrap().files[0]);
    std::fs::write(&path, token).unwrap();
    assert!(crate::mcp::watcher::process_batch(
        &ctx.index, &None, &mut [path].into_iter().collect(), &mut Default::default(),
        &ctx.trigram_build_gate,
    ));
}

#[test]
fn trigram_race_checkpoint_reloads_dirty() {
    let (ctx, _tmp) = trigram_race_fixture();
    let index = Arc::clone(&ctx.index);
    let base = ctx.index_base.clone();
    *ctx.trigram_build_gate.after_snapshot.lock().unwrap() = Some(Box::new(move || {
        crate::save_content_index(&index.read().unwrap(), &base).unwrap();
    }));
    super::grep::warm_trigram_index(&ctx.index, &ctx.trigram_build_gate);
    let idx = ctx.index.read().unwrap();
    let saved = crate::load_content_index(&idx.root, &idx.extensions.join(","), &ctx.index_base).unwrap();
    assert!(saved.trigram_dirty);
    drop(idx);
    *ctx.index.write().unwrap() = saved;
    let out = regex_queue_output(&ctx, &json!({"terms":["brandnewneedle"], "substring":true}));
    assert_eq!(out["files"].as_array().unwrap().len(), 1);
}

#[test]
fn trigram_race_replacement_rejects_old_tokens() {
    let (ctx, _tmp) = trigram_race_fixture();
    let index = Arc::clone(&ctx.index);
    *ctx.trigram_build_gate.after_snapshot.lock().unwrap() = Some(Box::new(move || {
        *index.write().unwrap() = ContentIndex::default();
    }));
    super::grep::warm_trigram_index(&ctx.index, &ctx.trigram_build_gate);
    assert!(ctx.index.read().unwrap().trigram.tokens.is_empty());
}

#[test]
fn trigram_race_panic_preserves_dirty_and_releases_gate() {
    let (ctx, _tmp) = trigram_race_fixture();
    *ctx.trigram_build_gate.after_snapshot.lock().unwrap() = Some(Box::new(|| panic!("injected")));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        super::grep::warm_trigram_index(&ctx.index, &ctx.trigram_build_gate);
    }));
    assert!(result.is_err());
    assert!(!ctx.trigram_build_gate.is_building());
    assert!(ctx.index.read().unwrap().trigram_dirty);
}

#[test]
fn trigram_race_update_yields_then_rebuilds_once() {
    let (ctx, _tmp) = trigram_race_fixture();
    let ctx = Arc::new(ctx);
    let writer = Arc::clone(&ctx);
    *ctx.trigram_build_gate.after_snapshot.lock().unwrap() = Some(Box::new(move || {
        watcher_save(&writer, "LateArrivalNeedle");
    }));
    super::grep::warm_trigram_index(&ctx.index, &ctx.trigram_build_gate);
    assert_eq!(ctx.trigram_build_gate.attempts.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert!(!ctx.trigram_build_gate.is_building());
    wait_for_watcher_trigram(&ctx, 2);
    let out = regex_queue_output(&ctx, &json!({"terms":["arrivalneedle"], "substring":true}));
    assert_eq!(out["files"].as_array().unwrap().len(), 1);
}

fn wait_for_watcher_trigram(ctx: &HandlerContext, attempts: usize) {
    let gate = &ctx.trigram_build_gate;
    let (busy, _) = gate.done.wait_timeout_while(gate.building.lock().unwrap(),
        std::time::Duration::from_secs(5), |busy| {
            *busy || gate.attempts.load(std::sync::atomic::Ordering::Relaxed) < attempts
        }).unwrap();
    assert!(!*busy);
    drop(busy);
    let state = gate.snapshot(&ctx.index);
    assert_eq!(state.status.as_str(), "ready");
    assert_eq!(state.last_build_trigger.as_str(), "watcher");
    assert_eq!(gate.attempts.load(std::sync::atomic::Ordering::Relaxed), attempts);
}

#[test]
fn trigram_race_burst_ready_without_query() {
    let (ctx, _tmp) = trigram_race_fixture();
    for n in 0..10 { watcher_save(&ctx, &format!("NewToken{n}")); }
    wait_for_watcher_trigram(&ctx, 1);
}


#[test]
fn test_selective_substring_scopes_skip_dirty_trigram_and_preserve_mixed_pages() {
    for scope in [json!({"ext": ["csproj"]}), json!({"dir": "projects"})] {
        let (ctx, _tmp) = selective_substring_fixture();
        let mut args = scope.clone();
        args["terms"] = json!(["needle", "RunThing("]);
        args["maxResults"] = json!(1);
        let first = regex_queue_output(&ctx, &args);
        assert_eq!(first["summary"]["searchMode"], "mixed-or");
        assert_eq!(first["summary"]["totalFiles"], 2);
        assert!(first["summary"].get("trigramBuildMs").is_none());
        args["continuationToken"] = first["resultStatus"]["page"]["continuationToken"].clone();
        assert!(args["continuationToken"].is_string());
        let next = regex_queue_output(&ctx, &args);
        assert_ne!(first["files"][0]["path"], next["files"][0]["path"]);
        assert!(next["resultStatus"]["page"]["continuationToken"].is_null());
        let mut count = scope;
        count["terms"] = args["terms"].clone();
        count["countOnly"] = json!(true);
        let counts = regex_queue_output(&ctx, &count);
        assert_eq!(counts["summary"]["totalFiles"], 2);
        assert_eq!(counts["summary"]["totalOccurrences"], 2);
        assert!(ctx.index.read().unwrap().trigram_dirty);

        super::grep::warm_trigram_index(&ctx.index, &ctx.trigram_build_gate);
        let warm_next = regex_queue_output(&ctx, &args);
        assert_eq!(next["files"], warm_next["files"]);
        args.as_object_mut().unwrap().remove("continuationToken");
        let warm_first = regex_queue_output(&ctx, &args);
        assert_eq!(first["files"], warm_first["files"]);
        assert_eq!(warm_first["summary"]["trigramBuildMs"], 0.0);
    }
}

#[test]
fn test_selective_substring_uses_current_tokens_during_trigram_build() {
    let (ctx, _tmp) = selective_substring_fixture();
    ctx.index.write().unwrap().trigram_dirty = false;
    *ctx.trigram_build_gate.building.lock().unwrap() = true;
    std::thread::scope(|scope| {
        let (send, receive) = std::sync::mpsc::channel();
        let ctx = &ctx;
        scope.spawn(move || {
            send.send(dispatch_tool(ctx, "xray_grep", &json!({
                "terms": ["newneedle"], "ext": ["csproj"]
            }))).unwrap();
        });
        let response = receive.recv_timeout(std::time::Duration::from_secs(5));
        *ctx.trigram_build_gate.building.lock().unwrap() = false;
        ctx.trigram_build_gate.done.notify_all();
        let response = response.expect("selective query must finish before the rebuild is released");
        assert!(!response.is_error, "{}", response.content[0].text);
        let output: Value = serde_json::from_str(&response.content[0].text).unwrap();
        assert_eq!(output["summary"]["totalFiles"], 1);
        assert!(output["summary"].get("trigramBuildMs").is_none());
    });
}

#[test]
fn test_wide_extension_scope_still_rebuilds_dirty_trigram() {
    let (ctx, _tmp) = selective_substring_fixture();
    let result = regex_queue_output(&ctx, &json!({"terms": ["needle"], "ext": ["cs", "csproj"]}));
    assert_eq!(result["summary"]["totalFiles"], 2);
    assert!(result["summary"]["trigramBuildMs"].is_number());
    assert!(!ctx.index.read().unwrap().trigram_dirty);
}

#[test]
fn test_wide_substring_waits_for_inflight_trigram_rebuild() {
    let mut ctx = make_substring_ctx(
        vec![("newneedle", 0, vec![1])],
        vec!["C:\\test\\Edited.cs"],
    );
    ctx.metrics = true;
    {
        let mut idx = ctx.index.write().unwrap();
        idx.trigram = Default::default();
        idx.trigram_dirty = false;
    }
    {
        let mut building = ctx.trigram_build_gate.building.lock().unwrap();
        *building = true;
    }

    let index = Arc::clone(&ctx.index);
    let gate = Arc::clone(&ctx.trigram_build_gate);
    let worker = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let trigram = {
            let idx = index.read().unwrap();
            build_trigram_index(&idx.index)
        };
        {
            let mut idx = index.write().unwrap();
            idx.trigram = trigram;
        }
        let mut building = gate.building.lock().unwrap();
        *building = false;
        gate.done.notify_all();
    });

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["newneedle"],
        "substring": true,
    }));
    worker.join().unwrap();

    assert!(!result.is_error, "grep should succeed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);
    assert!(output["summary"]["queryMs"].as_f64().unwrap() > 0.0);
    assert!(output["summary"]["waitForTrigramMs"].as_f64().unwrap() > 0.0);
    assert_eq!(output["summary"]["trigramBuildMs"], 0.0);
}

#[test]
fn test_xray_edit_keeps_small_trigram_updates_ready() {
    let temp_dir = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp_dir.path());
    let file_path = root.join("Edited.cs");
    std::fs::write(&file_path, "public class BeforeNeedle {}\n").unwrap();

    let file_path_string = file_path.to_string_lossy().to_string();
    let clean_file_path = clean_path(&file_path_string);
    let mut index_map: HashMap<String, Vec<Posting>> = HashMap::new();
    index_map.insert("beforeneedle".to_string(), vec![Posting { file_id: 0, lines: vec![1] }]);
    let trigram = build_trigram_index(&index_map);
    let mut path_to_id = HashMap::new();
    path_to_id.insert(crate::path_identity_key(&std::path::PathBuf::from(clean_file_path.clone())), 0);
    let content_index = ContentIndex {
        root: clean_path(&root.to_string_lossy()),
        files: vec![clean_file_path],
        index: index_map,
        total_tokens: 1,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![1],
        file_tokens: vec![vec!["beforeneedle".to_string()]],
        trigram,
        path_to_id: Some(path_to_id),
        ..Default::default()
    };
    let index_dir = tempfile::tempdir().unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_index_base(index_dir.path().to_path_buf())
        .with_content_index(content_index)
        .with_server_dir(root.to_string_lossy().to_string())
        .build();

    let result = dispatch_tool(&ctx, "xray_edit", &json!({
        "path": file_path_string,
        "edits": [{"search": "BeforeNeedle", "replace": "AfterNeedle"}],
    }));
    assert!(!result.is_error, "edit should succeed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["contentIndexUpdated"], true);

    for (term, expected) in [("afterneed", 1), ("beforeneed", 0)] {
        let out = regex_queue_output(&ctx, &json!({"terms":[term], "substring":true}));
        assert_eq!(out["files"].as_array().unwrap().len(), expected);
    }
    let out = regex_queue_output(&ctx, &json!({"terms":["AfterNeedle"], "lineRegex":true, "ext":["cs"]}));
    assert_eq!(out["files"].as_array().unwrap().len(), 1);
    let result = dispatch_tool(&ctx, "xray_edit", &json!({
        "path": file_path_string,
        "edits": [{"search": "AfterNeedle", "replace": "\nAfterNeedle AfterNeedle"}],
    }));
    assert!(!result.is_error);
    let out = regex_queue_output(&ctx, &json!({"terms":["afterneed"], "substring":true}));
    assert_eq!(out["files"][0]["lines"], json!([2]));
    assert!(!ctx.index.read().unwrap().trigram_dirty);
    assert_eq!(ctx.trigram_build_gate.attempts.load(std::sync::atomic::Ordering::Relaxed), 0);

    // Overflow still exercises the background edit worker, without an on-demand query.
    let bulk = (0..1100).map(|i| format!("newtoken{i}")).collect::<Vec<_>>().join(" ");
    let result = dispatch_tool(&ctx, "xray_edit", &json!({
        "path": file_path_string,
        "edits": [{"search": "AfterNeedle AfterNeedle", "replace": bulk}],
    }));
    assert!(!result.is_error);
    let gate = &ctx.trigram_build_gate;
    let (busy, timeout) = gate.done.wait_timeout_while(gate.building.lock().unwrap(),
        std::time::Duration::from_secs(5), |busy| {
            *busy || gate.attempts.load(std::sync::atomic::Ordering::Relaxed) == 0
        }).unwrap();
    assert!(!*busy && !timeout.timed_out());
    drop(busy);
    let trigram = gate.snapshot(&ctx.index);
    assert_eq!(trigram.last_dirty_trigger, super::utils::TrigramDirtyTrigger::Edit);
    assert_eq!(trigram.last_build_trigger, super::utils::TrigramBuildTrigger::Edit);
    assert!(trigram.last_build_ms.is_some());
}


// --- E2E tests ---

fn make_e2e_substring_ctx() -> (HandlerContext, std::path::PathBuf) {
    use std::io::Write;
    static E2E_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = E2E_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("search_e2e_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    { let mut f = std::fs::File::create(tmp_dir.join("Service.cs")).unwrap();
      writeln!(f, "using System;").unwrap(); writeln!(f, "namespace MyApp {{").unwrap();
      writeln!(f, "    public class DatabaseConnectionFactory {{").unwrap();
      writeln!(f, "        private HttpClientHandler _handler;").unwrap();
      writeln!(f, "        public void Execute() {{").unwrap();
      writeln!(f, "            var provider = new GrpcServiceProvider();").unwrap();
      writeln!(f, "            _handler.Send();").unwrap();
      writeln!(f, "        }}").unwrap(); writeln!(f, "    }}").unwrap(); writeln!(f, "}}").unwrap(); }
    { let mut f = std::fs::File::create(tmp_dir.join("Controller.cs")).unwrap();
      writeln!(f, "using System;").unwrap(); writeln!(f, "namespace MyApp {{").unwrap();
      writeln!(f, "    public class UserController {{").unwrap();
      writeln!(f, "        private readonly HttpClientHandler _client;").unwrap();
      writeln!(f, "        public async Task<IActionResult> GetAsync() {{").unwrap();
      writeln!(f, "            return Ok();").unwrap();
      writeln!(f, "        }}").unwrap(); writeln!(f, "    }}").unwrap(); writeln!(f, "}}").unwrap(); }
    { let mut f = std::fs::File::create(tmp_dir.join("Util.cs")).unwrap();
      writeln!(f, "public static class CacheManagerHelper {{").unwrap();
      writeln!(f, "    public static void ClearAll() {{ }}").unwrap();
      writeln!(f, "}}").unwrap(); }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .build();
    (ctx, tmp_dir)
}

#[test] fn e2e_substring_search_full_pipeline() {
    let (ctx, tmp_dir) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["databaseconn"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["summary"]["totalFiles"].as_u64().unwrap() >= 1);
    let matched = output["summary"]["matchedTokens"].as_array().unwrap();
    assert!(matched.iter().any(|t| t.as_str().unwrap() == "databaseconnectionfactory"));
    cleanup_tmp(&tmp_dir);
}

#[test] fn e2e_substring_search_with_show_lines() {
    let (ctx, tmp_dir) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["grpcservice"], "substring": true, "showLines": true, "contextLines": 1}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["summary"]["totalFiles"].as_u64().unwrap() >= 1);
    let files = output["files"].as_array().unwrap();
    assert!(!files.is_empty());
    assert!(files[0]["lineContent"].is_array());
    cleanup_tmp(&tmp_dir);
}

// Reproduction for the 2026-07-07 staleness report: substring `showLines`
// renders `lineContent` from posting line numbers captured at index time, but
// reads the file fresh from disk. When lines are inserted above a match after
// indexing (and before re-index), the stale posting points at an unrelated
// line, so the tool shows a line that does NOT contain the search term.
//
// TDD (red now / green after the Phase-1 verify-and-drop fix): the invariant
// asserted here — "no line lacking the search term may be shown in
// lineContent" — FAILS today because the inserted filler line is rendered.
// File size is irrelevant; staleness, not size, is the cause.
#[test] fn e2e_substring_show_lines_stale_index_shows_wrong_line() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("xray_stale_lc_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let file = tmp_dir.join("Switches.cs");

    // Index time: the unique needle token sits on line 2.
    { let mut f = std::fs::File::create(&file).unwrap();
      writeln!(f, "public class Alpha {{}}").unwrap();               // 1
      writeln!(f, "public class ZzNeedleUniqueToken {{}}").unwrap(); // 2  <- indexed here
      writeln!(f, "public class Beta {{}}").unwrap(); }              // 3

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .build();

    // User edit: insert 3 lines at the top WITHOUT reindexing. The needle now
    // lives on line 5, but the index posting still records line 2 (now filler).
    { let mut f = std::fs::File::create(&file).unwrap();
      writeln!(f, "// FillerOnlyMarker aaa").unwrap();               // 1
      writeln!(f, "// FillerOnlyMarker bbb").unwrap();               // 2  <- stale posting -> here
      writeln!(f, "// FillerOnlyMarker ccc").unwrap();               // 3
      writeln!(f, "public class Alpha {{}}").unwrap();               // 4
      writeln!(f, "public class ZzNeedleUniqueToken {{}}").unwrap(); // 5  (real match now)
      writeln!(f, "public class Beta {{}}").unwrap(); }              // 6

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["zzneedleuniquetoken"], "substring": true, "showLines": true,
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Counts are index-derived and remain correct: the file is still found.
    assert_eq!(output["summary"]["totalFiles"], 1,
        "stale index still contains the token, so the file must be found: {}", output);

    // Invariant the fix must enforce: no line lacking the search term may be
    // shown. Fails today because stale line 2 (a filler line) is rendered.
    let files = output["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let file0 = serde_json::to_string(&files[0]).unwrap();
    assert!(!file0.contains("FillerOnlyMarker"),
        "lineContent must NOT show a stale, non-matching line; got: {}", file0);

    // Staleness is surfaced honestly, not silently swallowed.
    assert!(files[0].get("staleLineNumbers").is_some(),
        "stale posting line must be flagged per-file: {}", files[0]);
    assert!(output["summary"]["warnings"].is_array(),
        "a staleness warning must be surfaced in summary: {}", output["summary"]);
    // The stale line number is removed from the machine-readable `lines` too, so
    // a consumer that reads `lines` (not lineContent) cannot act on it.
    assert!(files[0]["lines"].as_array().unwrap().is_empty(),
        "stale line number must be removed from `lines`: {}", files[0]);

    cleanup_tmp(&tmp_dir);
}

// Companion to the staleness reproduction: on a FRESH (unmutated) index the
// verify-and-drop pass must be a no-op — every real match line is kept and NO
// staleness signal is emitted. Guards against false-positive staleness.
#[test] fn e2e_substring_show_lines_fresh_index_no_false_staleness() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("xray_fresh_lc_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    { let mut f = std::fs::File::create(tmp_dir.join("Fresh.cs")).unwrap();
      writeln!(f, "public class Alpha {{}}").unwrap();
      writeln!(f, "public class ZzNeedleUniqueToken {{}}").unwrap();
      writeln!(f, "public class Beta {{}}").unwrap(); }
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .build();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["zzneedleuniquetoken"], "substring": true, "showLines": true,
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let files = output["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let file0 = serde_json::to_string(&files[0]).unwrap();
    assert!(file0.to_lowercase().contains("zzneedleuniquetoken"),
        "fresh index must show the real match line: {}", file0);
    assert!(files[0].get("staleLineNumbers").is_none(),
        "fresh index must NOT flag stale lines: {}", files[0]);
    assert!(output["summary"].get("warnings").is_none(),
        "fresh index must NOT emit a staleness warning: {}", output["summary"]);
    // The real match line survives verification in `lines`.
    assert!(files[0]["lines"].as_array().unwrap().iter().any(|l| l.as_u64() == Some(2)),
        "fresh index must keep the real match line in `lines`: {}", files[0]);
    cleanup_tmp(&tmp_dir);
}

// Same staleness guard for the exact-token search path (substring=false,
// build_grep_response): a posting line the file no longer corroborates must be
// dropped from lineContent and flagged.
#[test] fn e2e_token_show_lines_stale_index_drops_wrong_line() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("xray_stale_tok_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let file = tmp_dir.join("Switches.cs");
    { let mut f = std::fs::File::create(&file).unwrap();
      writeln!(f, "public class Alpha {{}}").unwrap();
      writeln!(f, "zzneedleuniquetoken").unwrap();                 // line 2 at index time
      writeln!(f, "public class Beta {{}}").unwrap(); }
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .build();
    { let mut f = std::fs::File::create(&file).unwrap();
      writeln!(f, "// FillerOnlyMarker aaa").unwrap();
      writeln!(f, "// FillerOnlyMarker bbb").unwrap();
      writeln!(f, "// FillerOnlyMarker ccc").unwrap();
      writeln!(f, "public class Alpha {{}}").unwrap();
      writeln!(f, "zzneedleuniquetoken").unwrap();                 // now line 5
      writeln!(f, "public class Beta {{}}").unwrap(); }
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["zzneedleuniquetoken"], "substring": false, "showLines": true,
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1, "token still indexed: {}", output);
    let files = output["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let file0 = serde_json::to_string(&files[0]).unwrap();
    assert!(!file0.contains("FillerOnlyMarker"),
        "token-path lineContent must NOT show a stale, non-matching line: {}", file0);
    assert!(files[0].get("staleLineNumbers").is_some(),
        "token-path stale line must be flagged: {}", files[0]);
    assert!(files[0]["lines"].as_array().unwrap().is_empty(),
        "token-path stale line number must be removed from `lines`: {}", files[0]);
    cleanup_tmp(&tmp_dir);
}

// Fix B (Symptom 1): phrase search on a stale index picks candidate lines from
// stale postings, then verifies against fresh content. When the phrase moved
// (lines inserted above), the stale candidate no longer matches → phrase is not
// found there. Instead of a silent not_found, staleness must be surfaced so the
// user knows to reindex rather than concluding the phrase is absent.
#[test] fn e2e_phrase_stale_index_recovers_moved_match() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("xray_stale_phrase_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let tmp_dir = crate::canonicalize_test_root(&tmp_dir);
    let file = tmp_dir.join("Switches.cs");
    { let mut f = std::fs::File::create(&file).unwrap();
      writeln!(f, "public class Alpha {{}}").unwrap();
      writeln!(f, "public class ZzNeedleUniqueToken {{}}").unwrap();  // line 2 at index time
      writeln!(f, "public class Beta {{}}").unwrap(); }
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .build();

    // Fresh index: phrase is found, and no staleness warning is emitted.
    let fresh = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["class ZzNeedleUniqueToken"], "phrase": true,
    }));
    assert!(!fresh.is_error, "phrase grep failed: {}", fresh.content[0].text);
    let fresh_out: Value = serde_json::from_str(&fresh.content[0].text).unwrap();
    assert_eq!(fresh_out["summary"]["totalFiles"], 1, "fresh phrase must match: {}", fresh_out);
    assert!(fresh_out["summary"].get("warnings").is_none(),
        "fresh phrase must NOT warn: {}", fresh_out["summary"]);

    // Insert 3 lines at the top WITHOUT reindexing → phrase moves to line 5, but
    // the stale index still points phrase candidates at line 2 (now filler).
    { let mut f = std::fs::File::create(&file).unwrap();
      writeln!(f, "// FillerOnlyMarker aaa").unwrap();
      writeln!(f, "// FillerOnlyMarker bbb").unwrap();
      writeln!(f, "// FillerOnlyMarker ccc").unwrap();
      writeln!(f, "public class Alpha {{}}").unwrap();
      writeln!(f, "public class ZzNeedleUniqueToken {{}}").unwrap();  // now line 5
      writeln!(f, "public class Beta {{}}").unwrap(); }

    let stale = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["class ZzNeedleUniqueToken"], "phrase": true, "showLines": true,
    }));
    assert!(!stale.is_error, "phrase grep failed: {}", stale.content[0].text);
    let stale_out: Value = serde_json::from_str(&stale.content[0].text).unwrap();
    assert_eq!(stale_out["summary"]["totalFiles"], 1,
        "fresh-file fallback must recover the moved phrase: {}", stale_out);
    assert_eq!(stale_out["resultStatus"]["status"], "partial");
    assert_eq!(stale_out["resultStatus"]["totalKnown"], false);
    assert!(stale_out["resultStatus"]["reasons"].as_array().unwrap()
        .iter().any(|reason| reason == "stale_index"));

    let files = stale_out["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["lines"], json!([5]));
    assert!(files[0]["lineContent"].to_string().contains("ZzNeedleUniqueToken"));
    assert!(stale_out["summary"]["warnings"].is_array());
    let detail = &stale_out["summary"]["phraseDetail"];
    assert_eq!(detail["staleCandidateFiles"], 1);
    assert_eq!(detail["recoveredStaleFiles"], 1);
    assert_eq!(detail["unresolvedStaleFiles"], 0);

    cleanup_tmp(&tmp_dir);
}

#[test] fn e2e_reindex_rebuilds_trigram() {
    use std::io::Write;
    let (ctx, tmp_dir) = make_e2e_substring_ctx();
    let r1 = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["cachemanager"], "substring": true}));
    let o1: Value = serde_json::from_str(&r1.content[0].text).unwrap();
    assert!(o1["summary"]["totalFiles"].as_u64().unwrap() >= 1);
    std::fs::remove_file(tmp_dir.join("Util.cs")).unwrap();
    { let mut f = std::fs::File::create(tmp_dir.join("NewFile.cs")).unwrap(); writeln!(f, "public class DatabaseConnectionPoolManager {{}}").unwrap(); }
    let _ = dispatch_tool(&ctx, "xray_reindex", &json!({}));
    let r2 = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["cachemanager"], "substring": true}));
    let o2: Value = serde_json::from_str(&r2.content[0].text).unwrap();
    assert_eq!(o2["summary"]["totalFiles"], 0);
    let r3 = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["connectionpool"], "substring": true}));
    let o3: Value = serde_json::from_str(&r3.content[0].text).unwrap();
    assert!(o3["summary"]["totalFiles"].as_u64().unwrap() >= 1);
    cleanup_tmp(&tmp_dir);
}

#[test] fn e2e_watcher_trigram_dirty_lazy_rebuild() {
    use std::io::Write;
    let (ctx, tmp_dir) = make_e2e_substring_ctx();
    { let mut idx = ctx.index.write().unwrap();
      let new_file_id = idx.files.len() as u32;
      let new_path = tmp_dir.join("Dynamic.cs");
      { let mut f = std::fs::File::create(&new_path).unwrap(); writeln!(f, "public class AsyncBlobStorageProcessor {{}}").unwrap(); }
      idx.files.push(clean_path(&new_path.to_string_lossy()));
      idx.file_token_counts.push(1);
      idx.index.entry("asyncblobstorageprocessor".to_string()).or_default().push(Posting { file_id: new_file_id, lines: vec![1] });
      idx.total_tokens += 1;
      idx.trigram_dirty = true;
    }
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["blobstorage"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["summary"]["totalFiles"].as_u64().unwrap() >= 1);
    assert!(!ctx.index.read().unwrap().trigram_dirty);
    cleanup_tmp(&tmp_dir);
}

/// Regression: server startup must clear `trigram_dirty` BEFORE the first
/// wide `xray_grep`, so the first user query does not pay the rebuild +
/// transient peak-RSS spike (~+800 MB on Shared, 2026-05-02 cold-start log).
/// Mirrors the watcher-driven dirty-rebuild path but exercises the
/// `warm_trigram_index` entry point that `cmd_serve` calls on cache load.
#[test] fn warm_trigram_index_clears_dirty_on_startup() {
    use std::io::Write;
    let (ctx, tmp_dir) = make_e2e_substring_ctx();
    {
        let mut idx = ctx.index.write().unwrap();
        let new_file_id = idx.files.len() as u32;
        let new_path = tmp_dir.join("WarmupRegression.cs");
        {
            let mut f = std::fs::File::create(&new_path).unwrap();
            writeln!(f, "public class WarmupRegressionMarkerToken {{}}").unwrap();
        }
        idx.files.push(clean_path(&new_path.to_string_lossy()));
        idx.file_token_counts.push(1);
        idx.index
            .entry("warmupregressionmarkertoken".to_string())
            .or_default()
            .push(Posting { file_id: new_file_id, lines: vec![1] });
        idx.total_tokens += 1;
        idx.trigram_dirty = true;
    }

    let (trigrams, tokens) =
        crate::mcp::handlers::warm_trigram_index(&ctx.index, &ctx.trigram_build_gate);

    let idx = ctx.index.read().unwrap();
    assert!(!idx.trigram_dirty, "warm_trigram_index must clear trigram_dirty when set on entry");
    assert!(
        idx.trigram.tokens.iter().any(|t| t == "warmupregressionmarkertoken"),
        "warm_trigram_index must rebuild the trigram with the new token",
    );
    assert!(trigrams > 0, "warm_trigram_index must report touched trigram count");
    assert!(tokens > 0, "warm_trigram_index must report touched token count");
    cleanup_tmp(&tmp_dir);
}

/// `warm_trigram_index` MUST be a no-op when the trigram is already clean
/// — the cheap page-in path must remain cheap. We don't have a direct
/// counter for "rebuild ran", so we observe through stable trigram state:
/// a rebuild would replace `trigram` with a fresh structure, so the token
/// list and trigram-map length must match the snapshot taken before warm-up.
#[test] fn warm_trigram_index_skips_rebuild_when_clean() {
    let (ctx, tmp_dir) = make_e2e_substring_ctx();
    let (tokens_before, trigrams_before) = {
        let idx = ctx.index.read().unwrap();
        assert!(!idx.trigram_dirty, "precondition: fresh test ctx is trigram-clean");
        (idx.trigram.tokens.clone(), idx.trigram.trigram_map.len())
    };

    let _ = crate::mcp::handlers::warm_trigram_index(&ctx.index, &ctx.trigram_build_gate);

    let idx = ctx.index.read().unwrap();
    assert!(!idx.trigram_dirty, "clean trigram must stay clean");
    assert_eq!(idx.trigram.tokens, tokens_before, "clean-path warm-up must not mutate trigram tokens");
    assert_eq!(idx.trigram.trigram_map.len(), trigrams_before, "clean-path warm-up must not mutate trigram map length");
    cleanup_tmp(&tmp_dir);
}

#[test]
fn start_warm_trigram_index_preserves_dirty_until_publication() {
    use std::io::Write;
    use std::time::Duration;
    let (ctx, tmp_dir) = make_e2e_substring_ctx();
    {
        let mut idx = ctx.index.write().unwrap();
        let new_file_id = idx.files.len() as u32;
        let new_path = tmp_dir.join("StartWarmupRegression.cs");
        {
            let mut f = std::fs::File::create(&new_path).unwrap();
            writeln!(f, "public class StartWarmupRegressionMarkerToken {{}}").unwrap();
        }
        idx.files.push(clean_path(&new_path.to_string_lossy()));
        idx.file_token_counts.push(1);
        idx.index
            .entry("startwarmupregressionmarkertoken".to_string())
            .or_default()
            .push(Posting { file_id: new_file_id, lines: vec![1] });
        idx.total_tokens += 1;
        idx.trigram_dirty = true;
    }

    let (entered, snapshot) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    *ctx.trigram_build_gate.after_snapshot.lock().unwrap() = Some(Box::new(move || {
        entered.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(5)).unwrap();
    }));
    crate::mcp::handlers::start_warm_trigram_index(&ctx.index, &ctx.trigram_build_gate);
    snapshot.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(ctx.index.read().unwrap().trigram_dirty);
    assert!(ctx.trigram_build_gate.is_building());
    release.send(()).unwrap();
    ctx.trigram_build_gate.stop_worker(true);
    assert!(!ctx.trigram_build_gate.is_building());

    // After bg completes, the trigram must contain the new token (proves
    // the rebuild actually ran, not just dirty-cleared).
    let idx = ctx.index.read().unwrap();
    assert!(
        idx.trigram.tokens.iter().any(|t| t == "startwarmupregressionmarkertoken"),
        "start_warm_trigram_index bg thread must rebuild the trigram with the new token",
    );
    drop(idx);

    let trigram = ctx.trigram_build_gate.snapshot(&ctx.index);
    assert_eq!(trigram.last_build_trigger, super::utils::TrigramBuildTrigger::Startup);
    assert!(trigram.last_build_ms.is_some());
    assert!(trigram.last_ready_at_ms.is_some());
    cleanup_tmp(&tmp_dir);
}

#[test] fn e2e_index_serialization_roundtrip_with_trigram() {
    let (ctx, tmp_dir) = make_e2e_substring_ctx();
    let original = ctx.index.read().unwrap();
    let orig_files = original.files.len();
    let orig_tokens = original.index.len();
    let orig_trigrams = original.trigram.trigram_map.len();
    let idx_base = tmp_dir.join(".index");
    crate::save_content_index(&original, &idx_base).unwrap();
    let root = original.root.clone(); let exts = original.extensions.join(",");
    drop(original);
    let loaded = crate::load_content_index(&root, &exts, &idx_base).expect("load should succeed");
    assert_eq!(loaded.files.len(), orig_files);
    assert_eq!(loaded.index.len(), orig_tokens);
    assert_eq!(loaded.trigram.trigram_map.len(), orig_trigrams);
    let loaded_ctx = HandlerContextBuilder::new()
        .with_content_index(loaded)
        .with_server_dir(root.to_string())
        .build();
    let result = dispatch_tool(&loaded_ctx, "xray_grep", &json!({"terms": ["databaseconn"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["summary"]["totalFiles"].as_u64().unwrap() >= 1);
    cleanup_tmp(&tmp_dir);
}

#[test] fn e2e_substring_search_multi_term_and() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["httpclient","grpcservice"], "substring": true, "mode": "and"}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["summary"]["totalFiles"].as_u64().unwrap() >= 1);
    cleanup_tmp(&tmp);
}

#[test] fn e2e_substring_search_count_only() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["httpclient"], "substring": true, "countOnly": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output.get("files").is_none());
    assert!(output["summary"]["totalFiles"].as_u64().unwrap() >= 2);
    cleanup_tmp(&tmp);
}

#[test] fn e2e_substring_search_with_excludes() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["httpclient"], "substring": true, "exclude": ["Controller"]}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let files = output["files"].as_array().unwrap();
    for file in files { assert!(!file["path"].as_str().unwrap().contains("Controller")); }
    cleanup_tmp(&tmp);
}

#[test] fn e2e_substring_search_max_results() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["public"], "substring": true, "maxResults": 1}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["files"].as_array().unwrap().len() <= 1);
    cleanup_tmp(&tmp);
}

#[test] fn e2e_substring_search_short_query_warning() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["ok"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["summary"]["warnings"].is_array(),
        "Expected 'warnings' array in summary, got: {}", output["summary"]);
    cleanup_tmp(&tmp);
}

#[test] fn e2e_substring_mutually_exclusive_with_regex() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["test"], "substring": true, "regex": true}));
    assert!(result.is_error);
    cleanup_tmp(&tmp);
}

#[test] fn e2e_substring_mutually_exclusive_with_phrase() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["test"], "substring": true, "phrase": true}));
    assert!(result.is_error);
    cleanup_tmp(&tmp);
}

#[test] fn e2e_substring_search_has_scores() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["httpclient"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let files = output["files"].as_array().unwrap();
    for file in files { assert!(file["score"].is_number()); }
    cleanup_tmp(&tmp);
}
// --- Substring-by-default tests (E2E baseline comparison fix) ---

#[test] fn test_substring_default_finds_compound_identifiers() {
    let ctx = make_substring_ctx(
        vec![
            ("storageindexmanager", 0, vec![39]),
            ("istorageindexmanager", 1, vec![5]),
            ("m_storageindexmanager", 2, vec![12]),
        ],
        vec!["C:\\test\\StorageIndexManager.cs", "C:\\test\\IStorageIndexManager.cs", "C:\\test\\Controller.cs"],
    );
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["StorageIndexManager"]}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 3,
        "Default substring=true should find compound identifiers. Got: {}", output);
    let mode = output["summary"]["searchMode"].as_str().unwrap();
    assert!(mode.starts_with("substring"), "Expected substring search mode, got: {}", mode);
}

#[test] fn test_substring_false_misses_compound_identifiers() {
    let ctx = make_substring_ctx(
        vec![
            ("storageindexmanager", 0, vec![39]),
            ("istorageindexmanager", 1, vec![5]),
            ("m_storageindexmanager", 2, vec![12]),
        ],
        vec!["C:\\test\\StorageIndexManager.cs", "C:\\test\\IStorageIndexManager.cs", "C:\\test\\Controller.cs"],
    );
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["storageindexmanager"], "substring": false}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1,
        "substring=false should only find exact token match. Got: {}", output);
}

#[test] fn test_regex_auto_disables_substring() {
    let ctx = make_substring_ctx(
        vec![("httpclient", 0, vec![5])],
        vec!["C:\\test\\Program.cs"],
    );
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["http.*"], "regex": true}));
    assert!(!result.is_error, "regex=true should auto-disable substring, not error");
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);
}

#[test]
fn test_token_regex_identical_sources_are_idempotent_in_and_mode() {
    let ctx = make_substring_ctx(
        vec![("foo", 0, vec![1])],
        vec!["C:\\test\\Program.cs"],
    );
    let single_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["^Foo$"],
        "regex": true,
        "mode": "and"
    }));
    let duplicate_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["^Foo$", "^Foo$"],
        "regex": true,
        "mode": "and"
    }));
    assert!(!single_result.is_error);
    assert!(!duplicate_result.is_error);

    let single_output: Value = serde_json::from_str(&single_result.content[0].text).unwrap();
    let duplicate_output: Value =
        serde_json::from_str(&duplicate_result.content[0].text).unwrap();
    assert_eq!(single_output["summary"]["totalFiles"], 1);
    assert_eq!(duplicate_output["files"], single_output["files"]);
    assert_eq!(
        duplicate_output["summary"]["termsSearched"],
        single_output["summary"]["termsSearched"]
    );
}

#[test]
fn test_token_regex_anchors_are_described_as_token_boundaries() {
    let ctx = make_substring_ctx(
        vec![("foo", 0, vec![1])],
        vec!["C:\\test\\Program.cs"],
    );
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["^foo$"],
        "regex": true
    }));
    assert!(!result.is_error, "token regex should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(output["summary"]["totalFiles"], 1);
    let note = output["summary"]["searchModeNote"].as_str().unwrap();
    assert!(note.contains("indexed token"), "note should explain token boundaries: {note}");
    assert!(note.contains("not source lines"), "note should distinguish line boundaries: {note}");
    assert!(!note.contains("cannot match"), "anchors are valid for token regex: {note}");
}

#[test] fn test_phrase_auto_disables_substring() {
    let ctx = make_substring_ctx(
        vec![("new", 0, vec![5]), ("httpclient", 0, vec![5])],
        vec!["C:\\test\\Program.cs"],
    );
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["new httpclient"], "phrase": true}));
    assert!(!result.is_error, "phrase=true should auto-disable substring, not error");
}

// --- Phrase post-filter tests (raw content matching) ---

/// Helper: create a temp dir with test files for phrase post-filter tests.
/// Returns (HandlerContext, temp_dir_path).
fn make_phrase_postfilter_ctx() -> (HandlerContext, std::path::PathBuf) {
    use std::io::Write;
    static PHRASE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = PHRASE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("search_phrase_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    { let mut f = std::fs::File::create(tmp_dir.join("manifest.xml")).unwrap();
      writeln!(f, "<Root>").unwrap();
      writeln!(f, "  <Property Name=\"A\">value</Property> </Property>").unwrap();
      writeln!(f, "  <Other>text</Other>").unwrap();
      writeln!(f, "</Root>").unwrap(); }

    { let mut f = std::fs::File::create(tmp_dir.join("Service.xml")).unwrap();
      writeln!(f, "<Root>").unwrap();
      writeln!(f, "  <Property Name=\"X\">").unwrap();
      writeln!(f, "    <Property Name=\"Y\">inner</Property>").unwrap();
      writeln!(f, "  </Property>").unwrap();
      writeln!(f, "</Root>").unwrap(); }

    { let mut f = std::fs::File::create(tmp_dir.join("Logger.xml")).unwrap();
      writeln!(f, "<Config>").unwrap();
      writeln!(f, "  <Type>ILogger<string></Type>").unwrap();
      writeln!(f, "</Config>").unwrap(); }

    { let mut f = std::fs::File::create(tmp_dir.join("Other.xml")).unwrap();
      writeln!(f, "<Config>").unwrap();
      writeln!(f, "  <Type>ILogger string adapter</Type>").unwrap();
      writeln!(f, "</Config>").unwrap(); }

    { let mut f = std::fs::File::create(tmp_dir.join("AppConfig.xml")).unwrap();
      writeln!(f, "<AppSettings>").unwrap();
      writeln!(f, "  <MaxRetries>1</MaxRetries>").unwrap();
      writeln!(f, "  <TimeoutSeconds>3</TimeoutSeconds>").unwrap();
      writeln!(f, "</AppSettings>").unwrap(); }

    { let mut f = std::fs::File::create(tmp_dir.join("Code.xml")).unwrap();
      writeln!(f, "<Code>").unwrap();
      writeln!(f, "  pub fn main() {{}}").unwrap();
      writeln!(f, "  pub fn helper() {{}}").unwrap();
      writeln!(f, "</Code>").unwrap(); }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        ext: "xml".to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_server_ext("xml")
        .with_index_base(tmp_dir.join(".index"))
        .build();
    (ctx, tmp_dir)
}

#[test] fn test_phrase_postfilter_xml_literal_match() {
    let (ctx, tmp) = make_phrase_postfilter_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["</Property> </Property>"],
        "phrase": true
    }));
    assert!(!result.is_error, "Phrase search should succeed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert_eq!(total, 1, "Should find exactly 1 file with literal '</Property> </Property>', got {}", total);
    let files = output["files"].as_array().unwrap();
    let path = files[0]["path"].as_str().unwrap();
    assert!(path.contains("manifest.xml"), "Should match manifest.xml, got {}", path);
    cleanup_tmp(&tmp);
}

#[test] fn test_phrase_postfilter_no_punctuation_uses_regex() {
    let (ctx, tmp) = make_phrase_postfilter_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["pub fn"],
        "phrase": true
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert!(total >= 1, "Should find at least 1 file for 'pub fn' phrase (regex mode)");
    let files = output["files"].as_array().unwrap();
    let path = files[0]["path"].as_str().unwrap();
    assert!(path.contains("Code.xml"), "Should match Code.xml, got {}", path);
    cleanup_tmp(&tmp);
}

#[test] fn test_phrase_postfilter_xml_full_tag() {
    let (ctx, tmp) = make_phrase_postfilter_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["<MaxRetries>1</MaxRetries>"],
        "phrase": true
    }));
    assert!(!result.is_error, "Phrase search should succeed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert_eq!(total, 1, "Should find exactly 1 file with literal '<MaxRetries>1</MaxRetries>', got {}", total);
    let files = output["files"].as_array().unwrap();
    let path = files[0]["path"].as_str().unwrap();
    assert!(path.contains("AppConfig.xml"), "Should match AppConfig.xml, got {}", path);
    cleanup_tmp(&tmp);
}

#[test] fn test_phrase_postfilter_angle_brackets() {
    let (ctx, tmp) = make_phrase_postfilter_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["ILogger<string>"],
        "phrase": true
    }));
    assert!(!result.is_error, "Phrase search should succeed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert_eq!(total, 1, "Should find exactly 1 file with literal 'ILogger<string>', got {}", total);
    let files = output["files"].as_array().unwrap();
    let path = files[0]["path"].as_str().unwrap();
    assert!(path.contains("Logger.xml"), "Should match Logger.xml, got {}", path);
    assert_eq!(output["resultStatus"]["status"], "complete");
    assert!(output["summary"]["phraseDetail"].get("staleCandidateFiles").is_none());
    cleanup_tmp(&tmp);
}

#[test] fn test_explicit_substring_true_with_regex_errors() {
    let ctx = make_substring_ctx(
        vec![("httpclient", 0, vec![5])],
        vec!["C:\\test\\Program.cs"],
    );
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["http"], "substring": true, "regex": true}));
    assert!(result.is_error, "Explicit substring=true + regex=true should error");
}
#[test] fn test_grep_with_subdir_filter() {
    let tmp_holder = tempfile::tempdir().unwrap();
    let tmp_buf = crate::canonicalize_test_root(tmp_holder.path());
    let tmp = tmp_buf.as_path();
    let sub_a = tmp.join("subA"); let sub_b = tmp.join("subB");
    std::fs::create_dir_all(&sub_a).unwrap(); std::fs::create_dir_all(&sub_b).unwrap();
    std::fs::write(sub_a.join("hello.txt"), "ProductCatalog usage here").unwrap();
    std::fs::write(sub_b.join("other.txt"), "ProductCatalog other usage").unwrap();
    let index = crate::build_content_index(&crate::ContentIndexArgs { dir: tmp.to_string_lossy().to_string(), ext: "txt".to_string(), threads: 1, ..Default::default() }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(index)
        .with_server_dir(tmp.to_string_lossy().to_string())
        .with_server_ext("txt")
        .with_index_base(tmp.to_path_buf())
        .build();
    let r_all = handle_xray_grep(&ctx, &json!({"terms": ["productcatalog"]}));
    let o_all: Value = serde_json::from_str(&r_all.content[0].text).unwrap();
    assert_eq!(o_all["summary"]["totalFiles"], 2);
    let r_sub = handle_xray_grep(&ctx, &json!({"terms": ["productcatalog"], "dir": sub_a.to_string_lossy().to_string()}));
    assert!(!r_sub.is_error);
    let o_sub: Value = serde_json::from_str(&r_sub.content[0].text).unwrap();
    assert_eq!(o_sub["summary"]["totalFiles"], 1);
}

#[cfg(windows)]
#[test] fn test_grep_rejects_outside_dir() {
    let tmp_holder = tempfile::tempdir().unwrap();
    let tmp = tmp_holder.path();
    let index = ContentIndex { root: tmp.to_string_lossy().to_string(), ..Default::default() };
    let ctx = HandlerContextBuilder::new()
        .with_content_index(index)
        .with_server_dir(tmp.to_string_lossy().to_string())
        .with_index_base(tmp.to_path_buf())
        .build();
    // Drive-letter path Z:\… is only treated as absolute on Windows; on Unix
    // it would be interpreted as a relative path and accepted.
    let result = handle_xray_grep(&ctx, &json!({"terms": ["test"], "dir": r"Z:\some\other\path"}));
    assert!(result.is_error);
}

// --- Response truncation integration tests ---

#[test]
fn test_response_truncation_triggers_on_large_result() {
    let mut idx = HashMap::new();
    let mut files = Vec::new();
    let mut file_token_counts = Vec::new();

    for i in 0..500 {
        let path = format!(
            "C:\\Projects\\Enterprise\\Solution\\src\\Features\\Module_{:03}\\SubModule\\Implementations\\Component_{:03}Service.cs",
            i / 10, i
        );
        files.push(path);
        file_token_counts.push(1000u32);

        let lines: Vec<u32> = (1..=100).collect();
        idx.entry("common".to_string())
            .or_insert_with(Vec::new)
            .push(Posting { file_id: i as u32, lines });
    }

    let index = ContentIndex {
        root: ".".to_string(),
        files,
        index: idx,
        total_tokens: 500_000,
        extensions: vec!["cs".to_string()],
        file_token_counts,
        ..Default::default()
    };

    let ctx = HandlerContextBuilder::new()
        .with_content_index(index)
        .with_metrics(true)
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["common"],
        "maxResults": 0,
        "substring": false
    }));

    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(output["summary"]["totalFiles"], 500);

    assert_eq!(output["summary"]["responseTruncated"], true,
        "Expected responseTruncated=true for 500-file response");
    assert!(output["summary"]["truncationReason"].as_str().is_some(),
        "Expected truncationReason in summary");
    assert!(output["resultStatus"]["page"]["continuationToken"].as_str().is_some(),
        "Expected a recoverable page cursor");

    let files_arr = output["files"].as_array().unwrap();
    assert!(!files_arr.is_empty());
    assert_eq!(output["resultStatus"]["page"]["returned"], files_arr.len());
    assert_eq!(output["resultStatus"]["page"]["nextOffset"], files_arr.len());
    assert!(files_arr.len() < 500,
        "Expected files array to be truncated from 500, got {}", files_arr.len());

    let response_bytes = output["summary"]["responseBytes"].as_u64().unwrap();
    assert!(response_bytes < 20_000,
        "Expected responseBytes < 20000, got {}", response_bytes);
}

#[test]
fn test_response_truncation_does_not_trigger_on_small_result() {
    let mut idx = HashMap::new();
    idx.insert("mytoken".to_string(), vec![Posting { file_id: 0, lines: vec![10, 20] }]);

    let index = ContentIndex {
        root: ".".to_string(),
        files: vec!["C:\\test\\Small.cs".to_string()],
        index: idx,
        total_tokens: 50,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50],
        ..Default::default()
    };

    let ctx = HandlerContextBuilder::new()
        .with_content_index(index)
        .with_metrics(true)
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["mytoken"], "substring": false}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert!(output["summary"].get("responseTruncated").is_none(),
        "Small response should not have responseTruncated");
    assert_eq!(output["summary"]["totalFiles"], 1);
    assert_eq!(output["files"].as_array().unwrap().len(), 1);
}
// ─── Response truncation via small budget ──────────────────────────

#[test]
fn test_xray_grep_response_truncation_via_small_budget() {
    let mut idx = HashMap::new();
    let mut files = Vec::new();
    let mut file_token_counts = Vec::new();

    for i in 0..100 {
        let path = format!(
            "C:\\Projects\\Module_{:03}\\Component_{:03}Service.cs",
            i / 10, i
        );
        files.push(path);
        file_token_counts.push(100u32);
        let lines: Vec<u32> = (1..=20).collect();
        idx.entry("targettoken".to_string())
            .or_insert_with(Vec::new)
            .push(Posting { file_id: i as u32, lines });
    }

    let index = ContentIndex {
        root: ".".to_string(),
        files,
        index: idx,
        total_tokens: 10_000,
        extensions: vec!["cs".to_string()],
        file_token_counts,
        ..Default::default()
    };

    let ctx = HandlerContextBuilder::new()
        .with_content_index(index)
        .with_metrics(true)
        .with_max_response_bytes(2_000)
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["targettoken"],
        "maxResults": 0,
        "substring": false
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    assert!(result.content[0].text.len() <= ctx.max_response_bytes);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(output["summary"]["totalFiles"], 100);

    assert_eq!(output["summary"]["responseTruncated"], true,
        "Expected responseTruncated=true for 100-file response with 2KB budget");
    assert!(output["summary"]["truncationReason"].as_str().is_some(),
        "Expected truncationReason in summary");

    let files_arr = output["files"].as_array().unwrap();
    assert!(files_arr.len() < 100,
        "Expected files array to be truncated from 100, got {}", files_arr.len());

    let page = &output["resultStatus"]["page"];
    assert_eq!(page["unit"], "files");
    assert_eq!(page["offset"], 0);
    assert_eq!(page["returned"], files_arr.len());
    assert_eq!(output["resultStatus"]["shown"]["files"], files_arr.len());
    assert_eq!(output["resultStatus"]["omitted"]["files"], 100 - files_arr.len());
    assert_eq!(page["total"], 100);
    assert_eq!(page["nextOffset"], files_arr.len());
    assert!(page["continuationToken"].as_str().is_some());
}

#[test]
fn test_xray_grep_cursor_pages_stable_token_ranking_and_rejects_count_only() {
    let files = vec![
        "C:/src/e.rs".to_string(),
        "C:/src/a.rs".to_string(),
        "C:/src/d.rs".to_string(),
        "C:/src/b.rs".to_string(),
        "C:/src/c.rs".to_string(),
    ];
    let mut expected = files.clone();
    expected.sort();
    let postings = (0..files.len())
        .map(|file_id| Posting {
            file_id: file_id as u32,
            lines: vec![1],
        })
        .collect();
    let index = ContentIndex {
        root: ".".to_string(),
        files,
        index: HashMap::from([("targettoken".to_string(), postings)]),
        total_tokens: 50,
        extensions: vec!["rs".to_string()],
        file_token_counts: vec![10; 5],
        ..Default::default()
    };
    let ctx = HandlerContextBuilder::new()
        .with_content_index(index)
        .build();

    let mut combined = Vec::new();
    let mut continuation_token: Option<String> = None;
    let mut expected_offset = 0usize;
    loop {
        let mut args = json!({
            "terms": ["targettoken"],
            "substring": false,
            "maxResults": 2,
        });
        if let Some(token) = continuation_token.as_ref() {
            args["continuationToken"] = json!(token);
        }
        let result = dispatch_tool(&ctx, "xray_grep", &args);
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let page = &output["resultStatus"]["page"];
        let page_files = output["files"].as_array().unwrap();
        assert_eq!(page["unit"], "files");
        assert_eq!(page["offset"], expected_offset);
        assert_eq!(page["returned"], page_files.len());
        assert_eq!(page["total"], expected.len());
        combined.extend(
            page_files
                .iter()
                .map(|file| file["path"].as_str().unwrap().to_string()),
        );
        expected_offset += page_files.len();
        continuation_token = page["continuationToken"].as_str().map(str::to_string);
        if continuation_token.is_none() {
            break;
        }
    }
    assert_eq!(combined, expected);

    let count_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["targettoken"],
        "countOnly": true,
        "offset": 0,
    }));
    assert!(count_result.is_error);
    assert!(count_result.content[0].text.contains("countOnly"));

    let terminal = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["targettoken"],
        "substring": false,
        "offset": 5,
    }));
    assert!(!terminal.is_error, "{}", terminal.content[0].text);
    let terminal_output: Value = serde_json::from_str(&terminal.content[0].text).unwrap();
    assert!(terminal_output["files"].as_array().unwrap().is_empty());
    assert_eq!(terminal_output["resultStatus"]["page"]["offset"], 5);
    assert_eq!(terminal_output["resultStatus"]["page"]["returned"], 0);
    assert!(terminal_output["resultStatus"]["page"]
        .get("continuationToken")
        .is_none());

    let out_of_range = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["targettoken"],
        "substring": false,
        "offset": 6,
    }));
    assert!(out_of_range.is_error);
    assert!(out_of_range.content[0].text.contains("ranked file count 5"));
}

#[test]
fn test_xray_grep_byte_fit_restores_matching_previews() {
    let temp_dir = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp_dir.path());
    let oversized = format!("targettoken {}\n", "\u{754c}\"\\\t".repeat(4_000));
    let short = "targettoken \u{754c}\"\\\t end";
    let source = format!("{}{}{short}\n", "context\n".repeat(50), oversized.repeat(10));
    std::fs::write(root.join("a.rs"), source).unwrap();
    std::fs::write(root.join("b.rs"), oversized).unwrap();
    for i in 0..40 {
        std::fs::write(root.join(format!("c{i:02}.rs")), format!("{short}\n")).unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "rs".into(),
        ..Default::default()
    })
    .unwrap();
    let budget = 16_384;
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(root.to_string_lossy().to_string())
        .with_index_base(root.join(".index"))
        .with_max_response_bytes(budget)
        .build();
    let run = |args: Value| {
        let result = dispatch_tool(&ctx, "xray_grep", &args);
        assert!(!result.is_error, "{}", result.content[0].text);
        let text = &result.content[0].text;
        assert!(text.len() <= budget, "{} bytes", text.len());
        serde_json::from_str::<Value>(text).unwrap()
    };

    let mut args = json!({
        "terms": ["targettoken "], "phrase": true, "showLines": true, "maxResults": 42,
    });
    let output = run(args.clone());
    assert_eq!(output["summary"]["responseTruncated"], true);
    let files = output["files"].as_array().unwrap();
    assert_eq!(files.len(), 42);
    let ranked_names: Vec<_> = files.iter().map(|file| {
        file["path"].as_str().unwrap().rsplit('/').next().unwrap()
    }).collect();
    assert_eq!(ranked_names[..3], ["a.rs", "b.rs", "c00.rs"]);
    assert_eq!(files[0]["lineContent"], json!([{
        "startLine": 61, "lines": [short], "matchIndices": [0],
    }]), "the first file should retain its fitting match despite the oversized first line: {}, {}, {}",
        files[0], output["resultStatus"], output["summary"]);
    assert_eq!(files[0]["lineContentLinesOmitted"], 10);
    assert!(files[0].get("lineContentOmitted").is_none());
    assert!(files[1].get("lineContent").is_none());
    assert_eq!(files[1]["lineContentOmitted"], true);
    assert_eq!(files[2]["lineContent"][0]["lines"][0], short);
    let status = &output["resultStatus"];
    assert_eq!(status["status"], "partial");
    assert_eq!(status["shown"], json!({"files": 42, "occurrences": 52}));
    assert_eq!(status["total"], status["shown"]);
    assert_eq!(status["omitted"], json!({"files": 0, "occurrences": 0}));
    assert!(status["page"].get("continuationToken").is_none());

    args["countOnly"] = json!(true);
    assert_eq!(run(args.clone())["resultStatus"]["total"], status["total"]);

    args.as_object_mut().unwrap().remove("countOnly");
    args["maxResults"] = json!(2);
    let first = run(args.clone());
    let first_page = &first["resultStatus"]["page"];
    assert_eq!(first_page["nextOffset"], first_page["returned"]);
    assert_eq!(first["resultStatus"]["total"], status["total"]);
    args["continuationToken"] = first_page["continuationToken"].clone();
    let second = run(args.clone());
    let returned = first_page["returned"].as_u64().unwrap() as usize;
    assert_eq!(second["resultStatus"]["page"]["offset"], returned);
    assert_eq!(second["files"][0]["path"], files[returned]["path"]);

    args.as_object_mut().unwrap().remove("continuationToken");
    args["maxResults"] = json!(42);
    args["file"] = json!(["a.rs"]);
    args["contextLines"] = json!(50);
    let with_context = run(args.clone());
    assert_eq!(with_context["files"][0]["lineContent"], files[0]["lineContent"]);
    assert_eq!(with_context["files"][0]["lineContentLinesOmitted"], 60);
    args.as_object_mut().unwrap().remove("contextLines");

    args["file"] = json!(["b.rs"]);
    let no_preview = run(args.clone());
    assert_eq!(no_preview["files"][0]["lineContentOmitted"], true);
    assert!(no_preview["files"][0].get("lineContent").is_none());
    assert_eq!(no_preview["resultStatus"]["total"], json!({"files": 1, "occurrences": 1}));

    args["file"] = json!(["c00.rs"]);
    let ordinary = run(args);
    assert_eq!(ordinary["resultStatus"]["status"], "complete");
    assert_eq!(ordinary["files"][0]["lineContent"][0]["lines"][0], short);
    assert!(ordinary["files"][0].get("lineContentOmitted").is_none());
}

#[test]
fn test_xray_grep_byte_fit_preserves_line_content_before_reducing_page() {
    let temp_dir = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp_dir.path());
    let names = ["f.cs", "a.cs", "e.cs", "b.cs", "d.cs", "c.cs"];
    let source_line = format!("targettoken {}", "x".repeat(300));
    let source = format!("{}\n", vec![source_line; 10].join("\n"));
    for name in names {
        std::fs::write(root.join(name), &source).unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ..Default::default()
    })
    .unwrap();
    let total_files = content_index.files.len();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(root.to_string_lossy().to_string())
        .with_max_response_bytes(8_000)
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["targettoken x"],
        "showLines": true,
        "contextLines": 0,
        "maxResults": 0,
    }));
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let files = output["files"].as_array().unwrap();
    assert!(!files.is_empty());
    assert!(files.len() < total_files, "{output:#}");
    assert!(files.iter().all(|file| file["lineContent"].is_array()));
    assert!(files.iter().all(|file| file.get("lineContentOmitted").is_none()));
    assert!(output["recommendedNextQueries"].is_array(), "{output:#}");
    assert_eq!(output["resultStatus"]["page"]["returned"], files.len());
    assert_eq!(output["resultStatus"]["page"]["nextOffset"], files.len());
    assert!(output["resultStatus"]["page"]["continuationToken"].is_string());
}

#[test]
fn test_xray_grep_cursor_walks_all_ranked_modes() {
    let temp_dir = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp_dir.path());
    let names = ["f.cs", "a.cs", "e.cs", "b.cs", "d.cs", "c.cs"];
    for name in names {
        std::fs::write(
            root.join(name),
            "alpha target token\nsecond phrase\n",
        )
        .unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ..Default::default()
    })
    .unwrap();
    let mut expected = content_index.files.clone();
    expected.sort();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(root.to_string_lossy().to_string())
        .with_index_base(root.join(".index"))
        .build();
    let queries = [
        ("token-regex", json!({ "terms": ["target.*"], "regex": true })),
        ("substring", json!({ "terms": ["arge"], "substring": true })),
        ("auto-phrase", json!({ "terms": ["target token"] })),
        ("phrase", json!({ "terms": ["target token"], "phrase": true })),
        (
            "multi-phrase",
            json!({ "terms": ["target token", "second phrase"], "phrase": true }),
        ),
        (
            "line-regex",
            json!({ "terms": ["^alpha target token$"], "lineRegex": true, "ext": ["cs"] }),
        ),
        (
            "files-only",
            json!({ "terms": ["target"], "substring": false, "filesOnly": true, "showLines": true }),
        ),
    ];

    for (label, mut args) in queries {
        args["maxResults"] = json!(2);
        let mut expected_offset = 0usize;
        let mut combined = Vec::new();
        let mut continuation_token: Option<String> = None;
        loop {
            if let Some(token) = continuation_token.as_ref() {
                args["continuationToken"] = json!(token);
            } else {
                args.as_object_mut().unwrap().remove("continuationToken");
            }
            let result = dispatch_tool(&ctx, "xray_grep", &args);
            assert!(!result.is_error, "{label}: {}", result.content[0].text);
            let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
            let files = output["files"].as_array().unwrap();
            let page = &output["resultStatus"]["page"];
            assert_eq!(page["offset"], expected_offset, "{label}: {output:#}");
            if expected_offset > 0 {
                assert!(output["resultStatus"]["reasons"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|reason| reason == "pagination"), "{label}: {output:#}");
            }
            assert_eq!(page["returned"], files.len(), "{label}: {output:#}");
            assert_eq!(page["total"], expected.len(), "{label}: {output:#}");
            if label == "files-only" {
                assert!(files.iter().all(|file| file.get("lines").is_none()));
                assert!(files.iter().all(|file| file.get("lineContent").is_none()));
            }
            combined.extend(
                files
                    .iter()
                    .map(|file| file["path"].as_str().unwrap().to_string()),
            );
            expected_offset += files.len();
            continuation_token = page["continuationToken"].as_str().map(str::to_string);
            if continuation_token.is_none() {
                break;
            }
        }
        assert_eq!(combined, expected, "{label}");
    }
}

// ═══════════════════════════════════════════════════════════════════════
// Batch 3 tests — Nice-to-have edge cases
// ═══════════════════════════════════════════════════════════════════════

/// T39 — xray_grep SQL extension filter.
#[test]
fn test_xray_grep_sql_extension_filter() {
    let mut idx = HashMap::new();
    idx.insert("createtable".to_string(), vec![
        Posting { file_id: 0, lines: vec![5] },
        Posting { file_id: 1, lines: vec![10] },
        Posting { file_id: 2, lines: vec![3] },
    ]);

    let index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "C:\\src\\Schema.sql".to_string(),
            "C:\\src\\Service.cs".to_string(),
            "C:\\src\\Migration.sql".to_string(),
        ],
        index: idx,
        total_tokens: 100,
        extensions: vec!["cs".to_string(), "sql".to_string()],
        file_token_counts: vec![50, 50, 50],
        ..Default::default()
    };

    let index_base = tempfile::tempdir().unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(index)
        .with_server_ext("cs,sql")
        .with_index_base(index_base.path().to_path_buf())
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["createtable"],
        "ext": ["sql"],
        "substring": false
    }));
    assert!(!result.is_error, "grep with ext=sql should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 2,
        "Should find exactly 2 .sql files, got: {}", output["summary"]["totalFiles"]);
    let files = output["files"].as_array().unwrap();
    for file in files {
        let path = file["path"].as_str().unwrap();
        assert!(path.ends_with(".sql"),
            "All results should be .sql files, but found: {}", path);
    }

    let result_all = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["createtable"],
        "substring": false
    }));
    assert!(!result_all.is_error);
    let output_all: Value = serde_json::from_str(&result_all.content[0].text).unwrap();
    assert_eq!(output_all["summary"]["totalFiles"], 3,
        "Without ext filter should find all 3 files");
}

/// T71 — xray_grep SQL phrase search with showLines.
#[test]
fn test_xray_grep_phrase_search_with_show_lines() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("search_phrase_sql_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    {
        let mut f = std::fs::File::create(tmp_dir.join("schema.sql")).unwrap();
        writeln!(f, "-- Database schema").unwrap();
        writeln!(f, "CREATE TABLE Users (").unwrap();
        writeln!(f, "    Id INT PRIMARY KEY,").unwrap();
        writeln!(f, "    Name NVARCHAR(100)").unwrap();
        writeln!(f, ");").unwrap();
        writeln!(f, "CREATE TABLE Orders (").unwrap();
        writeln!(f, "    OrderId INT PRIMARY KEY").unwrap();
        writeln!(f, ");").unwrap();
    }
    {
        let mut f = std::fs::File::create(tmp_dir.join("other.sql")).unwrap();
        writeln!(f, "-- No create table here").unwrap();
        writeln!(f, "SELECT * FROM Users;").unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        ext: "sql".to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();

    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_server_ext("sql")
        .with_index_base(tmp_dir.join(".index"))
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["CREATE TABLE"],
        "phrase": true,
        "showLines": true
    }));
    assert!(!result.is_error, "Phrase search should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert!(total >= 1, "Should find at least 1 file with 'CREATE TABLE' phrase, got {}", total);

    let files = output["files"].as_array().unwrap();
    assert!(!files.is_empty(), "Files array should not be empty");
    let first_file = &files[0];
    assert!(first_file["lineContent"].is_array(),
        "showLines=true should produce lineContent array");
    let line_content = first_file["lineContent"].as_array().unwrap();
    assert!(!line_content.is_empty(), "lineContent should have entries");

    cleanup_tmp(&tmp_dir);
}

#[test]
fn test_xray_grep_phrase_preserves_one_character_words() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::write(root.join("sample.md"), "Xray search\nПроверка в SampleClient\n").unwrap();

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "md".to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(root.to_string_lossy().to_string())
        .with_server_ext("md")
        .with_index_base(root.join(".index"))
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["Xray z"],
        "phrase": true,
        "countOnly": true,
        "file": ["sample.md"]
    }));
    assert!(!result.is_error, "phrase search should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(output["summary"]["totalFiles"], 0);
    assert_eq!(output["summary"]["totalOccurrences"], 0);

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["Проверка в SampleClient"],
        "phrase": true,
        "countOnly": true,
        "file": ["sample.md"]
    }));
    assert!(!result.is_error, "phrase search should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);
    assert_eq!(output["summary"]["totalOccurrences"], 1);
}
/// T82 — xray_grep maxResults=0 semantics.
#[test]
fn test_xray_grep_max_results_zero_means_unlimited() {
    let ctx = make_common_token_ctx(25);

    let result_unlimited = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commontoken"],
        "maxResults": 0,
        "substring": false
    }));
    assert!(!result_unlimited.is_error);
    let output_unlimited: Value = serde_json::from_str(&result_unlimited.content[0].text).unwrap();
    assert_eq!(output_unlimited["summary"]["totalFiles"], 25);
    let files_unlimited = output_unlimited["files"].as_array().unwrap();
    assert_eq!(files_unlimited.len(), 25,
        "maxResults=0 should return all 25 files (unlimited), got {}", files_unlimited.len());

    let result_capped = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commontoken"],
        "maxResults": 5,
        "substring": false
    }));
    assert!(!result_capped.is_error);
    let output_capped: Value = serde_json::from_str(&result_capped.content[0].text).unwrap();
    assert_eq!(output_capped["summary"]["totalFiles"], 25,
        "totalFiles in summary should reflect full count (25)");
    let files_capped = output_capped["files"].as_array().unwrap();
    assert_eq!(files_capped.len(), 5,
        "maxResults=5 should return exactly 5 files, got {}", files_capped.len());

    let expected_paths: Vec<String> = (0..5)
        .map(|index| format!("C:\\src\\Module_{:02}\\Service.cs", index))
        .collect();
    let capped_paths: Vec<String> = files_capped.iter()
        .map(|file| file["path"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(capped_paths, expected_paths);

    let result_substring_capped = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commontoken"],
        "maxResults": 5,
        "substring": true
    }));
    assert!(!result_substring_capped.is_error);
    let output_substring_capped: Value =
        serde_json::from_str(&result_substring_capped.content[0].text).unwrap();
    let substring_capped_paths: Vec<String> = output_substring_capped["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(substring_capped_paths, expected_paths);

    let result_default = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commontoken"],
        "substring": false
    }));
    assert!(!result_default.is_error);
    let output_default: Value = serde_json::from_str(&result_default.content[0].text).unwrap();
    let files_default = output_default["files"].as_array().unwrap();
    assert_eq!(files_default.len(), 25,
        "Default maxResults=50 should return all 25 files when total < 50, got {}", files_default.len());
}

#[test]
fn test_xray_grep_duplicate_terms_are_idempotent_across_token_modes() {
    let ctx = make_common_token_ctx(25);

    let result_direct_single = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commontoken"],
        "maxResults": 5,
        "substring": false
    }));
    let result_direct_duplicate = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commontoken", "COMMONTOKEN"],
        "maxResults": 5,
        "substring": false
    }));
    assert!(!result_direct_single.is_error);
    assert!(!result_direct_duplicate.is_error);
    let output_direct_single: Value =
        serde_json::from_str(&result_direct_single.content[0].text).unwrap();
    let output_direct_duplicate: Value =
        serde_json::from_str(&result_direct_duplicate.content[0].text).unwrap();
    assert_eq!(output_direct_duplicate["files"], output_direct_single["files"]);
    assert_eq!(
        output_direct_duplicate["summary"]["termsSearched"],
        output_direct_single["summary"]["termsSearched"]
    );

    let result_duplicate_and = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commontoken", "COMMONTOKEN"],
        "maxResults": 5,
        "substring": false,
        "mode": "and"
    }));
    assert!(!result_duplicate_and.is_error);
    let output_duplicate_and: Value =
        serde_json::from_str(&result_duplicate_and.content[0].text).unwrap();
    assert_eq!(output_duplicate_and["files"], output_direct_single["files"]);
    assert_eq!(
        output_duplicate_and["summary"]["termsSearched"],
        output_direct_single["summary"]["termsSearched"]
    );

    let result_substring_single = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commontoken"],
        "maxResults": 5,
        "substring": true
    }));
    let result_substring_duplicate = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commontoken", "COMMONTOKEN"],
        "maxResults": 5,
        "substring": true
    }));
    assert!(!result_substring_single.is_error);
    assert!(!result_substring_duplicate.is_error);
    let output_substring_single: Value =
        serde_json::from_str(&result_substring_single.content[0].text).unwrap();
    let output_substring_duplicate: Value =
        serde_json::from_str(&result_substring_duplicate.content[0].text).unwrap();
    assert_eq!(
        output_substring_duplicate["files"],
        output_substring_single["files"]
    );
    assert_eq!(
        output_substring_duplicate["summary"]["termsSearched"],
        output_substring_single["summary"]["termsSearched"]
    );

    let result_count_single = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commontoken"],
        "substring": true,
        "countOnly": true
    }));
    let result_count_duplicate = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commontoken", "COMMONTOKEN"],
        "substring": true,
        "countOnly": true
    }));
    assert!(!result_count_single.is_error);
    assert!(!result_count_duplicate.is_error);
    let output_count_single: Value =
        serde_json::from_str(&result_count_single.content[0].text).unwrap();
    let output_count_duplicate: Value =
        serde_json::from_str(&result_count_duplicate.content[0].text).unwrap();
    assert_eq!(
        output_count_duplicate["summary"]["totalOccurrences"],
        output_count_single["summary"]["totalOccurrences"]
    );
    assert_eq!(
        output_count_duplicate["summary"]["totalFiles"],
        output_count_single["summary"]["totalFiles"]
    );
}

#[test]
fn test_xray_grep_duplicate_terms_do_not_change_auto_balance() {
    let mut index_map = HashMap::new();
    let mut files = vec!["C:\\src\\rare.rs".to_string()];
    index_map.insert(
        "rareterm".to_string(),
        vec![Posting { file_id: 0, lines: vec![1, 2, 3, 4, 5] }],
    );

    let mut common_postings = Vec::new();
    for index in 0..100 {
        files.push(format!("C:\\src\\common_{index:03}.rs"));
        common_postings.push(Posting {
            file_id: index + 1,
            lines: vec![1],
        });
    }
    index_map.insert("commonterm".to_string(), common_postings);

    let trigram = crate::index::build_trigram_index_from_tokens(
        index_map.keys().cloned().collect(),
        1,
    );
    let content_index = ContentIndex {
        root: ".".to_string(),
        files,
        index: index_map,
        total_tokens: 1010,
        extensions: vec!["rs".to_string()],
        file_token_counts: vec![10; 101],
        trigram,
        ..Default::default()
    };
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .build();

    let unique_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["rareterm", "commonterm"],
        "maxResults": 0
    }));
    let duplicate_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["rareterm", "commonterm", "COMMONTERM"],
        "maxResults": 0
    }));
    assert!(!unique_result.is_error);
    assert!(!duplicate_result.is_error);

    let unique_output: Value = serde_json::from_str(&unique_result.content[0].text).unwrap();
    let duplicate_output: Value = serde_json::from_str(&duplicate_result.content[0].text).unwrap();
    assert_eq!(unique_output["summary"]["totalFiles"], 101);
    assert_eq!(unique_output["resultStatus"]["page"]["total"], 21);
    assert_eq!(unique_output["resultStatus"]["page"]["returned"], 21);
    assert_eq!(unique_output["files"].as_array().unwrap().len(), 21);
    assert_eq!(duplicate_output["files"], unique_output["files"]);
    let count_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["rareterm", "commonterm"],
        "countOnly": true
    }));
    let count_output: Value = serde_json::from_str(&count_result.content[0].text).unwrap();
    assert_eq!(count_output["summary"]["totalFiles"], 101);
    assert_eq!(count_output["summary"]["autoBalance"], unique_output["summary"]["autoBalance"]);

    let custom_detailed = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["rareterm", "commonterm"],
        "maxOccurrencesPerTerm": 7,
        "maxResults": 0
    }));
    let custom_count = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["rareterm", "commonterm"],
        "maxOccurrencesPerTerm": 7,
        "countOnly": true
    }));
    let custom_detailed_output: Value = serde_json::from_str(&custom_detailed.content[0].text).unwrap();
    let custom_count_output: Value = serde_json::from_str(&custom_count.content[0].text).unwrap();
    assert_eq!(custom_count_output["summary"]["autoBalance"], custom_detailed_output["summary"]["autoBalance"]);
    assert_eq!(custom_count_output["summary"]["autoBalance"]["cap"], 7);
    assert_eq!(custom_count_output["summary"]["autoBalance"]["droppedFiles"], 93);

    assert_eq!(
        duplicate_output["summary"]["autoBalance"],
        unique_output["summary"]["autoBalance"]
    );
}


/// xray_grep phrase mode: results sorted by number of occurrences descending.
#[test]
fn test_xray_grep_phrase_sort_by_occurrences() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("xray_grep_phrase_rank_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // File with 1 occurrence
    {
        let mut f = std::fs::File::create(tmp_dir.join("one.cs")).unwrap();
        writeln!(f, "// some code").unwrap();
        writeln!(f, "var result = user service call;").unwrap();
        writeln!(f, "// end").unwrap();
    }
    // File with 3 occurrences
    {
        let mut f = std::fs::File::create(tmp_dir.join("three.cs")).unwrap();
        writeln!(f, "var a = user service one;").unwrap();
        writeln!(f, "var b = user service two;").unwrap();
        writeln!(f, "// middle").unwrap();
        writeln!(f, "var c = user service three;").unwrap();
    }
    // File with 2 occurrences
    {
        let mut f = std::fs::File::create(tmp_dir.join("two.cs")).unwrap();
        writeln!(f, "var x = user service alpha;").unwrap();
        writeln!(f, "// gap").unwrap();
        writeln!(f, "var y = user service beta;").unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["user service"],
        "phrase": true
    }));
    assert!(!result.is_error, "Phrase search should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["summary"].get("lineRegexScan").is_none(),
        "non-lineRegex search must not emit lineRegexScan; got: {}", output["summary"]);
    let files = output["files"].as_array().unwrap();

    assert!(files.len() >= 2, "Should find at least 2 files with 'user service' phrase, got {}", files.len());

    // Verify descending order by occurrences
    for i in 0..files.len() - 1 {
        let occ_a = files[i]["occurrences"].as_u64().unwrap();
        let occ_b = files[i + 1]["occurrences"].as_u64().unwrap();
        assert!(occ_a >= occ_b,
            "Phrase results should be sorted by occurrences descending: file at pos {} has {} occurrences, file at pos {} has {}",
            i, occ_a, i + 1, occ_b);
    }

    cleanup_tmp(&tmp_dir);
}

#[test]
fn test_xray_grep_duplicate_phrases_are_idempotent() {
    let (ctx, tmp_dir) = make_phrase_postfilter_ctx();
    let single_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["pub fn"],
        "phrase": true
    }));
    let duplicate_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["pub fn", "PUB FN"],
        "phrase": true
    }));
    assert!(!single_result.is_error);
    assert!(!duplicate_result.is_error);

    let single_output: Value = serde_json::from_str(&single_result.content[0].text).unwrap();
    let duplicate_output: Value =
        serde_json::from_str(&duplicate_result.content[0].text).unwrap();
    assert_eq!(duplicate_output["files"], single_output["files"]);
    assert_eq!(single_output["summary"]["searchMode"], "phrase");
    assert_eq!(duplicate_output["summary"]["searchMode"], "phrase");
    assert_eq!(
        duplicate_output["summary"]["termsSearched"],
        single_output["summary"]["termsSearched"]
    );

    cleanup_tmp(&tmp_dir);
}

/// xray_grep phrase mode: tie-break by file path (lexicographic ascending) when
/// occurrences are equal. Without a deterministic secondary key, the parallel
/// candidate verification (tier-A) leaves equal-occurrences files in
/// worker-completion order, so the truncated `max_results` slice is unstable
/// across runs of the same query.
#[test]
fn test_xray_grep_phrase_sort_tie_break_by_path() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("xray_grep_phrase_tiebreak_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // Create 6 files, each with exactly 1 occurrence of the same phrase.
    // Names chosen so that lexicographic order is unambiguous and not the
    // same as filesystem-creation order.
    let names = ["zzz.cs", "aaa.cs", "mmm.cs", "bbb.cs", "yyy.cs", "ccc.cs"];
    for name in &names {
        let mut f = std::fs::File::create(tmp_dir.join(name)).unwrap();
        writeln!(f, "var x = user service one;").unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4, // exercise parallel candidate verification (tier-A)
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .build();

    // Run the same query several times; the result order must be stable AND
    // ascending by file path among the (all-equal) occurrence groups.
    let mut prev_paths: Option<Vec<String>> = None;
    for run in 0..5 {
        let result = dispatch_tool(&ctx, "xray_grep", &json!({
            "terms": ["user service"],
            "phrase": true,
        }));
        assert!(!result.is_error, "Run {}: phrase search should not error: {}", run, result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let files = output["files"].as_array().unwrap();
        assert_eq!(files.len(), names.len(), "Run {}: expected all {} files", run, names.len());
        assert_eq!(output["resultStatus"]["page"]["unit"], "files");
        assert_eq!(output["resultStatus"]["page"]["returned"], names.len());
        assert_eq!(output["resultStatus"]["page"]["total"], names.len());

        let paths: Vec<String> = files.iter()
            .map(|f| f["path"].as_str().unwrap().to_string())
            .collect();

        // All occurrences are equal (1) → file paths must be sorted ascending.
        for i in 0..paths.len() - 1 {
            assert!(paths[i] <= paths[i + 1],
                "Run {}: tie-broken paths must be ascending; got {:?} before {:?}",
                run, paths[i], paths[i + 1]);
        }

        // And identical between runs.
        if let Some(ref prev) = prev_paths {
            assert_eq!(prev, &paths,
                "Run {}: result order is not deterministic between identical queries", run);
        }
        prev_paths = Some(paths);
    }

    cleanup_tmp(&tmp_dir);
}

/// Tier-A regression (sibling of `test_xray_grep_phrase_sort_tie_break_by_path`):
/// `handle_multi_phrase_search` had the same single-key sort that left
/// equal-occurrences files in worker-completion order. Now that the secondary
/// path key is in place, multi-phrase results must be deterministic across
/// runs and ascending-by-path within an equal-occurrences group.
#[test]
fn test_xray_grep_multi_phrase_sort_tie_break_by_path() {

    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("xray_grep_mphrase_tiebreak_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let names = ["zzz.cs", "aaa.cs", "mmm.cs", "bbb.cs", "yyy.cs", "ccc.cs"];
    for name in &names {
        // Every file contains BOTH phrases exactly once → phrase-or count is 2
        // for every file, so any non-deterministic order will surface here.
        let mut f = std::fs::File::create(tmp_dir.join(name)).unwrap();
        writeln!(f, "alpha foo bar baz").unwrap();
        writeln!(f, "qux quux corge").unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .build();

    let mut prev_paths: Option<Vec<String>> = None;
    for run in 0..5 {
        let result = dispatch_tool(&ctx, "xray_grep", &json!({
            "terms": ["foo bar","qux quux"],
            "phrase": true,
        }));
        assert!(!result.is_error, "Run {}: multi-phrase search should not error: {}", run, result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let mode = output["summary"]["searchMode"].as_str().unwrap_or("");
        assert_eq!(mode, "phrase-or", "Run {}: expected phrase-or mode, got {}", run, mode);
        let files = output["files"].as_array().unwrap();
        assert_eq!(files.len(), names.len(), "Run {}: expected all {} files", run, names.len());
        assert_eq!(output["resultStatus"]["page"]["unit"], "files");
        assert_eq!(output["resultStatus"]["page"]["returned"], names.len());
        assert_eq!(output["resultStatus"]["page"]["total"], names.len());

        let paths: Vec<String> = files.iter()
            .map(|f| f["path"].as_str().unwrap().to_string())
            .collect();
        for i in 0..paths.len() - 1 {
            assert!(paths[i] <= paths[i + 1],
                "Run {}: tie-broken paths must be ascending; got {:?} before {:?}",
                run, paths[i], paths[i + 1]);
        }
        if let Some(ref prev) = prev_paths {
            assert_eq!(prev, &paths,
                "Run {}: multi-phrase order is not deterministic between identical queries", run);
        }
        prev_paths = Some(paths);
    }

    cleanup_tmp(&tmp_dir);
}

/// Tier-A regression (sibling of `test_xray_grep_phrase_sort_tie_break_by_path`):
/// `handle_line_regex_search` had the same single-key sort. lineRegex mode
/// also benefits from the secondary path key for stable result truncation.
#[test]
fn test_xray_grep_line_regex_sort_tie_break_by_path() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("xray_grep_lineregex_tiebreak_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let names = ["zzz.cs", "aaa.cs", "mmm.cs", "bbb.cs", "yyy.cs", "ccc.cs"];
    for name in &names {
        // Every file has exactly one line that the line-regex matches —
        // occurrence count is 1 for every file. Use a class-declaration line
        // anchored at start to exercise lineRegex (`^...`) semantics.
        let mut f = std::fs::File::create(tmp_dir.join(name)).unwrap();
        writeln!(f, "public class HeadingLine {{}}").unwrap();
        writeln!(f, "some body text").unwrap();
    }


    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .build();

    let mut prev_paths: Option<Vec<String>> = None;
    for run in 0..5 {
        let result = dispatch_tool(&ctx, "xray_grep", &json!({
            "terms": ["^public class"],
            "regex": true,
            "lineRegex": true,
        }));
        assert!(!result.is_error, "Run {}: lineRegex search should not error: {}", run, result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let mode = output["summary"]["searchMode"].as_str().unwrap_or("");
        assert!(mode.starts_with("lineRegex"), "Run {}: expected lineRegex mode, got {}", run, mode);
        let files = output["files"].as_array().unwrap();
        assert_eq!(files.len(), names.len(), "Run {}: expected all {} files", run, names.len());
        assert_eq!(output["resultStatus"]["page"]["unit"], "files");
        assert_eq!(output["resultStatus"]["page"]["returned"], names.len());
        assert_eq!(output["resultStatus"]["page"]["total"], names.len());

        let paths: Vec<String> = files.iter()

            .map(|f| f["path"].as_str().unwrap().to_string())
            .collect();
        for i in 0..paths.len() - 1 {
            assert!(paths[i] <= paths[i + 1],
                "Run {}: tie-broken paths must be ascending; got {:?} before {:?}",
                run, paths[i], paths[i + 1]);
        }
        if let Some(ref prev) = prev_paths {
            assert_eq!(prev, &paths,
                "Run {}: lineRegex order is not deterministic between identical queries", run);
        }
        prev_paths = Some(paths);
    }

    cleanup_tmp(&tmp_dir);
}

/// Tier-B regression (end-to-end pruning): the `intersect_sorted_unique` helper
/// is unit-tested directly, but no test exercised the full handler path that
/// drives line-level posting intersection. The phrase contract is
/// "all tokens on a single line" — a file with token A on line 1 and token B
/// on line 2 must NOT match, while a file with both tokens on the same line
/// must match. Without the line-level pruning the false-match file would be
/// opened and verified by the per-line scan and correctly rejected; with
/// pruning it is dropped from the candidate list before any read. Both paths
/// should produce the same final result — this test pins that contract.
#[test]
fn test_xray_grep_phrase_line_level_pruning_same_line_vs_split_lines() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("xray_grep_phrase_pruning_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // matching.cs: both tokens on one line — must be returned.
    let mut f = std::fs::File::create(tmp_dir.join("matching.cs")).unwrap();
    writeln!(f, "public class CustomerService {{}}").unwrap();
    writeln!(f, "unrelated noise").unwrap();

    // split.cs: tokens present in the file but on DIFFERENT lines — file-level
    // intersection passes (both file_ids appear in both posting lists), but
    // line-level intersection must drop this file.
    let mut f = std::fs::File::create(tmp_dir.join("split.cs")).unwrap();
    writeln!(f, "public interface IFoo {{}}").unwrap();
    writeln!(f, "class CustomerRepository {{}}").unwrap();

    // unrelated.cs: only one token — must be excluded by file-level intersection.
    let mut f = std::fs::File::create(tmp_dir.join("unrelated.cs")).unwrap();
    writeln!(f, "public class Foo {{}}").unwrap();

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["public class"],
        "phrase": true,
    }));
    assert!(!result.is_error, "phrase search should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let files = output["files"].as_array().unwrap();
    let paths: Vec<String> = files.iter()
        .map(|f| f["path"].as_str().unwrap().to_string())
        .collect();

    assert!(paths.iter().any(|p| p.ends_with("matching.cs")),
        "matching.cs (both tokens on the same line) must be in results: {:?}", paths);
    assert!(paths.iter().any(|p| p.ends_with("unrelated.cs")),
        "unrelated.cs (single-token line) must match phrase 'public class' (it literally contains it): {:?}", paths);
    // Crucial: split.cs has tokens on different lines — must be excluded.
    assert!(!paths.iter().any(|p| p.ends_with("split.cs")),
        "split.cs (tokens on different lines) must be pruned out, but appeared in: {:?}", paths);

    cleanup_tmp(&tmp_dir);
}

/// BUG-6: xray_grep with contextLines>0 should auto-enable showLines.
#[test]
fn test_xray_grep_context_lines_auto_enables_show_lines() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    // contextLines=3 without explicit showLines=true
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["httpclient"],
        "contextLines": 3
    }));
    assert!(!result.is_error, "contextLines without showLines should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let files = output["files"].as_array().unwrap();
    if !files.is_empty() {
        assert!(files[0].get("lineContent").is_some(),
            "contextLines>0 should auto-enable showLines, but lineContent is missing");
    }
    cleanup_tmp(&tmp);
}
/// Regression: readErrors/lossyUtf8Files should appear in ALL grep summary modes.
/// Self-review (2026-02-26) found they were only in normal token mode, missing from
/// 5 other summary builders (substring, phrase, countOnly variants).
#[test]
fn test_read_errors_in_substring_summary() {
    let mut idx = HashMap::new();
    idx.insert("httpclient".to_string(), vec![Posting { file_id: 0, lines: vec![5] }]);
    let trigram = build_trigram_index(&idx);
    let index = ContentIndex {
        root: ".".to_string(),
        files: vec!["C:\\test\\Program.cs".to_string()], index: idx,
        total_tokens: 1, extensions: vec!["cs".to_string()], file_token_counts: vec![1],
        trigram,
        read_errors: 3, lossy_file_count: 2,
        ..Default::default()
    };
    let ctx = HandlerContextBuilder::new()
        .with_content_index(index)
        .build();
    let result = handle_xray_grep(&ctx, &json!({"terms": ["httpcli"], "substring": true}));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["readErrors"], 3,
        "readErrors should appear in substring summary");
    assert_eq!(output["summary"]["lossyUtf8Files"], 2,
        "lossyUtf8Files should appear in substring summary");

    // CountOnly mode
    let result2 = handle_xray_grep(&ctx, &json!({"terms": ["httpcli"], "substring": true, "countOnly": true}));
    assert!(!result2.is_error);
    let output2: Value = serde_json::from_str(&result2.content[0].text).unwrap();
    assert_eq!(output2["summary"]["readErrors"], 3,
        "readErrors should appear in countOnly substring summary");
}

/// BUG-7: xray_grep substring matchedTokens should be filtered by dir/ext/exclude.
///
/// Windows-only: hard-coded `C:\\project\\…` paths and a `C:\\project\\dir_a`
/// dir filter — on Unix the prefix match doesn't fire.
#[cfg(windows)]
#[test]
fn test_substring_matched_tokens_filtered_by_dir() {
    // Two files in different directories, each with a unique token containing "service"
    let ctx = make_substring_ctx(
        vec![
            ("userservice", 0, vec![10]),       // in dir_a
            ("servicehelper", 1, vec![20]),      // in dir_b
            ("orderservice", 0, vec![30]),       // in dir_a
        ],
        vec![
            "C:\\project\\dir_a\\FileA.cs",
            "C:\\project\\dir_b\\FileB.cs",
        ],
    );
    // Override server_dir to match the file paths
    let ctx = HandlerContext {
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned("C:\\project".to_string()))),
        ..ctx
    };

    // Search with dir filter restricting to dir_a only
    let result = handle_xray_grep(&ctx, &json!({
        "terms": ["service"],
        "substring": true,
        "dir": "C:\\project\\dir_a"
    }));
    assert!(!result.is_error, "Grep should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Should find files only in dir_a
    assert_eq!(output["summary"]["totalFiles"], 1,
        "Should find 1 file in dir_a, got: {}", output["summary"]["totalFiles"]);

    // matchedTokens should NOT contain "servicehelper" (only in dir_b)
    let matched_tokens = output["summary"]["matchedTokens"].as_array().unwrap();
    let token_names: Vec<&str> = matched_tokens.iter()
        .filter_map(|t| t.as_str())
        .collect();

    assert!(token_names.contains(&"userservice"),
        "matchedTokens should contain 'userservice' (in dir_a). Got: {:?}", token_names);
    assert!(token_names.contains(&"orderservice"),
        "matchedTokens should contain 'orderservice' (in dir_a). Got: {:?}", token_names);
    assert!(!token_names.contains(&"servicehelper"),
        "BUG-7: matchedTokens should NOT contain 'servicehelper' (only in dir_b). Got: {:?}", token_names);
}

/// BUG-7: matchedTokens filtered by ext filter.
#[test]
fn test_substring_matched_tokens_filtered_by_ext() {
    let ctx = make_substring_ctx(
        vec![
            ("userservice", 0, vec![10]),       // .cs file
            ("serviceconfig", 1, vec![20]),     // .xml file
        ],
        vec![
            "C:\\project\\Service.cs",
            "C:\\project\\Config.xml",
        ],
    );

    // Search with ext filter restricting to .cs only
    let result = handle_xray_grep(&ctx, &json!({
        "terms": ["service"],
        "substring": true,
        "ext": ["cs"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(output["summary"]["totalFiles"], 1);

    let matched_tokens = output["summary"]["matchedTokens"].as_array().unwrap();
    let token_names: Vec<&str> = matched_tokens.iter()
        .filter_map(|t| t.as_str())
        .collect();

    assert!(token_names.contains(&"userservice"),
        "matchedTokens should contain 'userservice' (.cs file). Got: {:?}", token_names);
    assert!(!token_names.contains(&"serviceconfig"),
        "BUG-7: matchedTokens should NOT contain 'serviceconfig' (.xml file). Got: {:?}", token_names);
}

/// BUG-7: matchedTokens filtered by exclude filter.
#[test]
fn test_substring_matched_tokens_filtered_by_exclude() {
    let ctx = make_substring_ctx(
        vec![
            ("userservice", 0, vec![10]),       // production file
            ("servicemock", 1, vec![20]),        // mock file
        ],
        vec![
            "C:\\project\\Service.cs",
            "C:\\project\\ServiceMock.cs",
        ],
    );

    // Search with exclude filter removing mock files
    let result = handle_xray_grep(&ctx, &json!({
        "terms": ["service"],
        "substring": true,
        "exclude": ["Mock"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(output["summary"]["totalFiles"], 1);
    assert_eq!(output["summary"]["scope"]["requested"], true);
    assert_eq!(output["summary"]["scope"]["strategy"], "linearScan");
    assert_eq!(output["summary"]["scope"]["indexFiles"], 2);
    assert_eq!(output["summary"]["scope"]["matchedFiles"], 1);
    assert!(output.get("coverage").is_none(),
        "exclude-only must not request coverage diagnostics: {}", output);

    let matched_tokens = output["summary"]["matchedTokens"].as_array().unwrap();
    let token_names: Vec<&str> = matched_tokens.iter()
        .filter_map(|t| t.as_str())
        .collect();

    assert!(token_names.contains(&"userservice"),
        "matchedTokens should contain 'userservice'. Got: {:?}", token_names);
    assert!(!token_names.contains(&"servicemock"),
        "BUG-7: matchedTokens should NOT contain 'servicemock' (excluded). Got: {:?}", token_names);
}

/// BUG-7: matchedTokens empty when no files match (countOnly mode).
#[test]
fn test_substring_matched_tokens_empty_when_no_files_match() {
    let ctx = make_substring_ctx(
        vec![
            ("servicehelper", 0, vec![10]),
        ],
        vec![
            "C:\\project\\dir_b\\FileB.cs",
        ],
    );
    let ctx = HandlerContext {
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned("C:\\project".to_string()))),
        ..ctx
    };

    // Search in dir_a (no files there)
    let result = handle_xray_grep(&ctx, &json!({
        "terms": ["service"],
        "substring": true,
        "dir": "C:\\project\\dir_a",
        "countOnly": true
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(output["summary"]["totalFiles"], 0);
    // With countOnly=true, matchedTokens should be absent from the response
    // (Block A fix: suppress matchedTokens in countOnly mode to avoid false truncation).
    assert!(output["summary"].get("matchedTokens").is_none(),
        "matchedTokens should be absent in countOnly mode. Got: {:?}",
        output["summary"]["matchedTokens"]);
}
// ─── Substring auto-switch to phrase for spaced terms tests ─────────

// ─── US-16: Substring auto-switch to phrase for spaced terms ────────

/// US-16: xray_grep with default substring mode and spaced terms auto-switches to phrase.
#[test]
fn test_substring_space_in_terms_auto_switches_to_phrase() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    // "public class" contains a space — should auto-switch to phrase mode
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["public class"]
    }));
    assert!(!result.is_error, "Spaced terms should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Should find files (phrase mode finds "public class" in the test files)
    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert!(total >= 1, "Should find at least 1 file with 'public class', got 0 (before fix this was 0)");

    // searchMode should indicate phrase
    let mode = output["summary"]["searchMode"].as_str().unwrap_or("");
    assert_eq!(mode, "phrase", "Should auto-switch to phrase mode, got: {}", mode);

    // searchModeNote should explain the auto-switch
    let note = output["summary"]["searchModeNote"].as_str();
    assert!(note.is_some(), "Should have searchModeNote explaining auto-switch");
    assert!(note.unwrap().contains("spaces"), "Note should mention spaces: {}", note.unwrap());

    cleanup_tmp(&tmp);
}

/// US-16: Spaced terms with countOnly=true also auto-switches to phrase.
#[test]
fn test_substring_space_in_terms_count_only() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["public class"],
        "countOnly": true
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert!(total >= 1, "countOnly with spaced terms should still find files");
    assert!(output.get("files").is_none(), "countOnly should not have files array");
    cleanup_tmp(&tmp);
}

/// US-16: Non-spaced terms still use substring mode (no auto-switch).
#[test]
fn test_substring_no_space_stays_substring() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["httpclient"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let mode = output["summary"]["searchMode"].as_str().unwrap_or("");
    assert!(mode.starts_with("substring"), "Non-spaced terms should stay in substring mode, got: {}", mode);
    assert!(output["summary"].get("searchModeNote").is_none(),
        "Non-spaced terms should NOT have searchModeNote");
    cleanup_tmp(&tmp);
}

/// US-16: E2E with SQL files — "CREATE TABLE" should find results via auto-switch.
#[test]
fn test_substring_space_sql_create_table() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("search_space_sql_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    {
        let mut f = std::fs::File::create(tmp_dir.join("schema.sql")).unwrap();
        writeln!(f, "CREATE TABLE Users (Id INT PRIMARY KEY);").unwrap();
        writeln!(f, "CREATE TABLE Orders (OrderId INT);").unwrap();
    }
    {
        let mut f = std::fs::File::create(tmp_dir.join("sproc.sql")).unwrap();
        writeln!(f, "CREATE PROCEDURE dsp_GetUsers AS SELECT * FROM Users;").unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        ext: "sql".to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_server_ext("sql")
        .with_index_base(tmp_dir.join(".index"))
        .build();

    // "CREATE TABLE" with default substring mode — should auto-switch to phrase
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["CREATE TABLE"]
    }));
    assert!(!result.is_error, "CREATE TABLE search should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert_eq!(total, 1, "Should find exactly 1 file with 'CREATE TABLE', got {}", total);
    assert_eq!(output["summary"]["searchMode"], "phrase");
    assert!(output["summary"]["searchModeNote"].as_str().is_some());

    // "CREATE PROCEDURE" — should also find via auto-switch
    let result2 = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["CREATE PROCEDURE"]
    }));
    assert!(!result2.is_error);
    let output2: Value = serde_json::from_str(&result2.content[0].text).unwrap();
    assert_eq!(output2["summary"]["totalFiles"], 1);

    cleanup_tmp(&tmp_dir);
}

// ═══════════════════════════════════════════════════════════════════════
// Multi-phrase OR/AND search tests (bug fix: comma-separated phrases)
// ═══════════════════════════════════════════════════════════════════════

/// Multi-phrase OR: auto-switch from substring mode when terms have spaces.
/// Each comma-separated term with space should be searched as a separate phrase.
#[test]
fn test_multi_phrase_or_auto_switch() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    // "public class" and "private readonly" both exist in test files
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["public class","private readonly"]
    }));
    assert!(!result.is_error, "Multi-phrase OR should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert!(total >= 2, "Should find at least 2 files (Service.cs has 'public class', Controller.cs has 'private readonly'), got {}", total);

    // searchMode should reflect phrase-or (via auto-switch)
    let mode = output["summary"]["searchMode"].as_str().unwrap_or("");
    assert!(mode == "phrase-or" || mode == "phrase",
        "Expected phrase-or or phrase mode, got: {}", mode);

    // termsSearched should be individual phrases, not the whole string
    let terms = output["summary"]["termsSearched"].as_array().unwrap();
    assert!(terms.len() >= 2, "termsSearched should have at least 2 entries, got: {:?}", terms);

    cleanup_tmp(&tmp);
}

#[test]
fn test_mixed_or_preserves_substring_semantics_per_term() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["private readonly", "connectionfactory"]
    }));
    assert!(!result.is_error, "Mixed OR should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let paths: Vec<&str> = output["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|file| file["path"].as_str())
        .collect();

    assert!(paths.iter().any(|path| path.ends_with("Controller.cs")),
        "Phrase term should find Controller.cs: {:?}", paths);
    assert!(paths.iter().any(|path| path.ends_with("Service.cs")),
        "Substring term should find DatabaseConnectionFactory in Service.cs: {:?}", paths);
    assert_eq!(output["summary"]["searchMode"], "mixed-or");
    assert_eq!(output["execution"]["requestedMode"], "substring");
    assert_eq!(output["execution"]["effectiveMode"], "mixed");
    assert_eq!(output["execution"]["modeChanged"], true);

    cleanup_tmp(&tmp);
}

#[test]
fn test_mixed_or_uses_normalized_reverse_path_lookup() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    {
        let mut index = ctx.index.write().unwrap();
        let path_to_id = index.files.iter().enumerate()
            .map(|(file_id, path)| (crate::path_identity_key(std::path::Path::new(path)), file_id as u32))
            .collect();
        index.path_to_id = Some(path_to_id);
    }

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["private readonly", "connectionfactory"]
    }));
    assert!(!result.is_error, "Mixed OR should use the normalized reverse lookup: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let paths = output["files"].as_array().unwrap();
    assert!(paths.iter().any(|file| file["path"].as_str().unwrap().ends_with("Controller.cs")));
    assert!(paths.iter().any(|file| file["path"].as_str().unwrap().ends_with("Service.cs")));

    cleanup_tmp(&tmp);
}

#[test]
fn test_mixed_or_preserves_hebrew_substring_semantics() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::write(
        root.join("transcript.md"),
        "אנחנו מגיעים לג'נרי קינדקס\nאתה ממלא בקטים במיינקש.\n",
    ).unwrap();

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "md".to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(root.to_string_lossy().to_string())
        .with_server_ext("md")
        .with_index_base(root.join(".index"))
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["ג'נרי קינדקס", "מיינקש"],
        "file": ["transcript.md"]
    }));
    assert!(!result.is_error, "Hebrew mixed OR should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let lines = output["files"][0]["lines"].as_array().unwrap();
    assert_eq!(lines, &vec![json!(1), json!(2)]);
    assert_eq!(output["execution"]["effectiveMode"], "mixed");
}

#[test]
fn test_mixed_or_phrase_read_error_is_partial() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    std::fs::remove_file(tmp.join("Controller.cs")).unwrap();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["private readonly", "connectionfactory"]
    }));
    assert!(!result.is_error, "Mixed OR should preserve partial results: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let paths = output["files"].as_array().unwrap();
    assert!(paths.iter().any(|file| file["path"].as_str().unwrap().ends_with("Service.cs")));
    assert_eq!(output["resultStatus"]["status"], "partial");
    assert_eq!(output["resultStatus"]["complete"], false);
    assert!(output["resultStatus"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason == "file_read_error"));

    cleanup_tmp(&tmp);
}


#[test]
fn test_mixed_or_count_only_and_pagination_use_merged_results() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let count_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["private readonly", "connectionfactory"],
        "countOnly": true
    }));
    assert!(!count_result.is_error, "Mixed count-only should not error: {}", count_result.content[0].text);
    let count_output: Value = serde_json::from_str(&count_result.content[0].text).unwrap();
    assert_eq!(count_output["summary"]["totalFiles"], 2);
    assert!(count_output.get("files").is_none());
    assert_eq!(count_output["execution"]["effectiveMode"], "mixed");

    let page_result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["private readonly", "connectionfactory"],
        "maxResults": 1
    }));
    assert!(!page_result.is_error, "Mixed pagination should not error: {}", page_result.content[0].text);
    let page_output: Value = serde_json::from_str(&page_result.content[0].text).unwrap();
    assert_eq!(page_output["summary"]["totalFiles"], 2);
    assert_eq!(page_output["files"].as_array().unwrap().len(), 1);
    assert!(page_output["resultStatus"]["page"]["continuationToken"].is_string());

    cleanup_tmp(&tmp);
}

fn mixed_grep_fixture() -> (HandlerContext, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::create_dir_all(root.join("included/skew")).unwrap();
    for (path, text) in [
        ("included/Substring.cs", "handlePostMessage\n"),
        ("included/Phrase.cs", "ADDEVENTLISTENER('MESSAGE\n"),
        ("included/Both.cs", "HandlePostMessage addEventListener('message\naddEventListener('message\n"),
        ("included/NearMiss.cs", "addEventListener(\"message\n"),
        ("Excluded.cs", "handlePostMessage addEventListener('message\n"),
    ] {
        std::fs::write(root.join(path), text).unwrap();
    }
    for i in 0..24 {
        std::fs::write(root.join(format!("included/skew/Dominant{i:02}.cs")), "handlePostMessage\n".repeat(8)).unwrap();
    }
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(root.to_string_lossy().to_string())
        .with_index_base(root.join(".index"))
        .build();
    (ctx, tmp)
}

#[test]
fn test_mixed_and_intersects_case_insensitive_scoped_results() {
    let (ctx, _tmp) = mixed_grep_fixture();
    let mut query = json!({
        "terms": ["pOstMessage", "addEventListener('message", "POSTMESSAGE"],
        "dir": "included",
        "excludeDir": ["skew"],
        "showLines": true,
        "maxResults": 0,
    });
    let or_output = regex_queue_output(&ctx, &query);
    assert_eq!(or_output["summary"]["totalFiles"], 3);
    assert_eq!(or_output["summary"]["totalOccurrences"], 5);
    for name in ["Substring.cs", "Phrase.cs", "Both.cs"] {
        assert!(or_output["files"].as_array().unwrap().iter()
            .any(|file| file["path"].as_str().unwrap().ends_with(name)));
    }

    let substring = json!({"term": "postmessage", "mode": "substring"});
    let phrase = json!({"term": "addeventlistener('message", "mode": "phrase"});
    for (terms, plan) in [
        (json!(["pOstMessage", "addEventListener('message", "POSTMESSAGE"]), json!([substring, phrase])),
        (json!(["addEventListener('message", "pOstMessage"]), json!([phrase, substring])),
    ] {
        query["terms"] = terms;
        query["mode"] = json!("and");
        query.as_object_mut().unwrap().remove("countOnly");
        let output = regex_queue_output(&ctx, &query);
        let files = output["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0]["path"].as_str().unwrap().ends_with("Both.cs"));
        assert_eq!(files[0]["occurrences"], 3);
        assert_eq!(files[0]["lines"], json!([1, 2]));
        let preview_lines: Vec<u64> = files[0]["lineContent"].as_array().unwrap().iter()
            .flat_map(|block| block["matchIndices"].as_array().unwrap().iter()
                .map(move |index| block["startLine"].as_u64().unwrap() + index.as_u64().unwrap()))
            .collect();
        assert_eq!(preview_lines, [1, 2]);
        assert_eq!(output["summary"]["searchMode"], "mixed-and");
        assert!(output["summary"].get("autoBalance").is_none());
        assert_eq!(output["execution"]["perTermModes"], plan);

        query["countOnly"] = json!(true);
        let count = regex_queue_output(&ctx, &query);
        assert_eq!(count["summary"]["totalFiles"], 1);
        assert_eq!(count["summary"]["totalOccurrences"], 3);
        assert!(count.get("files").is_none());
        assert_eq!(count["execution"]["perTermModes"], output["execution"]["perTermModes"]);
    }
    assert_eq!(or_output["execution"]["perTermModes"], json!([
        {"term": "postmessage", "mode": "substring"},
        {"term": "addeventlistener('message", "mode": "phrase"},
    ]));
}

#[test]
fn test_mixed_or_balances_before_deterministic_cursor_pages() {
    let (ctx, _tmp) = mixed_grep_fixture();
    let mut query = json!({
        "terms": ["addEventListener('message", "postMessage"],
        "dir": "included",
        "maxOccurrencesPerTerm": 1,
        "maxResults": 0,
    });
    let unpaged = regex_queue_output(&ctx, &query);
    let files = unpaged["files"].as_array().unwrap();
    assert_eq!(unpaged["summary"]["totalFiles"], 27);
    assert_eq!(unpaged["summary"]["totalOccurrences"], 197);
    assert_eq!(unpaged["summary"]["autoBalance"]["droppedFiles"], 24);
    assert_eq!(files.len(), 3);
    for name in ["Phrase.cs", "Both.cs"] {
        assert!(files.iter().any(|file| file["path"].as_str().unwrap().ends_with(name)));
    }

    query["maxResults"] = json!(1);
    let mut tokens = Vec::new();
    for pass in 0..2 {
        query.as_object_mut().unwrap().remove("continuationToken");
        for (i, expected) in files.iter().enumerate() {
            let page = regex_queue_output(&ctx, &query);
            assert_eq!(page["files"].as_array().unwrap().as_slice(), std::slice::from_ref(expected));
            let token = &page["resultStatus"]["page"]["continuationToken"];
            if i + 1 == files.len() {
                assert!(token.is_null());
            } else {
                assert!(token.is_string());
                if pass == 0 {
                    tokens.push(token.clone());
                } else {
                    assert_eq!(*token, tokens[i]);
                }
                query["continuationToken"] = token.clone();
            }
        }
    }
}

/// Multi-phrase OR: explicit phrase:true with comma-separated terms.
#[test]
fn test_multi_phrase_or_explicit_phrase() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["public class","private readonly"],
        "phrase": true
    }));
    assert!(!result.is_error, "Multi-phrase explicit should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert!(total >= 2, "Should find at least 2 files via explicit phrase:true multi-phrase, got {}", total);

    let mode = output["summary"]["searchMode"].as_str().unwrap_or("");
    assert_eq!(mode, "phrase-or", "Expected phrase-or mode for explicit multi-phrase, got: {}", mode);

    let terms = output["summary"]["termsSearched"].as_array().unwrap();
    assert_eq!(terms.len(), 2, "termsSearched should have exactly 2 entries, got: {:?}", terms);

    cleanup_tmp(&tmp);
}

/// Multi-phrase AND: only files containing ALL phrases.
#[test]
fn test_multi_phrase_and_explicit_phrase() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    // "public class" exists in all 3 test files, "private readonly" only in Controller.cs
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["public class","private readonly"],
        "phrase": true,
        "mode": "and"
    }));
    assert!(!result.is_error, "Multi-phrase AND should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    // Only Controller.cs has both "public class" and "private readonly"
    assert!(total >= 1, "AND mode should find at least 1 file with both phrases, got {}", total);
    // Make sure AND is stricter than OR
    assert!(total <= 2, "AND mode should find fewer files than OR mode, got {}", total);

    let mode = output["summary"]["searchMode"].as_str().unwrap_or("");
    assert_eq!(mode, "phrase-and", "Expected phrase-and mode, got: {}", mode);

    cleanup_tmp(&tmp);
}

/// Regression: single phrase with spaces still works (no comma → not multi-phrase).
#[test]
fn test_single_phrase_regression_no_comma() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["public class"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert!(total >= 1, "Single phrase should still find files, got 0");

    let mode = output["summary"]["searchMode"].as_str().unwrap_or("");
    assert_eq!(mode, "phrase", "Single phrase should use 'phrase' mode (not phrase-or), got: {}", mode);

    // termsSearched should be a single entry
    let terms = output["summary"]["termsSearched"].as_array().unwrap();
    assert_eq!(terms.len(), 1, "Single phrase should have 1 entry in termsSearched, got: {:?}", terms);

    cleanup_tmp(&tmp);
}

/// Regression: tokens without spaces + explicit phrase:false → still uses substring mode.
#[test]
fn test_tokens_no_spaces_stays_substring() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["httpclient","grpcservice"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let mode = output["summary"]["searchMode"].as_str().unwrap_or("");
    assert!(mode.starts_with("substring"), "Non-spaced terms should stay in substring mode, got: {}", mode);

    cleanup_tmp(&tmp);
}

/// Multi-phrase countOnly works correctly.
#[test]
fn test_multi_phrase_count_only() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["public class","private readonly"],
        "countOnly": true
    }));
    assert!(!result.is_error, "Multi-phrase countOnly should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert!(total >= 2, "countOnly multi-phrase should find at least 2 files, got {}", total);
    assert!(output.get("files").is_none(), "countOnly should not have files array");

    cleanup_tmp(&tmp);
}

/// Multi-phrase with explicit phrase:true and countOnly.
#[test]
fn test_multi_phrase_explicit_count_only() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["public class","private readonly"],
        "phrase": true,
        "countOnly": true
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert!(total >= 2, "explicit phrase countOnly should find at least 2 files, got {}", total);
    assert!(output.get("files").is_none());

    let mode = output["summary"]["searchMode"].as_str().unwrap_or("");
    assert_eq!(mode, "phrase-or", "Expected phrase-or mode, got: {}", mode);

    cleanup_tmp(&tmp);
}

/// Bug scenario from user story: "fn handle_xray_definitions,fn build_caller_tree"
/// should find files with either function.
#[test]
fn test_multi_phrase_fn_signatures() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("search_multi_phrase_fn_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    {
        let mut f = std::fs::File::create(tmp_dir.join("definitions.rs")).unwrap();
        writeln!(f, "pub fn handle_xray_definitions(ctx: &Context) -> Result {{").unwrap();
        writeln!(f, "    // implementation").unwrap();
        writeln!(f, "}}").unwrap();
    }
    {
        let mut f = std::fs::File::create(tmp_dir.join("callers.rs")).unwrap();
        writeln!(f, "pub fn build_caller_tree(method: &str) -> Tree {{").unwrap();
        writeln!(f, "    // implementation").unwrap();
        writeln!(f, "}}").unwrap();
    }
    {
        let mut f = std::fs::File::create(tmp_dir.join("utils.rs")).unwrap();
        writeln!(f, "pub fn helper() {{ }}").unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        ext: "rs".to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_server_ext("rs")
        .with_index_base(tmp_dir.join(".index"))
        .build();

    // This was the bug scenario: comma-separated function signatures
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["fn handle_xray_definitions","fn build_caller_tree"]
    }));
    assert!(!result.is_error, "Multi-phrase fn search should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let total = output["summary"]["totalFiles"].as_u64().unwrap();
    assert_eq!(total, 2, "Should find exactly 2 files (definitions.rs and callers.rs), got {}", total);

    // utils.rs should NOT be in results
    if let Some(files) = output["files"].as_array() {
        for file in files {
            let path = file["path"].as_str().unwrap();
            assert!(!path.contains("utils.rs"),
                "utils.rs should not be in results (has no matching phrases)");
        }
    }

    // termsSearched should show individual phrases
    let terms = output["summary"]["termsSearched"].as_array().unwrap();
    assert_eq!(terms.len(), 2, "Should have 2 searched terms, got: {:?}", terms);

    cleanup_tmp(&tmp_dir);
}
/// Report gap 45.1: Unicode search terms should return 0 results, no panic.
/// LLM agents may pass non-ASCII terms when working with multilingual codebases.
#[test]
fn test_grep_unicode_search_terms_no_crash() {
    let ctx = make_empty_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({"terms": ["数据库连接"], "countOnly": true}));
    assert!(!result.is_error, "Unicode search terms should not crash: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 0,
        "Unicode terms in ASCII codebase should return 0 files");
}

/// Report gap 49.3: Single-character grep (broadest possible query) should not OOM.
#[test]
fn test_grep_single_char_exact_no_oom() {
    let ctx = make_substring_ctx(
        vec![("httpclient", 0, vec![5]), ("abc", 1, vec![10])],
        vec!["C:\\test\\Program.cs", "C:\\test\\Other.cs"],
    );
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["a"],
        "substring": false,
        "countOnly": true
    }));
    assert!(!result.is_error, "Single-char grep should not crash: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    // "a" as exact token is unlikely to exist in tokenized codebase (min_token_len=2)
    // The key assertion is no panic/OOM, not the result count
    assert!(output["summary"]["totalFiles"].as_u64().is_some(),
        "Should return a valid totalFiles count");
}

/// BUG-8: xray_grep with dir= pointing to a file should return error with hint.
#[test]
fn test_grep_dir_as_file_auto_converts_to_parent_plus_file_filter() {
    // Previously this returned an error. Now the tool auto-converts
    // dir=<file> into dir=<parent> + file=<basename> and surfaces a
    // `dirAutoConverted` note in the response summary so the LLM can learn
    // the correct pattern for next time.
    let (ctx, tmp) = make_e2e_substring_ctx();
    let file_path = tmp.join("Service.cs");
    assert!(file_path.exists(), "Test setup: Service.cs should exist");

    let result = handle_xray_grep(&ctx, &json!({
        "terms": ["httpclient"],
        "dir": file_path.to_string_lossy().to_string()
    }));
    assert!(!result.is_error,
        "dir= pointing to a file should now auto-convert, not error. Got: {}",
        result.content[0].text);
    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let note = output["summary"]["dirAutoConverted"].as_str()
        .expect("summary.dirAutoConverted note should be present after auto-conversion");
    assert!(note.contains("auto-converted"),
        "note should mention auto-conversion, got: {}", note);
    assert!(note.contains("Service.cs"),
        "note should mention the filename, got: {}", note);
    assert!(note.contains("file='"),
        "note should show the correct next-time pattern with file=, got: {}", note);
    cleanup_tmp(&tmp);
}

#[test]
fn test_grep_explicit_file_filter_narrows_results() {
    // Explicit file= parameter restricts results to paths matching the substring.
    let (ctx, tmp) = make_e2e_substring_ctx();

    // Baseline: httpclient should appear in multiple files in the fixture.
    let baseline = handle_xray_grep(&ctx, &json!({ "terms": ["httpclient"] }));
    assert!(!baseline.is_error);
    let baseline_out: serde_json::Value = serde_json::from_str(&baseline.content[0].text).unwrap();
    let baseline_total = baseline_out["summary"]["totalFiles"].as_u64().unwrap_or(0);

    // Narrowed: only files whose path contains "Service".
    let narrowed = handle_xray_grep(&ctx, &json!({
        "terms": ["httpclient"],
        "file": ["Service"]
    }));
    assert!(!narrowed.is_error);
    let narrowed_out: serde_json::Value = serde_json::from_str(&narrowed.content[0].text).unwrap();
    let narrowed_total = narrowed_out["summary"]["totalFiles"].as_u64().unwrap_or(0);
    assert!(narrowed_total <= baseline_total,
        "file= filter should never INCREASE result count (baseline={}, narrowed={})",
        baseline_total, narrowed_total);
    // Every returned file must contain the filter substring in its path.
    if let Some(files) = narrowed_out["files"].as_array() {
        for f in files {
            let path = f["path"].as_str().unwrap_or("");
            assert!(path.to_lowercase().contains("service"),
                "file= filter violated: path '{}' does not contain 'service'", path);
        }
    }
    cleanup_tmp(&tmp);
}

#[test]
fn test_grep_path_separators_across_modes_and_exclusions() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let src = root.join("src").join("handlers");
    std::fs::create_dir_all(&src).unwrap();
    for name in ["Target.cs", "MyTarget.cs", "Other.cs"] {
        std::fs::write(src.join(name), "pathseparatorneedle\n").unwrap();
    }
    let index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "cs".to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(index)
        .with_server_dir(root.to_string_lossy().to_string())
        .with_server_ext("cs")
        .with_index_base(root.join(".index"))
        .build();
    let target = crate::clean_path(&src.join("Target.cs").to_string_lossy());
    let other = crate::clean_path(&src.join("Other.cs").to_string_lossy());
    let filters = [
        "src/handlers/Target.cs".to_string(),
        r"src\handlers\Target.cs".to_string(),
        r"src/handlers\Target.cs".to_string(),
        target.clone(),
        target.replace('/', "\\"),
        target.replace("/handlers/", r"\handlers/"),
    ];
    for mode in [
        json!({"substring": false}),
        json!({"substring": true}),
        json!({"regex": true}),
        json!({"phrase": true}),
        json!({"lineRegex": true}),
    ] {
        for count_only in [false, true] {
            for filter in &filters {
                let mut args = mode.clone();
                args["terms"] = json!(["pathseparatorneedle"]);
                args["file"] = json!(["missing/path", filter.to_uppercase(), r"src\handlers\Other.cs"]);
                args["countOnly"] = json!(count_only);
                for exclude_target in [false, true] {
                    args["exclude"] = if exclude_target {
                        json!(["missing/path", filter.to_uppercase()])
                    } else {
                        json!([])
                    };
                    let result = dispatch_tool(&ctx, "xray_grep", &args);
                    assert!(!result.is_error, "args={args}: {}", result.content[0].text);
                    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
                    let expected_status = if count_only { "counts_only" } else { "complete" };
                    assert_eq!(output["resultStatus"]["status"], expected_status, "args={args}: {output}");
                    let expected_count = if exclude_target { 1 } else { 2 };
                    assert_eq!(output["coverage"]["indexedFiles"], expected_count, "args={args}: {output}");
                    assert_eq!(output["summary"]["totalFiles"], expected_count, "args={args}: {output}");
                    assert_eq!(output["summary"]["totalOccurrences"], expected_count, "args={args}: {output}");
                    if !count_only {
                        let mut paths: Vec<_> = output["files"].as_array().unwrap().iter()
                            .map(|file| crate::clean_path(file["path"].as_str().unwrap()))
                            .collect();
                        paths.sort();
                        let mut expected = vec![other.clone()];
                        if !exclude_target { expected.push(target.clone()); }
                        expected.sort();
                        assert_eq!(paths, expected, "args={args}");
                    }
                }
            }
            let mut args = mode.clone();
            args["terms"] = json!(["pathseparatorneedle"]);
            args["file"] = json!([r"src\handlers\Target.cs"]);
            args["exclude"] = json!(["src/handlers/Target.cs"]);
            args["countOnly"] = json!(count_only);
            let result = dispatch_tool(&ctx, "xray_grep", &args);
            assert!(!result.is_error, "{}", result.content[0].text);
            let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
            assert_eq!(output["resultStatus"]["status"], "scope_not_found", "{output}");
            assert_eq!(output["resultStatus"]["complete"], false, "{output}");

            args["terms"] = json!(["absentneedle"]);
            args["exclude"] = json!([]);
            let result = dispatch_tool(&ctx, "xray_grep", &args);
            assert!(!result.is_error, "{}", result.content[0].text);
            let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
            let expected_status = if count_only { "counts_only" } else { "not_found" };
            assert_eq!(output["resultStatus"]["status"], expected_status, "{output}");
            assert_eq!(output["resultStatus"]["complete"], true, "{output}");
            assert_eq!(output["summary"]["totalFiles"], 0, "{output}");
            assert_eq!(output["coverage"]["indexedFiles"], 1, "{output}");
        }
    }
}

#[test]
fn test_grep_file_filter_substring_basename_matches_includes_siblings() {
    let ctx = make_substring_ctx(
        vec![("httpclient", 0, vec![1]), ("httpclient", 1, vec![1]), ("httpclient", 2, vec![1])],
        vec!["Service.cs", "MyService.cs", "Other.cs"],
    );
    let paths = |args: Value| {
        let result = handle_xray_grep(&ctx, &args);
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let mut paths: Vec<_> = output["files"].as_array().unwrap().iter()
            .map(|f| f["path"].as_str().unwrap().to_string()).collect();
        paths.sort();
        paths
    };
    assert_eq!(paths(json!({"terms": ["httpclient"]})),
        ["MyService.cs", "Other.cs", "Service.cs"]);
    assert_eq!(paths(json!({"terms": ["httpclient"], "file": ["Service.cs"]})),
        ["MyService.cs", "Service.cs"]);
}

#[test]
fn test_grep_file_filter_comma_separated_or_semantics() {
    // Comma-separated values in file= should OR-match across multiple names.
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = handle_xray_grep(&ctx, &json!({
        "terms": ["httpclient"],
        "file": ["Service","Client"]
    }));
    assert!(!result.is_error);
    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    if let Some(files) = output["files"].as_array() {
        for f in files {
            let path = f["path"].as_str().unwrap_or("").to_lowercase();
            assert!(path.contains("service") || path.contains("client"),
                "OR semantics violated: path '{}' matches neither 'service' nor 'client'", path);
        }
    }
    cleanup_tmp(&tmp);
}


// ─── Grep with relative dir ─────────────────────────────────────────────

#[test]
fn test_grep_dir_as_file_auto_convert_uses_exact_basename_not_substring_siblings() {
    // Regression: dir=<file> auto-convert previously populated `file=<basename>`
    // and let it propagate through `passes_file_filters` with substring semantics,
    // so a query intended as "scope to this one file" would also match siblings
    // whose basename CONTAINS the target as a substring (`MyService.cs`,
    // `Service.cs.bak`, `OldService.cs.disabled`, etc.). Fix: when the auto-convert
    // path populates `file_filter`, set `file_filter_exact = true`, switching
    // `passes_file_filters` to exact-basename matching for that filter.
    use std::io::Write;
    static C: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = C.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp = std::env::temp_dir().join(format!("grep_exact_basename_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // Marker token `xrayExactBasenameMarker` appears in ALL three files so the only
    // thing that can vary across the test variants is the file-scoping filter.
    // All three are .cs (indexed extension) so the index sees them; their basenames
    // share `Service.cs`/`Service` as a substring, the exact case the bug widened.
    for name in ["Service.cs", "MyService.cs", "OldService.cs"] {
        let mut f = std::fs::File::create(tmp.join(name)).unwrap();
        writeln!(f, "// xrayExactBasenameMarker token {}", name).unwrap();
        writeln!(f, "public class C {{ }}").unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp.to_string_lossy().to_string())
        .with_index_base(tmp.join(".index"))
        .build();

    // Baseline: token search without any file scoping must find all three files
    // (sanity check that the fixture indexed correctly).
    let baseline = handle_xray_grep(&ctx, &json!({ "terms": ["xrayExactBasenameMarker"] }));
    assert!(!baseline.is_error, "baseline must succeed: {}", baseline.content[0].text);
    let baseline_out: Value = serde_json::from_str(&baseline.content[0].text).unwrap();
    let baseline_paths: Vec<String> = baseline_out["files"].as_array().unwrap().iter()
        .map(|f| f["path"].as_str().unwrap().to_string()).collect();
    assert!(baseline_paths.iter().any(|p| p.ends_with("/Service.cs") || p.ends_with("\\Service.cs")),
        "baseline must include Service.cs: {:?}", baseline_paths);
    assert!(baseline_paths.iter().any(|p| p.ends_with("MyService.cs")),
        "baseline must include MyService.cs: {:?}", baseline_paths);
    assert!(baseline_paths.iter().any(|p| p.ends_with("OldService.cs")),
        "baseline must include OldService.cs: {:?}", baseline_paths);

    // Auto-convert path: dir= points at the literal file Service.cs.
    let scoped = handle_xray_grep(&ctx, &json!({
        "terms": ["xrayExactBasenameMarker"],
        "dir": tmp.join("Service.cs").to_string_lossy().to_string()
    }));
    assert!(!scoped.is_error, "auto-convert query must succeed: {}", scoped.content[0].text);
    let scoped_out: Value = serde_json::from_str(&scoped.content[0].text).unwrap();

    // Note must still be present for LLM ergonomics (the fix only changed scoping,
    // not the surfaced hint).
    assert!(scoped_out["summary"]["dirAutoConverted"].as_str().is_some(),
        "dirAutoConverted note must still be present after the fix: {}",
        serde_json::to_string_pretty(&scoped_out).unwrap());

    let scoped_paths: Vec<String> = scoped_out["files"].as_array().unwrap().iter()
        .map(|f| f["path"].as_str().unwrap().to_string()).collect();

    // Exactly one file: the literal Service.cs the user pointed at.
    assert_eq!(scoped_paths.len(), 1,
        "BUG REGRESSION: dir=<file> must scope to exactly that one file (got: {:?})",
        scoped_paths);
    let only = &scoped_paths[0];
    assert!(
        (only.ends_with("/Service.cs") || only.ends_with("\\Service.cs"))
            && !only.ends_with("MyService.cs")
            && !only.ends_with("OldService.cs"),
        "BUG REGRESSION: scoped result must be the literal Service.cs basename, got: {}",
        only);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_grep_dir_as_file_auto_convert_does_not_match_nested_same_basename() {
    // Reviewer-flagged gap: an earlier fix used basename-only equality, but
    // `dir_filter` is a recursive prefix match, so a nested duplicate
    // (`<parent>/sub/Service.cs`) would still match when the user pointed
    // `dir=<parent>/Service.cs`. The full-path equality check in
    // `passes_file_filters` (set via `exact_file_path`) closes this gap.
    use std::io::Write;
    static C: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = C.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp = std::env::temp_dir().join(format!("grep_exact_nested_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let nested = tmp.join("sub");
    std::fs::create_dir_all(&nested).unwrap();

    // Both files share the basename `Service.cs` and contain the marker.
    // With basename-only equality the nested copy would leak into the result.
    for path in [tmp.join("Service.cs"), nested.join("Service.cs")] {
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "// xrayNestedBasenameMarker token at {}", path.display()).unwrap();
        writeln!(f, "public class C {{ }}").unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp.to_string_lossy().to_string())
        .with_index_base(tmp.join(".index"))
        .build();

    // Baseline: token search without scoping must find BOTH copies (proves
    // the fixture indexed the nested duplicate; otherwise the negative
    // assertion below would be vacuously true).
    let baseline = handle_xray_grep(&ctx, &json!({ "terms": ["xrayNestedBasenameMarker"] }));
    assert!(!baseline.is_error, "baseline must succeed: {}", baseline.content[0].text);
    let baseline_out: Value = serde_json::from_str(&baseline.content[0].text).unwrap();
    let baseline_paths: Vec<String> = baseline_out["files"].as_array().unwrap().iter()
        .map(|f| f["path"].as_str().unwrap().to_string()).collect();
    assert_eq!(baseline_paths.len(), 2,
        "fixture sanity: baseline must index BOTH Service.cs copies, got: {:?}",
        baseline_paths);

    // Auto-convert path: dir= points at the top-level Service.cs ONLY.
    let scoped = handle_xray_grep(&ctx, &json!({
        "terms": ["xrayNestedBasenameMarker"],
        "dir": tmp.join("Service.cs").to_string_lossy().to_string()
    }));
    assert!(!scoped.is_error, "auto-convert query must succeed: {}", scoped.content[0].text);
    let scoped_out: Value = serde_json::from_str(&scoped.content[0].text).unwrap();
    let scoped_paths: Vec<String> = scoped_out["files"].as_array().unwrap().iter()
        .map(|f| f["path"].as_str().unwrap().to_string()).collect();

    assert_eq!(scoped_paths.len(), 1,
        "BUG REGRESSION (nested-basename leak): dir=<file> must scope to exactly that one file, \
         not also accept `<parent>/sub/<same-name>`. Got: {:?}",
        scoped_paths);
    let only = scoped_paths[0].replace('\\', "/");
    assert!(
        !only.contains("/sub/"),
        "BUG REGRESSION (nested-basename leak): the nested `sub/Service.cs` must be filtered out, got: {}",
        only
    );

    let _ = std::fs::remove_dir_all(&tmp);
}


#[test]
fn test_grep_dir_as_file_auto_convert_preserves_logical_symlink_path() {
    let fixture = tempfile::Builder::new().prefix("grep_symlink_exact_").tempdir().unwrap();
    // Canonicalize the tmp root so all derived paths match the form the
    // indexer records. On Windows CI `std::env::temp_dir()` returns the 8.3
    // short form (`RUNNER~1`) while `WalkBuilder` records the long form
    // (`runneradmin`); without this normalisation the fixture's
    // `logical_norm` (built from the short form) would not equal the indexed
    // path and the sanity assertion would fire spuriously on the runner.
    let tmp = crate::canonicalize_test_root(fixture.path());
    let root = tmp.join("root");
    let external = tmp.join("external");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    std::fs::write(external.join("note.md"), "xraySymlinkExactMarker\n").unwrap();

    #[cfg(windows)]
    if !crate::try_test_dir_symlink(&external, root.join("personal")) {
        return;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&external, root.join("personal")).unwrap();

    let logical_file = root.join("personal").join("note.md");
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "md".to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(root.to_string_lossy().to_string())
        .with_index_base(root.join(".index"))
        .build();

    let baseline = handle_xray_grep(&ctx, &json!({ "terms": ["xraySymlinkExactMarker"] }));
    assert!(!baseline.is_error, "baseline must succeed: {}", baseline.content[0].text);
    let baseline_out: Value = serde_json::from_str(&baseline.content[0].text).unwrap();
    let baseline_paths: Vec<String> = baseline_out["files"].as_array().unwrap().iter()
        .map(|f| f["path"].as_str().unwrap().replace('\\', "/"))
        .collect();
    let logical_norm = logical_file.to_string_lossy().replace('\\', "/");
    assert_eq!(baseline_paths, vec![logical_norm.clone()],
        "fixture sanity: index must record the logical symlink path, got: {:?}",
        baseline_paths);

    let scoped = handle_xray_grep(&ctx, &json!({
        "terms": ["xraySymlinkExactMarker"],
        "dir": logical_file.to_string_lossy().to_string()
    }));
    assert!(!scoped.is_error, "auto-convert query must succeed: {}", scoped.content[0].text);
    let scoped_out: Value = serde_json::from_str(&scoped.content[0].text).unwrap();
    let scoped_paths: Vec<String> = scoped_out["files"].as_array().unwrap().iter()
        .map(|f| f["path"].as_str().unwrap().replace('\\', "/"))
        .collect();

    assert_eq!(scoped_paths, vec![logical_norm.clone()],
        "exact-file auto-convert must preserve the logical symlink path, not canonicalize to the external target. Got: {:?}",
        scoped_paths);
    assert!(scoped_out["summary"]["dirAutoConverted"].as_str().is_some(),
        "dirAutoConverted note must still be present after logical-path-preserving fix");
}

#[test]
fn test_grep_explicit_file_filter_keeps_substring_semantics() {
    // Regression guard for the OTHER direction: user-provided file= must KEEP
    // substring/comma-OR semantics (the fix only flipped behavior for the
    // auto-convert path). file='Service' should match Service.cs, MyService.cs,
    // OldService.cs — same as before.
    use std::io::Write;
    static C: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = C.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp = std::env::temp_dir().join(format!("grep_substring_keep_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    for name in ["Service.cs", "MyService.cs", "OldService.cs"] {
        let mut f = std::fs::File::create(tmp.join(name)).unwrap();
        writeln!(f, "// xraySubstringKeepMarker token {}", name).unwrap();
    }
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp.to_string_lossy().to_string())
        .with_index_base(tmp.join(".index"))
        .build();

    let result = handle_xray_grep(&ctx, &json!({
        "terms": ["xraySubstringKeepMarker"],
        "file": ["Service"]
    }));
    assert!(!result.is_error, "explicit file= must succeed: {}", result.content[0].text);
    let out: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let paths: Vec<String> = out["files"].as_array().unwrap().iter()
        .map(|f| f["path"].as_str().unwrap().to_string()).collect();

    assert_eq!(paths.len(), 3,
        "explicit file='Service' (substring) must still match all 3 sibling files (got: {:?})",
        paths);

    // dirAutoConverted must NOT be present — user did not pass a file path in dir=.
    assert!(out["summary"]["dirAutoConverted"].as_str().is_none(),
        "dirAutoConverted must not be set when user passes plain file=: {}",
        serde_json::to_string_pretty(&out).unwrap());

    let _ = std::fs::remove_dir_all(&tmp);
}


#[test]
fn test_grep_with_relative_subdir_filter() {
    let tmp_holder = tempfile::tempdir().unwrap();
    let tmp_buf = crate::canonicalize_test_root(tmp_holder.path());
    let tmp = tmp_buf.as_path();
    let sub_a = tmp.join("subA"); let sub_b = tmp.join("subB");
    std::fs::create_dir_all(&sub_a).unwrap(); std::fs::create_dir_all(&sub_b).unwrap();
    std::fs::write(sub_a.join("hello.txt"), "ProductCatalog usage here").unwrap();
    std::fs::write(sub_b.join("other.txt"), "ProductCatalog other usage").unwrap();
    let index = crate::build_content_index(&crate::ContentIndexArgs { dir: tmp.to_string_lossy().to_string(), ext: "txt".to_string(), threads: 1, ..Default::default() }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(index)
        .with_server_dir(tmp.to_string_lossy().to_string())
        .with_server_ext("txt")
        .with_index_base(tmp.to_path_buf())
        .build();

    // Use RELATIVE dir path "subA" instead of absolute
    let r_sub = handle_xray_grep(&ctx, &json!({"terms": ["productcatalog"], "dir": "subA"}));
    assert!(!r_sub.is_error, "Relative dir should work for grep: {}", r_sub.content[0].text);
    let o_sub: Value = serde_json::from_str(&r_sub.content[0].text).unwrap();
    assert_eq!(o_sub["summary"]["totalFiles"], 1, "Should find 1 file in subA with relative dir");
}

// ─── Block A: countOnly should NOT include matchedTokens ─────────

/// Block A regression: substring countOnly=true must NOT include matchedTokens in response.
/// Before fix, matchedTokens was always emitted, causing false truncation warnings.
#[test]
fn test_substring_count_only_no_matched_tokens() {
    let ctx = make_substring_ctx(
        vec![
            ("userservice", 0, vec![5]),
            ("orderservice", 1, vec![10]),
        ],
        vec![
            "C:\\project\\UserService.cs",
            "C:\\project\\OrderService.cs",
        ],
    );
    let result = handle_xray_grep(&ctx, &json!({
        "terms": ["service"],
        "substring": true,
        "countOnly": true
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    // countOnly should still return counts
    assert_eq!(output["summary"]["totalFiles"], 2);
    assert!(output["summary"]["totalOccurrences"].as_u64().unwrap() >= 2);

    // But matchedTokens should be absent
    assert!(output["summary"].get("matchedTokens").is_none(),
        "matchedTokens should NOT be present in countOnly response. Got: {:?}",
        output["summary"]["matchedTokens"]);

    // files array should also be absent
    assert!(output.get("files").is_none(),
        "files should not be present in countOnly mode");
}

/// Block A: non-countOnly substring should still include matchedTokens (regression guard).
#[test]
fn test_substring_non_count_only_still_has_matched_tokens() {
    let ctx = make_substring_ctx(
        vec![
            ("userservice", 0, vec![5]),
        ],
        vec![
            "C:\\project\\UserService.cs",
        ],
    );
    let result = handle_xray_grep(&ctx, &json!({
        "terms": ["service"],
        "substring": true
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    // matchedTokens SHOULD be present in non-countOnly mode
    let tokens = output["summary"]["matchedTokens"].as_array()
        .expect("matchedTokens should be present in non-countOnly response");
    assert!(!tokens.is_empty(), "matchedTokens should not be empty");
}

// ─── Block B: auto-switch hint should be actionable ─────────

/// Block B: when dotted terms trigger phrase auto-switch, the hint should contain
/// actionable advice — the offending characters from the user input plus the
/// `lineRegex=true` alternative — not just explain the mechanism.
#[test]
fn test_auto_switch_phrase_hint_is_actionable() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    // Use a dotted namespace term that triggers auto-switch
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["System.Data.SqlClient"]
    }));
    assert!(!result.is_error, "Dotted term grep should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let note = output["summary"]["searchModeNote"].as_str()
        .expect("searchModeNote should exist for auto-switched phrase search");

    // After 2026-04-25 dynamic-note migration the hint lists the actual
    // offending characters from raw_terms (here: '.') and points at both
    // remediations (drop punctuation OR use lineRegex=true) instead of
    // the old hardcoded SqlClient/Blobs example.
    assert!(note.contains("Tip:"),
        "searchModeNote should contain 'Tip:' with actionable advice. Got: {}", note);
    assert!(note.contains("(.)"),
        "searchModeNote should list the offending character '.'. Got: {}", note);
    assert!(note.contains("lineRegex=true"),
        "searchModeNote should mention lineRegex=true alternative. Got: {}", note);
    assert!(note.contains("~100x slower"),
        "searchModeNote should warn about slowdown (~100x slower). Got: {}", note);

    cleanup_tmp(&tmp);
}

/// Block B: phrase consisting only of punctuation has no indexable tokens (tokenize
/// requires alnum sequences of length >= 2). The error message must point to
/// `lineRegex=true` as the correct alternative for matching pure punctuation.
#[test]
fn test_phrase_pure_punctuation_hints_line_regex() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    // Pure punctuation triggers auto-switch to phrase, then collect_phrase_matches
    // sees zero indexable tokens after `tokenize("()", 2)` and returns Err.
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["()"]
    }));
    assert!(result.is_error, "Pure-punctuation phrase should error");
    let msg = &result.content[0].text;
    assert!(msg.contains("no indexable tokens"),
        "error should mention indexable tokens. Got: {}", msg);
    assert!(msg.contains("lineRegex=true"),
        "error should point to lineRegex=true as the alternative. Got: {}", msg);
    assert!(msg.contains("Example:"),
        "error should include a copy-pasteable example. Got: {}", msg);

    cleanup_tmp(&tmp);
}

// ─── Block B': recommendedNextQueries rewrite suggestion (2026-05-06) ───
//
// When the user pastes a punctuated identifier expression, the grep handler
// auto-switches them from substring (fast) to phrase (~100x slower). Since
// 2026-05-06 the response carries an additional `recommendedNextQueries`
// suggestion that re-tokenizes the input into clean identifiers and runs them
// in substring AND mode — a drop-in faster replacement for the SAME intent.
// These tests pin (a) the suggestion appears, (b) tokens are clean, (c)
// `mode="and"` is added only with 2+ tokens, (d) the existing `lineRegex`
// suggestion is preserved as a fallback after the new one, (e) `ext` is
// propagated when the original query carried an extension scope.

/// The full suggestion shape: clean tokens + AND mode + ext propagation +
/// lineRegex fallback, in priority order. Mirrors the user-feedback example
/// `DeleteAsync(IEnumerable<CatalogIndexDocumentBase>` from the May-2026
/// session that drove this change.
#[test]
fn test_recommended_next_queries_emits_clean_tokens_and_mode_for_punctuated_phrase() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["DeleteAsync(IEnumerable<CatalogIndexDocumentBase>"]
    }));
    assert!(!result.is_error, "Punctuated grep must not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let suggestions = output["recommendedNextQueries"].as_array()
        .expect("auto-switched substring queries must carry recommendedNextQueries");
    assert!(suggestions.len() >= 2,
        "expected (clean-tokens-AND, lineRegex) pair at minimum, got: {:?}", suggestions);

    // Suggestion 1 (priority): clean tokens + AND mode.
    let first = &suggestions[0];
    assert_eq!(first["tool"], json!("xray_grep"));
    let first_terms = first["args"]["terms"].as_array()
        .expect("first suggestion must carry terms[]");
    let first_terms: Vec<String> = first_terms.iter()
        .map(|v| v.as_str().expect("each term must be string").to_string())
        .collect();
    assert_eq!(
        first_terms,
        vec!["deleteasync", "ienumerable", "catalogindexdocumentbase"],
        "clean tokens must be lowercased, in source order, deduplicated"
    );
    assert_eq!(first["args"]["mode"], json!("and"),
        "2+ tokens → mode=\"and\" so the agent intersects rather than unions");

    // Suggestion 2 (fallback): lineRegex on the original term.
    let second = &suggestions[1];
    assert_eq!(second["args"]["lineRegex"], json!(true),
        "lineRegex fallback must remain present after the clean-tokens suggestion, \
         for cases where punctuation IS the search intent");

    cleanup_tmp(&tmp);
}

/// When tokenization yields a single surviving identifier, `mode` is omitted
/// (AND vs OR is identical for one term). Keeps the suggestion minimal and
/// avoids surfacing irrelevant knobs that confuse downstream agents.
#[test]
fn test_recommended_next_queries_omits_mode_for_single_token() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    // `@Attribute` tokenizes to a single token "attribute".
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["@Attribute"]
    }));
    assert!(!result.is_error, "single-identifier+punct grep must not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let suggestions = output["recommendedNextQueries"].as_array()
        .expect("auto-switched query must carry recommendedNextQueries");
    let first = &suggestions[0];
    let first_terms: Vec<String> = first["args"]["terms"].as_array()
        .expect("first suggestion must carry terms[]")
        .iter()
        .map(|v| v.as_str().expect("string").to_string())
        .collect();
    assert_eq!(first_terms, vec!["attribute"],
        "single surviving token must be present");
    assert!(first["args"].get("mode").is_none(),
        "single-token suggestion must NOT carry `mode` — AND/OR are identical for 1 term and \
         a stale `mode` would mislead future readers. Got: {}", first["args"]);

    cleanup_tmp(&tmp);
}

/// When the original query carried an `ext` scope, the rewritten suggestion
/// must carry the same scope — otherwise the agent who follows the suggestion
/// gets back a wider result set and is forced to re-add the filter manually.
///
/// Bonus mutation guard: the input `commandType: CommandType.StoredProcedure`
/// tokenizes to `commandtype, commandtype, storedprocedure` BEFORE dedupe.
/// Asserting the exact terms list (with `commandtype` appearing exactly once)
/// also kills the mutation "drop the `HashSet` dedupe in
/// `extract_clean_tokens_from_terms`" — a regression that would otherwise
/// pass through unnoticed because dedupe removes the duplicate silently.
#[test]
fn test_recommended_next_queries_propagates_ext_scope() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["commandType: CommandType.StoredProcedure"],
        "ext": ["cs"],
    }));
    assert!(!result.is_error, "scoped punctuated grep must not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let suggestions = output["recommendedNextQueries"].as_array()
        .expect("auto-switched query must carry recommendedNextQueries");
    let first = &suggestions[0];
    let ext = first["args"]["ext"].as_array()
        .expect("ext scope must be propagated when present in the original query");
    let ext: Vec<String> = ext.iter()
        .map(|v| v.as_str().expect("ext entry must be string").to_string())
        .collect();
    assert_eq!(ext, vec!["cs"],
        "ext filter must round-trip verbatim from the original query");

    // Mutation guard for `extract_clean_tokens_from_terms` dedupe: input
    // contains `commandType` and `CommandType` which both lowercase to
    // `commandtype`. The HashSet dedupe must collapse them to ONE entry; if
    // someone removes the dedupe, the assertion below fails.
    let first_terms: Vec<String> = first["args"]["terms"].as_array()
        .expect("first suggestion must carry terms[]")
        .iter()
        .map(|v| v.as_str().expect("each term must be string").to_string())
        .collect();
    assert_eq!(first_terms, vec!["commandtype", "storedprocedure"],
        "dedupe MUST collapse the two `commandtype` casings to one entry, in source order. \
         Got: {:?}", first_terms);

    cleanup_tmp(&tmp);
}

/// Mutation guard for `tokenize(s, 2)`: if someone changes `min_len` from 2
/// to 1, single-character generic-parameter tokens like `T` and `U` would
/// leak into the suggestion. The asserted output below pins their absence.
/// Input: `GetItem<T>(IEnumerable<U>)` tokenizes (with min_len=1) to
/// `["getitem", "t", "ienumerable", "u"]`; with min_len=2 the single-char
/// noise drops out and we get `["getitem", "ienumerable"]`.
#[test]
fn test_recommended_next_queries_drops_single_char_tokens() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["GetItem<T>(IEnumerable<U>)"]
    }));
    assert!(!result.is_error,
        "generic-signature grep must not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let suggestions = output["recommendedNextQueries"].as_array()
        .expect("auto-switched query must carry recommendedNextQueries");
    let first_terms: Vec<String> = suggestions[0]["args"]["terms"].as_array()
        .expect("first suggestion must carry terms[]")
        .iter()
        .map(|v| v.as_str().expect("each term must be string").to_string())
        .collect();
    assert_eq!(first_terms, vec!["getitem", "ienumerable"],
        "single-character generic-parameter tokens (`T`, `U`) MUST be dropped \
         by `tokenize(_, 2)`. Lowering `min_len` to 1 would inflate this list \
         to `[\"getitem\", \"t\", \"ienumerable\", \"u\"]` and starve the \
         AND-intersection of any narrowing power. Got: {:?}", first_terms);

    cleanup_tmp(&tmp);
}

/// When BOTH the result is partial (capped by `maxResults`) AND the cost
/// class is expensive (auto-switched substring → phrase), the suggestions
/// must come back in this exact priority order:
///
///   1. countOnly  — "first, get exhaustive counts"
///   2. clean tokens + AND  — "then, the fast rewrite"
///   3. lineRegex  — "finally, the punctuation-preserving fallback"
///
/// Mutation guard: any reordering of the three `suggestions.push(...)` calls
/// in `add_grep_next_queries` flips one of the assertions below.
#[test]
fn test_recommended_next_queries_orders_count_first_when_partial_and_expensive() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    // `using System;` carries tokenizer-stripping characters (space and
    // semicolon) so the grep auto-switches substring → phrase (expensive).
    // Both fixture files (Service.cs line 1, Controller.cs line 1) start with
    // this exact phrase, so the result has 2 matching files and `maxResults:
    // 1` forces the partial path. Two surviving clean tokens (`using`,
    // `system`) means the rewrite suggestion gets `mode="and"`, which slot 1
    // pins below.
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["using System;"],
        "maxResults": 1,
    }));
    assert!(!result.is_error,
        "partial+expensive grep must not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Pin the gating preconditions so a future drift in the cost-class /
    // partial-detection logic loudly invalidates this whole test instead of
    // silently passing for the wrong reason.
    assert_eq!(output["resultStatus"]["status"], json!("partial"),
        "precondition: maxResults=1 must produce a partial result so the \
         countOnly suggestion path fires. Got: {}", output["resultStatus"]);
    assert_eq!(output["execution"]["costClass"], json!("expensive"),
        "precondition: punctuated terms must auto-switch to phrase mode and \
         hit costClass=expensive so the clean-tokens path fires. Got: {}",
        output["execution"]);

    let suggestions = output["recommendedNextQueries"].as_array()
        .expect("partial+expensive must carry recommendedNextQueries");
    assert_eq!(suggestions.len(), 3,
        "expected exactly [countOnly, clean-tokens-AND, lineRegex] — got: {:?}",
        suggestions);
    assert_eq!(suggestions[0]["args"]["countOnly"], json!(true),
        "slot 0 MUST be the countOnly suggestion (exhaustive counts come first \
         so the agent doesn't claim completeness on a truncated set). Got: {:?}",
        suggestions[0]);
    assert_eq!(suggestions[1]["args"]["mode"], json!("and"),
        "slot 1 MUST be the clean-tokens AND suggestion (the fast rewrite that \
         replaces the auto-switched phrase). Got: {:?}", suggestions[1]);
    assert_eq!(suggestions[2]["args"]["lineRegex"], json!(true),
        "slot 2 MUST be the lineRegex fallback (last priority — only when \
         punctuation IS the search intent). Got: {:?}", suggestions[2]);

    cleanup_tmp(&tmp);
}

#[test]
fn executable_hints_grep_preserve_scope_and_validate_schema() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let root = crate::canonicalize_test_root(&tmp);
    let request = json!({
        "terms": ["using System;", "Execute("], "mode": "or", "dir": root.to_string_lossy(),
        "file": ["Service.cs", "Controller.cs"], "excludeDir": ["excluded"], "exclude": ["absent"],
        "ext": ["cs"], "maxResults": 1, "showLines": true, "contextLines": 1,
        "autoBalance": false, "maxOccurrencesPerTerm": 3,
    });
    let result = dispatch_tool(&ctx, "xray_grep", &request);
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hints = output["recommendedNextQueries"].as_array().unwrap();
    assert_eq!(hints.len(), 3);
    for (position, hint) in hints.iter().enumerate() {
        let args = &hint["args"];
        super::arg_validation::assert_generated_query("xray_grep", args);
        for key in ["dir", "file", "ext", "excludeDir", "exclude", "maxResults", "contextLines", "autoBalance", "maxOccurrencesPerTerm"] {
            assert_eq!(args[key], request[key], "{key}: {hint}");
        }
        assert!(args.get("semanticsChanged").is_none());
        if position > 0 { assert_eq!(hint["semanticsChanged"], true); }
        let read = dispatch_tool(&ctx, "xray_grep", args);
        assert!(!read.is_error, "{hint}: {}", read.content[0].text);
    }
    assert_eq!(hints[0]["args"]["terms"], request["terms"]);
    assert_eq!(hints[0]["args"]["mode"], "or");
    let schema = super::arg_validation::test_tool_schema("xray_grep");
    let mut wrong = hints[0]["args"].clone();
    wrong["terms"] = json!("using System;");
    assert!(!schema.is_valid(&wrong));
    cleanup_tmp(&tmp);
}

#[test]
fn executable_hints_regex_alternatives_are_not_equivalent() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let request = json!({
        "terms": ["^using$", "^system$"], "regex": true, "mode": "or",
        "file": ["Service.cs", "Controller.cs"], "excludeDir": ["excluded"],
        "exclude": ["absent"], "ext": ["cs"], "maxResults": 1,
    });
    let result = dispatch_tool(&ctx, "xray_grep", &request);
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hints = output["recommendedNextQueries"].as_array().unwrap();
    assert_eq!(hints.len(), 3);
    for hint in hints {
        let args = &hint["args"];
        super::arg_validation::assert_generated_query("xray_grep", args);
        for key in ["terms", "mode", "file", "excludeDir", "exclude", "ext", "maxResults"] {
            assert_eq!(args[key], request[key], "{key}");
        }
        let result = dispatch_tool(&ctx, "xray_grep", args);
        assert!(!result.is_error, "{}", result.content[0].text);
        let result: Value = serde_json::from_str(&result.content[0].text).unwrap();
        if args["countOnly"] == true {
            assert_eq!(args["regex"], true);
        } else {
            assert_eq!(hint["semanticsChanged"], true);
            assert!(args.get("regex").is_none());
            assert_eq!(result["summary"]["totalFiles"], 0, "{hint}: {result}");
        }
    }
    cleanup_tmp(&tmp);
}

/// When the user EXPLICITLY passes `phrase: true`, they have already declared
/// that the punctuation IS the intent. The clean-tokens AND rewrite would be
/// actively wrong for them — it would change the meaning of the query. The
/// gate `requested_mode == "substring"` in `add_grep_next_queries` enforces
/// this; the assertion below pins the absence so a future drift (e.g. the
/// gate gets relaxed to also fire on explicit phrase) does not silently
/// regress the contract.
#[test]
fn test_recommended_next_queries_absent_for_explicit_phrase_mode() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["HttpClientHandler _handler"],
        "phrase": true,
    }));
    assert!(!result.is_error,
        "explicit-phrase grep must not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    // The clean-tokens suggestion is identified by `args.mode == "and"` (no
    // other suggestion shape carries that field). If `recommendedNextQueries`
    // is absent altogether (typical for non-partial / non-expensive paths),
    // the assertion below trivially passes — which is the correct answer.
    if let Some(suggestions) = output["recommendedNextQueries"].as_array() {
        for (idx, suggestion) in suggestions.iter().enumerate() {
            assert_ne!(suggestion["args"]["mode"], json!("and"),
                "explicit `phrase: true` declares the punctuation IS the intent \
                 — the clean-tokens AND rewrite would CHANGE the meaning of \
                 the query and must NOT be suggested. Found at index {}: {:?}",
                idx, suggestion);
        }
    }

    cleanup_tmp(&tmp);
}

/// When the input is pure punctuation (no surviving tokens after tokenize),
/// the rewrite suggestion is omitted gracefully and the existing lineRegex
/// fallback remains — the only sensible answer for that case.
///
/// Note: pure-punctuation queries currently error out earlier (see
/// `test_phrase_pure_punctuation_hints_line_regex`) so we cannot reach the
/// recommendedNextQueries assembly path with a 0-token input via the public
/// handler. This test instead exercises a query whose terms tokenize to >=1
/// identifier (so we DO get suggestions) and checks the lineRegex fallback
/// is the LAST entry, not eclipsed by the new suggestion.
#[test]
fn test_recommended_next_queries_keeps_line_regex_as_last_fallback() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["Foo.Bar"]
    }));
    assert!(!result.is_error, "dotted grep must not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let suggestions = output["recommendedNextQueries"].as_array()
        .expect("auto-switched query must carry recommendedNextQueries");
    let last = suggestions.last().expect("non-empty suggestions");
    assert_eq!(last["args"]["lineRegex"], json!(true),
        "the lineRegex fallback must always be the LAST suggestion so the new \
         clean-tokens suggestion claims priority. Got: {:?}", suggestions);

    cleanup_tmp(&tmp);
}

#[test]
fn test_phrase_missing_underscore_token_hints_alternatives() {
    let (mut ctx, tmp) = make_e2e_substring_ctx();
    ctx.metrics = true;
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["Definitely_NotHere"],
        "phrase": true
    }));
    assert!(!result.is_error, "Missing-token phrase should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let summary = &output["summary"];
    assert_eq!(summary["totalFiles"], 0);

    let detail = &summary["phraseDetail"];
    assert_eq!(detail["tokenCount"], 1);
    let per_token = detail["perToken"].as_array().expect("perToken should be present");
    assert_eq!(per_token.len(), 1);
    assert_eq!(per_token[0]["token"].as_str().unwrap(), "definitely_nothere");
    assert_eq!(per_token[0]["postings"], 0);
    assert_eq!(per_token[0]["passed"], 0);

    let missing = detail["missingTokens"].as_array().expect("missingTokens should be present");
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].as_str().unwrap(), "definitely_nothere");

    let note = summary["searchModeNote"].as_str()
        .expect("searchModeNote should explain the missing index token");
    assert!(note.contains("no postings"),
        "note should explain that the token had no postings. Got: {}", note);
    assert!(note.contains("substring=true"),
        "note should suggest substring=true. Got: {}", note);
    assert!(note.contains("lineRegex=true"),
        "note should suggest lineRegex=true. Got: {}", note);

    cleanup_tmp(&tmp);
}

#[test]
fn test_multi_phrase_missing_token_keeps_phrase_warning() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["Definitely_NotHere", "public class"],
        "phrase": true
    }));
    assert!(!result.is_error, "Multi-phrase search should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let summary = &output["summary"];
    let total = summary["totalFiles"].as_u64().unwrap();
    assert!(total >= 1, "second phrase should still find files, got {}", total);

    let warnings = summary["phraseWarnings"].as_array()
        .expect("missing first phrase should be retained in phraseWarnings");
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0]["phrase"].as_str().unwrap(), "Definitely_NotHere");
    let missing = warnings[0]["missingTokens"].as_array()
        .expect("warning should include missingTokens");
    assert_eq!(missing[0].as_str().unwrap(), "definitely_nothere");
    assert_eq!(warnings[0]["missingTokenCount"], 1);
    assert!(warnings[0].get("perToken").is_none(),
        "phraseWarnings should stay compact and avoid full phraseDetail payload");

    let note = summary["searchModeNote"].as_str()
        .expect("searchModeNote should point at phraseWarnings");
    assert!(note.contains("summary.phraseWarnings"),
        "note should point at phraseWarnings. Got: {}", note);

    cleanup_tmp(&tmp);
}

#[test]
fn test_multi_phrase_missing_token_warnings_are_capped() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let terms = (0..25)
        .map(|i| format!("Definitely_NotHere_{}", i))
        .collect::<Vec<_>>();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": terms,
        "phrase": true
    }));
    assert!(!result.is_error,
        "Capped phrase warnings search should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let summary = &output["summary"];

    let warnings = summary["phraseWarnings"].as_array()
        .expect("phraseWarnings should include capped missing-token warnings");
    assert_eq!(warnings.len(), 20);
    assert_eq!(summary["phraseWarningsOmitted"], 5);
    assert!(warnings.iter().all(|warning| warning.get("perToken").is_none()),
        "phraseWarnings should stay compact even when capped");
    assert!(warnings.iter().all(|warning| warning["missingTokenCount"] == 1));

    cleanup_tmp(&tmp);
}


/// Block B: dynamic searchModeNote — hint must list the actual offending
/// characters from raw_terms, not the old hardcoded SqlClient/Blobs example.
/// Multiple distinct punctuation chars must all show up in deterministic order
/// (BTreeSet<char>) and the hint must point at lineRegex=true as the alternative.
#[test]
fn test_search_mode_note_lists_actual_offending_chars() {
    let (ctx, tmp) = make_e2e_substring_ctx();
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["foo(bar)"]
    }));
    assert!(!result.is_error, "Punctuation term should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let note = output["summary"]["searchModeNote"].as_str()
        .expect("searchModeNote should exist");

    // BTreeSet<char> sorts ASCII codepoints, so '(' (0x28) comes before ')' (0x29).
    assert!(note.contains("(()"),
        "note should list both '(' and ')' in deterministic order. Got: {}", note);
    assert!(note.contains(")"),
        "note should list ')'. Got: {}", note);
    assert!(note.contains("lineRegex=true"),
        "note should mention lineRegex=true alternative. Got: {}", note);
    assert!(!note.contains("SqlClient"),
        "note should no longer carry the obsolete hardcoded SqlClient hint. Got: {}", note);

    cleanup_tmp(&tmp);
}

/// AC-4 differential test: with `lineRegex=true` the literal-trigram
/// prefilter MUST be a pure optimisation — enabling/disabling it on the
/// SAME index, query, and params must produce identical files+lines
/// (only the `summary.literalPrefilter` and timing fields are allowed to
/// differ). This is the safety net for AC-4 step 5: any future change
/// that lets the prefilter drop a real match will trip this test.
///
/// Uses the per-thread `set_line_regex_prefilter_disabled_for_test`
/// switch added in `grep.rs` so we drive the production entry point
/// (`handle_line_regex_search`) twice with different prefilter behaviour
/// without rebuilding params from scratch.
#[test]
fn test_xray_grep_line_regex_large_scan_reports_parallel_path() {
    use std::io::Write;

    let tmp_holder = tempfile::tempdir().unwrap();
    let tmp_dir = crate::canonicalize_test_root(tmp_holder.path());
    let file_count = 520usize;
    for file_index in 0..file_count {
        let mut file_handle = std::fs::File::create(
            tmp_dir.join(format!("class_{:04}.cs", file_index))).unwrap();
        writeln!(file_handle, "public class Class{} {{}}", file_index).unwrap();
        writeln!(file_handle, "// body").unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .with_metrics(true)
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["^public class"],
        "regex": true,
        "lineRegex": true,
        "countOnly": true,
    }));
    assert!(!result.is_error,
        "large lineRegex countOnly scan should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let scan = &output["summary"]["lineRegexScan"];

    assert_eq!(output["summary"]["totalFiles"].as_u64(), Some(file_count as u64),
        "large scan should count every matching file before response truncation; got: {}", output);
    assert_eq!(output["summary"]["totalOccurrences"].as_u64(), Some(file_count as u64),
        "large scan should count every matching line; got: {}", output);
    assert_eq!(scan["matchedFiles"].as_u64(), Some(file_count as u64),
        "lineRegexScan.matchedFiles should stay full-count; got: {}", scan);
    let available_threads = std::thread::available_parallelism()
        .map(|threads| threads.get())
        .unwrap_or(1);
    let expected_worker_threads = available_threads.min(8);
    if expected_worker_threads > 1 {
        assert_eq!(scan["parallelScan"].as_bool(), Some(true),
            "large scan should use bounded parallel workers; got: {}", scan);
    } else {
        assert_eq!(scan["parallelScan"].as_bool(), Some(false),
            "single-worker hosts should stay on the sequential path; got: {}", scan);
    }
    assert_eq!(scan["workerThreads"].as_u64(), Some(expected_worker_threads as u64),
        "large scan should report min(available_parallelism, 8) workers after threshold; got: {}", scan);
    assert!(scan["scanWallMs"].as_u64().is_some(),
        "parallel telemetry should include scanWallMs; got: {}", scan);
    assert!(scan["readSumMs"].as_u64().is_some(),
        "parallel telemetry should include summed read worker time; got: {}", scan);

    cleanup_tmp(&tmp_dir);
}


#[test]
fn test_xray_grep_line_regex_prefilter_differential_parity() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_grep_lineregex_prefilter_diff_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // Three matching files (different content, all carry the trigram "app")
    // and three non-matching files (no "app" trigram, no `App = N`).
    // The pattern `App\s*=\s*\d+` extracts the literal "app" — prefilter
    // SHOULD narrow scope to the matching three. Without prefilter, the
    // scan visits all six but the per-line regex still matches the same
    // three. Files+lines must match between runs.
    let mut f = std::fs::File::create(tmp_dir.join("a.cs")).unwrap();
    writeln!(f, "public const int App = 1;").unwrap();
    writeln!(f, "// no match here").unwrap();
    let mut f = std::fs::File::create(tmp_dir.join("b.cs")).unwrap();
    writeln!(f, "// header").unwrap();
    writeln!(f, "App  =  42  // spaced").unwrap();
    writeln!(f, "App=7").unwrap();
    let mut f = std::fs::File::create(tmp_dir.join("c.cs")).unwrap();
    writeln!(f, "App = 99").unwrap();
    let mut f = std::fs::File::create(tmp_dir.join("d.cs")).unwrap();
    writeln!(f, "public class Foo {{}}").unwrap();
    let mut f = std::fs::File::create(tmp_dir.join("e.cs")).unwrap();
    writeln!(f, "// nothing relevant").unwrap();
    let mut f = std::fs::File::create(tmp_dir.join("f.cs")).unwrap();
    writeln!(f, "int x = 12345;").unwrap();

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .with_metrics(true)
        .build();

    let query = json!({
        "terms": [r"App\s*=\s*\d+"],
        "regex": true,
        "lineRegex": true,
    });

    // Run 1: prefilter ENABLED (production default).
    super::grep::set_line_regex_prefilter_disabled_for_test(false);
    let r_on = dispatch_tool(&ctx, "xray_grep", &query);
    assert!(!r_on.is_error,
        "prefilter-on lineRegex run should not error: {}", r_on.content[0].text);
    let out_on: Value = serde_json::from_str(&r_on.content[0].text).unwrap();

    // Run 2: prefilter DISABLED (control).
    super::grep::set_line_regex_prefilter_disabled_for_test(true);
    let r_off = dispatch_tool(&ctx, "xray_grep", &query);
    // Always reset the toggle, even if the second assert fires later, to
    // avoid leaking the override into sibling tests on the same thread.
    super::grep::set_line_regex_prefilter_disabled_for_test(false);
    assert!(!r_off.is_error,
        "prefilter-off lineRegex run should not error: {}", r_off.content[0].text);
    let out_off: Value = serde_json::from_str(&r_off.content[0].text).unwrap();

    for response_text in [&r_on.content[0].text, &r_off.content[0].text] {
        assert!(!response_text.contains("__xray_line_regex_perf_hint_placeholder__"),
            "lineRegex response must not leak perfHint placeholder: {}", response_text);
    }

    let scan_on = &out_on["summary"]["lineRegexScan"];
    let scan_off = &out_off["summary"]["lineRegexScan"];
    assert!(scan_on.is_object(),
        "prefilter-on lineRegex summary should include lineRegexScan; got: {}", out_on["summary"]);
    assert!(scan_off.is_object(),
        "prefilter-off lineRegex summary should include lineRegexScan; got: {}", out_off["summary"]);

    fn assert_line_regex_scan_schema(scan: &Value) {
        let expected_keys = [
            "compileMs",
            "literalPrefilterMs",
            "scopeCountMs",
            "scanMs",
            "workerThreads",
            "scanWallMs",
            "readMs",
            "readSumMs",
            "wholeFilePrecheckMs",
            "wholeFilePrecheckSumMs",
            "lineEvalMs",
            "lineEvalSumMs",
            "candidateFilterMs",
            "scopeFilterMs",
            "matchBookkeepingMs",
            "matchBookkeepingSumMs",
            "mergeMs",
            "sortDedupMs",
            "rankTruncateMs",
            "responseBuildMs",
            "responseFinalizeMs",
            "scanResidualMs",
            "filesVisited",
            "filesSkippedByPrefilter",
            "filesSkippedByScope",
            "filesRead",
            "bytesRead",
            "wholeFilePrecheckFiles",
            "wholeFilePrecheckMatchedFiles",
            "lineEvalFiles",
            "lineEvalLines",
            "matchedFiles",
        ];
        for key in expected_keys {
            assert!(scan[key].as_u64().is_some(),
                "lineRegexScan.{} should be a numeric field; got scan={}", key, scan);
        }
        assert!(scan["parallelScan"].as_bool().is_some(),
            "lineRegexScan.parallelScan should be a boolean field; got scan={}", scan);
        assert_ne!(scan["responseFinalizeMs"].as_u64(), Some(9_999_999_999_999),
            "lineRegexScan.responseFinalizeMs placeholder must not be emitted; got scan={}", scan);
    }

    assert_line_regex_scan_schema(scan_on);
    assert_line_regex_scan_schema(scan_off);

    assert_eq!(scan_on["parallelScan"].as_bool(), Some(false),
        "small prefilter-on scan should stay sequential; got: {}", scan_on);
    assert_eq!(scan_off["parallelScan"].as_bool(), Some(false),
        "small prefilter-off scan should stay sequential; got: {}", scan_off);

    assert!(scan_on["filesSkippedByPrefilter"].as_u64().unwrap_or(0) > 0,
        "prefilter-on scan should skip files before disk reads; got: {}", scan_on);
    assert_eq!(scan_off["filesSkippedByPrefilter"].as_u64(), Some(0),
        "prefilter-off scan must not skip files by prefilter; got: {}", scan_off);
    assert!(scan_on["filesRead"].as_u64().unwrap_or(u64::MAX)
        < scan_off["filesRead"].as_u64().unwrap_or(0),
        "prefilter-on should read fewer files than disabled control; on={}, off={}",
        scan_on, scan_off);
    assert_eq!(scan_on["wholeFilePrecheckFiles"].as_u64(), scan_on["filesRead"].as_u64(),
        "whole-file precheck should run once per read file; got: {}", scan_on);
    assert_eq!(scan_off["wholeFilePrecheckFiles"].as_u64(), scan_off["filesRead"].as_u64(),
        "whole-file precheck should run once per read file; got: {}", scan_off);
    assert_eq!(scan_on["matchedFiles"].as_u64(), Some(3),
        "prefilter-on telemetry should report three final matched files; got: {}", scan_on);
    assert_eq!(scan_off["matchedFiles"].as_u64(), Some(3),
        "prefilter-off telemetry should report three final matched files; got: {}", scan_off);

    let count_query = json!({
        "terms": [r"App\s*=\s*\d+"],
        "regex": true,
        "lineRegex": true,
        "countOnly": true,
    });
    let r_count = dispatch_tool(&ctx, "xray_grep", &count_query);
    assert!(!r_count.is_error,
        "countOnly lineRegex run should not error: {}", r_count.content[0].text);
    let out_count: Value = serde_json::from_str(&r_count.content[0].text).unwrap();

    assert!(!r_count.content[0].text.contains("__xray_line_regex_perf_hint_placeholder__"),
        "countOnly lineRegex response must not leak perfHint placeholder: {}", r_count.content[0].text);

    assert!(out_count.get("files").is_none(), "countOnly response should omit files: {}", out_count);
    assert!(out_count["summary"]["lineRegexScan"].is_object(),
        "countOnly lineRegex summary should include lineRegexScan; got: {}", out_count["summary"]);
    assert_eq!(out_count["summary"]["lineRegexScan"]["matchedFiles"].as_u64(), Some(3),
        "countOnly telemetry should report final matched files; got: {}",
        out_count["summary"]["lineRegexScan"]);
    assert_line_regex_scan_schema(&out_count["summary"]["lineRegexScan"]);

    let capped_query = json!({
        "terms": [r"App\s*=\s*\d+"],
        "regex": true,
        "lineRegex": true,
        "maxResults": 2,
    });
    let r_capped = dispatch_tool(&ctx, "xray_grep", &capped_query);
    assert!(!r_capped.is_error,
        "maxResults lineRegex run should not error: {}", r_capped.content[0].text);
    let out_capped: Value = serde_json::from_str(&r_capped.content[0].text).unwrap();
    assert_eq!(out_capped["files"].as_array().map(|files| files.len()), Some(2),
        "maxResults should cap emitted files but not summary counts; got: {}", out_capped);
    assert_eq!(out_capped["summary"]["totalFiles"].as_u64(), Some(3),
        "lineRegex summary.totalFiles should stay full-count before maxResults truncation; got: {}",
        out_capped["summary"]);
    assert_eq!(out_capped["summary"]["lineRegexScan"]["matchedFiles"].as_u64(), Some(3),
        "lineRegexScan.matchedFiles should stay full-count before maxResults truncation; got: {}",
        out_capped["summary"]["lineRegexScan"]);
    assert_line_regex_scan_schema(&out_capped["summary"]["lineRegexScan"]);

    let capped_count_query = json!({
        "terms": [r"App\s*=\s*\d+"],
        "regex": true,
        "lineRegex": true,
        "countOnly": true,
        "maxResults": 2,
    });
    let r_capped_count = dispatch_tool(&ctx, "xray_grep", &capped_count_query);
    assert!(!r_capped_count.is_error,
        "countOnly maxResults lineRegex run should not error: {}", r_capped_count.content[0].text);
    let out_capped_count: Value = serde_json::from_str(&r_capped_count.content[0].text).unwrap();
    assert!(out_capped_count.get("files").is_none(),
        "countOnly capped response should omit files: {}", out_capped_count);
    assert_eq!(out_capped_count["summary"]["totalFiles"].as_u64(), Some(3),
        "countOnly lineRegex summary.totalFiles should stay full-count with maxResults; got: {}",
        out_capped_count["summary"]);
    assert_eq!(out_capped_count["summary"]["lineRegexScan"]["matchedFiles"].as_u64(), Some(3),
        "countOnly lineRegexScan.matchedFiles should stay full-count with maxResults; got: {}",
        out_capped_count["summary"]["lineRegexScan"]);
    assert_line_regex_scan_schema(&out_capped_count["summary"]["lineRegexScan"]);

    // Normalize: extract (basename, lines) pairs sorted by basename so the
    // diff oracle is independent of internal sort order, absolute path,
    // searchElapsedMs, perfHint copy, and literalPrefilter shape.
    fn normalize(out: &Value) -> Vec<(String, Vec<u64>)> {
        let mut pairs: Vec<(String, Vec<u64>)> = out["files"].as_array().unwrap_or(&vec![])
            .iter()
            .map(|f| {
                let path = f["path"].as_str().unwrap_or("").to_string();
                let basename = std::path::Path::new(&path)
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or(path);
                let mut lines: Vec<u64> = f["lines"].as_array().unwrap_or(&vec![])
                    .iter().filter_map(|v| v.as_u64()).collect();
                lines.sort();
                (basename, lines)
            })
            .collect();
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        pairs
    }

    let on_norm = normalize(&out_on);
    let off_norm = normalize(&out_off);
    assert_eq!(on_norm, off_norm,
        "prefilter must be a pure optimisation: files+lines differ between runs.\n\
         prefilter-on:  {:?}\n\
         prefilter-off: {:?}", on_norm, off_norm);

    // Sanity: the test fixture must actually reach 3 matching files (a, b, c).
    let on_basenames: Vec<&str> = on_norm.iter().map(|(b, _)| b.as_str()).collect();
    assert!(on_basenames.contains(&"a.cs"),
        "a.cs should match `App\\s*=\\s*\\d+`; got {:?}", on_basenames);
    assert!(on_basenames.contains(&"b.cs"),
        "b.cs should match; got {:?}", on_basenames);
    assert!(on_basenames.contains(&"c.cs"),
        "c.cs should match; got {:?}", on_basenames);
    assert!(!on_basenames.contains(&"d.cs"),
        "d.cs has no `App = N`; got {:?}", on_basenames);

    // Sanity: prefilter-on response carries `literalPrefilter.used: true`,
    // prefilter-off response either omits the field or sets `used: false`.
    let on_used = out_on["summary"]["literalPrefilter"]["used"].as_bool();
    assert_eq!(on_used, Some(true),
        "prefilter-on summary should report literalPrefilter.used=true; got: {}",
        out_on["summary"]["literalPrefilter"]);
    let off_used = out_off["summary"]["literalPrefilter"]["used"].as_bool();
    assert!(matches!(off_used, None | Some(false)),
        "prefilter-off summary should NOT report literalPrefilter.used=true; got: {}",
        out_off["summary"]["literalPrefilter"]);

    cleanup_tmp(&tmp_dir);
}

/// AC-4 integration: OR-mode lineRegex with two prefilterable patterns must
/// UNION the per-pattern candidate sets — a file matching ONLY one pattern
/// is still returned, and `literalPrefilter.used=true`.
#[test]
fn test_xray_grep_line_regex_prefilter_or_mode_unions_candidates() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_grep_lineregex_prefilter_or_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let mut f = std::fs::File::create(tmp_dir.join("alpha.cs")).unwrap();
    writeln!(f, "public const string AlphaBeta = \"x\";").unwrap();
    let mut f = std::fs::File::create(tmp_dir.join("gamma.cs")).unwrap();
    writeln!(f, "public const string GammaDelta = \"y\";").unwrap();
    let mut f = std::fs::File::create(tmp_dir.join("both.cs")).unwrap();
    writeln!(f, "AlphaBeta = 1").unwrap();
    writeln!(f, "GammaDelta = 2").unwrap();
    let mut f = std::fs::File::create(tmp_dir.join("none.cs")).unwrap();
    writeln!(f, "int unrelated = 0;").unwrap();
    // Six extra noise files so the candidate ratio (3 matching / 10 total = 30%)
    // stays below the 50% short-circuit threshold; otherwise the prefilter
    // bails to full scan and `used` reads false.
    for i in 0..6 {
        let mut nf = std::fs::File::create(
            tmp_dir.join(format!("noise{}.cs", i))).unwrap();
        writeln!(nf, "int unrelated_{} = {};", i, i).unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .with_metrics(true)
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [r"AlphaBeta\s*=", r"GammaDelta\s*="],
        "regex": true,
        "lineRegex": true,
    }));
    assert!(!result.is_error,
        "OR-mode lineRegex should not error: {}", result.content[0].text);
    let out: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let basenames: Vec<String> = out["files"].as_array().unwrap().iter()
        .map(|f| std::path::Path::new(f["path"].as_str().unwrap())
            .file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(basenames.contains(&"alpha.cs".to_string()),
        "alpha.cs must be in OR result; got {:?}", basenames);
    assert!(basenames.contains(&"gamma.cs".to_string()),
        "gamma.cs must be in OR result; got {:?}", basenames);
    assert!(basenames.contains(&"both.cs".to_string()),
        "both.cs must be in OR result; got {:?}", basenames);
    assert!(!basenames.contains(&"none.cs".to_string()),
        "none.cs must NOT be in OR result; got {:?}", basenames);

    let prefilter = &out["summary"]["literalPrefilter"];
    assert_eq!(prefilter["used"].as_bool(), Some(true),
        "OR-mode with two prefilterable patterns should engage the prefilter; got {}", prefilter);

    cleanup_tmp(&tmp_dir);
}

/// AC-4 integration: AND-mode lineRegex INTERSECTS per-pattern candidate sets.
#[test]
fn test_xray_grep_line_regex_prefilter_and_mode_intersects_candidates() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_grep_lineregex_prefilter_and_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let mut f = std::fs::File::create(tmp_dir.join("alpha_only.cs")).unwrap();
    writeln!(f, "AlphaBeta = 1").unwrap();
    let mut f = std::fs::File::create(tmp_dir.join("gamma_only.cs")).unwrap();
    writeln!(f, "GammaDelta = 2").unwrap();
    let mut f = std::fs::File::create(tmp_dir.join("both.cs")).unwrap();
    writeln!(f, "AlphaBeta = 1").unwrap();
    writeln!(f, "GammaDelta = 2").unwrap();

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .with_metrics(true)
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [r"AlphaBeta\s*=", r"GammaDelta\s*="],
        "regex": true,
        "lineRegex": true,
        "mode": "and",
    }));
    assert!(!result.is_error,
        "AND-mode lineRegex should not error: {}", result.content[0].text);
    let out: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let basenames: Vec<String> = out["files"].as_array().unwrap().iter()
        .map(|f| std::path::Path::new(f["path"].as_str().unwrap())
            .file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(basenames, vec!["both.cs".to_string()],
        "AND-mode must return ONLY both.cs; got {:?}", basenames);

    let prefilter = &out["summary"]["literalPrefilter"];
    assert_eq!(prefilter["used"].as_bool(), Some(true),
        "AND-mode with two prefilterable patterns should engage the prefilter; got {}", prefilter);
    let mode = out["summary"]["searchMode"].as_str().unwrap_or("");
    assert_eq!(mode, "lineRegex-and",
        "summary.searchMode should reflect AND composition; got {}", mode);

    cleanup_tmp(&tmp_dir);
}

/// AC-4 integration: short-circuit when candidate ratio > 50% of the index.
#[test]
fn test_xray_grep_line_regex_prefilter_short_circuit_when_too_broad() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_grep_lineregex_prefilter_sc_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // Six files, every one carries the trigram "shared" — prefilter would
    // narrow to 6/6 (100%), trip the >50% guard, fall back to full scan.
    for i in 0..6 {
        let mut f = std::fs::File::create(
            tmp_dir.join(format!("file{}.cs", i))).unwrap();
        writeln!(f, "// shared header tag").unwrap();
        if i == 0 {
            writeln!(f, "shared = 12345").unwrap();
        } else {
            writeln!(f, "shared = noop").unwrap();
        }
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .with_metrics(true)
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [r"shared\s*=\s*\d+"],
        "regex": true,
        "lineRegex": true,
    }));
    assert!(!result.is_error,
        "short-circuit lineRegex should not error: {}", result.content[0].text);
    let out: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let basenames: Vec<String> = out["files"].as_array().unwrap().iter()
        .map(|f| std::path::Path::new(f["path"].as_str().unwrap())
            .file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(basenames, vec!["file0.cs".to_string()],
        "short-circuit must still surface the real match; got {:?}", basenames);

    let prefilter = &out["summary"]["literalPrefilter"];
    assert_eq!(prefilter["used"].as_bool(), Some(false),
        "short-circuited prefilter must report used=false; got {}", prefilter);
    assert_eq!(prefilter["shortCircuited"].as_bool(), Some(true),
        "short-circuit branch must set shortCircuited=true; got {}", prefilter);
    let reason = prefilter["reason"].as_str().unwrap_or("");
    assert!(reason.contains("candidate set covers"),
        "short-circuit reason must explain ratio; got {:?}", reason);
    assert!(reason.contains("%"),
        "short-circuit reason must include the threshold percent; got {:?}", reason);

    let scan = &out["summary"]["lineRegexScan"];
    assert!(scan.is_object(),
        "lineRegex summary should include scan telemetry; got: {}", out["summary"]);
    assert_eq!(scan["filesSkippedByPrefilter"].as_u64(), Some(0),
        "short-circuited prefilter should fall back to full scan; got: {}", scan);
    assert_eq!(scan["filesRead"].as_u64(), Some(6),
        "short-circuited scan should read all six files; got: {}", scan);
    assert_eq!(scan["matchedFiles"].as_u64(), Some(1),
        "short-circuited scan should report one final matched file; got: {}", scan);

    cleanup_tmp(&tmp_dir);
}

/// Metric-heavy lineRegex diagnostics stay opt-in.
#[test]
fn test_xray_grep_line_regex_omits_metrics_by_default() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_grep_lineregex_prefilter_field_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let mut f = std::fs::File::create(tmp_dir.join("only.cs")).unwrap();
    writeln!(f, "int x = 12345;").unwrap();

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .build();

    // `\d+` alone has no extractable literal — prefilter cannot help.
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [r"\d+"],
        "regex": true,
        "lineRegex": true,
    }));
    assert!(!result.is_error,
        "unprefilterable lineRegex should not error: {}", result.content[0].text);
    let out: Value = serde_json::from_str(&result.content[0].text).unwrap();

    for field in [
        "indexFiles",
        "indexTokens",
        "searchTimeMs",
        "indexLoadTimeMs",
        "lineRegexScan",
        "literalPrefilter",
        "queryMs",
        "waitForTrigramMs",
        "trigramBuildMs",
    ] {
        assert!(out["summary"].get(field).is_none(),
            "summary.{field} must be omitted without --metrics; got {}", out["summary"]);
    }
    assert!(out["summary"]["scope"].get("resolutionMs").is_none());
    assert_eq!(out["summary"]["totalFiles"], 1);
    assert_eq!(out["summary"]["totalOccurrences"], 1);
    assert_eq!(out["execution"]["filesScanned"], 1);
    assert_eq!(out["execution"]["filesConsidered"], 1);

    cleanup_tmp(&tmp_dir);
}


/// Indexes `files`, runs each `lineRegex` pattern with and without the
/// prefilter, and checks both totals against a plain per-line regex. Returns
/// the summaries of the prefiltered runs.
fn line_regex_summaries_match_plain_scan(files: &[(String, String)], patterns: &[&str]) -> Vec<Value> {
    let tmp_holder = tempfile::tempdir().unwrap();
    let tmp_dir = crate::canonicalize_test_root(tmp_holder.path());
    for (name, body) in files {
        std::fs::write(tmp_dir.join(name), body).unwrap();
    }
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    assert_eq!(content_index.files.len(), files.len());
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .with_metrics(true)
        .build();
    let run = |pattern: &str, disabled: bool| -> Value {
        super::grep::set_line_regex_prefilter_disabled_for_test(disabled);
        let result = dispatch_tool(&ctx, "xray_grep", &json!({
            "terms": [pattern], "regex": true, "lineRegex": true, "countOnly": true,
        }));
        super::grep::set_line_regex_prefilter_disabled_for_test(false);
        assert!(!result.is_error, "{pattern}: {}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        output["summary"].clone()
    };

    patterns.iter().map(|&pattern| {
        let regex = regex::RegexBuilder::new(pattern).multi_line(true).crlf(true).build().unwrap();
        let matches: Vec<usize> = files.iter()
            .map(|(_, body)| body.lines().filter(|line| regex.is_match(line)).count())
            .filter(|&count| count > 0)
            .collect();
        assert!(!matches.is_empty(), "{pattern} must match something");
        for disabled in [true, false] {
            let summary = run(pattern, disabled);
            assert_eq!(
                (summary["totalFiles"].as_u64(), summary["totalOccurrences"].as_u64()),
                (Some(matches.len() as u64), Some(matches.iter().sum::<usize>() as u64)),
                "{pattern}, prefilter disabled: {disabled}, summary: {summary}");
            if !disabled {
                return summary;
            }
        }
        unreachable!()
    }).collect()
}

#[test]
fn test_line_regex_prefilter_uses_words_after_the_start_of_the_pattern() {
    let mut files: Vec<(String, String)> = [
        "x(); // TODO: a", "//hack b", "//\tFixMe", "var todo = 1;", "// TODOS",
    ].iter().enumerate().map(|(i, line)| (format!("case{i}.cs"), format!("{line}\r\n"))).collect();
    files.extend((0..15).map(|i| (format!("noise{i}.cs"), "// nothing here\r\n".to_string())));

    let summary = &line_regex_summaries_match_plain_scan(
        &files, &[r"(?i)//\s*(TODO|HACK|FIXME)\b"])[0];

    assert_eq!(summary["totalFiles"], 3);
    assert_eq!(summary["literalPrefilter"]["used"], true, "{summary}");
    assert_eq!(summary["literalPrefilter"]["candidateFiles"], 5);
    assert_eq!(summary["lineRegexScan"]["filesRead"], 5);
}

/// Each pair is a pattern and a line it matches, chosen so that a plausible
/// extraction mistake (treating an optional part as required, joining words
/// across a separator, missing a case variant, ...) would skip that file.
#[test]
fn test_line_regex_prefilter_never_drops_a_match() {
    let many_words = (0..400).map(|i| format!("many{i:03}")).collect::<Vec<_>>().join("|");
    let cases: Vec<(&str, &str)> = vec![
        (r"(TODO)?\s*=\s*5", "= 5"),
        (r"//\s*(TODO|HACK|\W+)$", "// !!!"),
        (r"@(TODO|FI)\b", "@FI"),
        (r"foo\s*bar", "foobar"),
        (r"foo\s*bar", "foo bar"),
        (r"=fo(?:o|-)bar", "=fo-bar"),
        (r"=pre[a-z-]fix", "=pre-fix"),
        (r"(?i)=kelvin", "=\u{212A}elvin"),
        (r"(?i)=task", "=ta\u{17F}k"),
        ("\u{130}stanbul", "\u{130}stanbul"),
        ("(?i)\u{B5}sec", "\u{3BC}SEC"),
        ("(?i)=\u{432}\u{43E}\u{434}\u{430}", "=\u{1C80}\u{43E}\u{434}\u{430}"),
        ("cafe\u{301}s", "cafe\u{301}s"),
        (r"zed\wbar", "zed\u{301}bar"),
        (r"(?-i)=(?i)Foo(?-i)BAR", "=fOOBAR"),
        (r"(?i-u)=task", "=TASK"),
        (r"(?x) = TO DO # HACK", "=TODO"),
        (r"num\b", "num\u{B2}"),
        (r"crlfword$", "x crlfword"),
        ("\u{39F}\u{394}\u{39F}\u{3A3}", "\u{39F}\u{394}\u{39F}\u{3A3}"),
        ("\u{39F}\u{394}\u{39F}\u{3A3}", "\u{39F}\u{394}\u{39F}\u{3A3}\u{391}"),
        (&many_words, "many399"),
    ];
    let mut files: Vec<(String, String)> = cases.iter().enumerate()
        .map(|(i, (_, line))| (format!("case{i}.cs"), format!("// header\r\n{line}\r\n")))
        .collect();
    files.extend((0..30).map(|i| (format!("noise{i}.cs"), "// nothing here\r\n".to_string())));
    let patterns: Vec<&str> = cases.iter().map(|(pattern, _)| *pattern).collect();

    let summaries = line_regex_summaries_match_plain_scan(&files, &patterns);

    // Otherwise the comparison would mostly be of two full scans.
    let used = summaries.iter()
        .filter(|summary| summary["literalPrefilter"]["used"] == true).count();
    assert!(used * 2 > cases.len(), "prefilter ran for only {used} of {} patterns", cases.len());
}

#[test]
fn test_line_regex_prefilter_skips_words_that_cost_more_than_the_scan() {
    let words = |prefix: &str, file: usize, count: usize| -> String {
        (0..count).map(|i| format!("{prefix}{file}x{i}\n")).collect()
    };
    let mut files: Vec<(String, String)> = (0..4)
        .map(|i| (format!("common{i}.cs"), words("get", i, 9_000) + &words("zed", i, 2_500)))
        .collect();
    files.push(("rare.cs".to_string(), "getItem scanplan\n".to_string()));
    files.extend((0..10).map(|i| (format!("noise{i}.cs"), "// nothing here\n".to_string())));

    let summaries = line_regex_summaries_match_plain_scan(
        &files, &[r"^get\w+", r"^get\w+\s+scanplan", r"^zed\w+", r"scanplan|get\w+"]);
    let prefilter = |i: usize| &summaries[i]["literalPrefilter"];

    // 36,000 tokens contain `get`, which is over the limit for 15 files.
    assert_eq!(prefilter(0)["used"], false, "{}", prefilter(0));
    assert_eq!(prefilter(0)["reason"],
        "required words are too common to look up for 15 files in scope");
    // The rare word alone still narrows the search.
    assert_eq!(prefilter(1)["used"], true, "{}", prefilter(1));
    assert_eq!(prefilter(1)["candidateFiles"], 1);
    // 10,000 tokens fit the limit and are looked up on several threads.
    assert_eq!(prefilter(2)["used"], true, "{}", prefilter(2));
    assert_eq!(prefilter(2)["candidateFiles"], 4);
    // Looking up only the rare alternative would lose the files with `get`.
    assert_eq!(prefilter(3)["used"], false, "{}", prefilter(3));
}

/// Distributivity proof: prefilter candidate set is identical between
/// `terms=["A|B"]` (single OR'd regex) and `terms=["A", "B"]` (split,
/// OR mode). This pins the structural property that PR #222's
/// alternation-split advisory misses: in our pipeline
/// `compute_literal_prefilter` is *distributive* over top-level OR.
///
/// For one term "A|B":
///   `required_fragments` returns `a OR b`,
///   pattern_set = posting(a) UNION posting(b).
///
/// For two terms `["A", "B"]` in OR mode:
///   pat_set_1 = posting(a), pat_set_2 = posting(b),
///   combined = posting(a) UNION posting(b).
///
/// Therefore `candidateFiles` MUST be equal. The advisory's central
/// claim — "splitting lets each branch be analysed independently,
/// often yielding a much more selective fragment set" — is false in
/// our implementation: the branches *already are* analysed
/// independently inside the single-term path.
///
/// If this test ever fails, either (a) the prefilter composition
/// changed (good — review whether the advisory becomes valid), or
/// (b) extractor behaviour drifted between regex-syntax versions for
/// pure-literal alternations (unlikely but worth a CHANGELOG note).
#[test]
fn test_xray_grep_prefilter_distributive_over_top_level_or_pure_literal() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_grep_prefilter_distrib_pure_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // Six files — the advisory implies split should narrow more than
    // the single OR'd term. Distributivity says it cannot.
    //   2 files contain "AlphaOne" only         -> posting("alpha") = {0,1}
    //   2 files contain "BetaTwo" only          -> posting("beta")  = {2,3}
    //   2 files contain neither (noise)         -> not in either posting
    for (i, body) in [
        "AlphaOne",
        "AlphaOne and more text",
        "BetaTwo",
        "BetaTwo and more text",
        "GammaThree",
        "DeltaFour",
    ].iter().enumerate() {
        let mut f = std::fs::File::create(tmp_dir.join(format!("f{i}.cs"))).unwrap();
        writeln!(f, "{}", body).unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .with_metrics(true)
        .build();

    // Form A: single OR'd term.
    let result_a = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [r"AlphaOne|BetaTwo"],
        "regex": true,
        "lineRegex": true,
    }));
    assert!(!result_a.is_error,
        "single OR'd term lineRegex should not error: {}", result_a.content[0].text);
    let out_a: Value = serde_json::from_str(&result_a.content[0].text).unwrap();
    let prefilter_a = &out_a["summary"]["literalPrefilter"];
    let candidate_a = prefilter_a["candidateFiles"].as_u64()
        .expect("candidateFiles must be present");
    let fragments_a: Vec<String> = prefilter_a["extractedFragments"]
        .as_array().unwrap().iter()
        .map(|v| v.as_str().unwrap().to_string()).collect();

    // Form B: split, OR mode.
    let result_b = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [r"AlphaOne", r"BetaTwo"],
        "regex": true,
        "lineRegex": true,
        "mode": "or",
    }));
    assert!(!result_b.is_error,
        "split lineRegex (OR mode) should not error: {}", result_b.content[0].text);
    let out_b: Value = serde_json::from_str(&result_b.content[0].text).unwrap();
    let prefilter_b = &out_b["summary"]["literalPrefilter"];
    let candidate_b = prefilter_b["candidateFiles"].as_u64()
        .expect("candidateFiles must be present");
    let fragments_b: Vec<String> = prefilter_b["extractedFragments"]
        .as_array().unwrap().iter()
        .map(|v| v.as_str().unwrap().to_string()).collect();

    // The core distributivity assertion. If this fails, PR #222's
    // advisory premise might become valid — re-evaluate.
    assert_eq!(
        candidate_a, candidate_b,
        "prefilter is distributive over top-level OR for pure-literal \
         alternations: single term `AlphaOne|BetaTwo` must yield the same \
         candidateFiles as split `[AlphaOne, BetaTwo]`. \
         Got A.candidateFiles={} B.candidateFiles={}. \
         A.fragments={:?} B.fragments={:?}. \
         A.literalPrefilter={} B.literalPrefilter={}",
        candidate_a, candidate_b, fragments_a, fragments_b,
        prefilter_a, prefilter_b,
    );

    // Same fragments, regardless of which form was used (modulo order).
    let mut fa = fragments_a.clone(); fa.sort();
    let mut fb = fragments_b.clone(); fb.sort();
    assert_eq!(
        fa, fb,
        "extractedFragments must be identical (modulo order) between A and B; \
         splitting does not unlock new selectivity. A={:?} B={:?}",
        fragments_a, fragments_b,
    );

    // Sanity: the prefilter is meaningfully active (non-zero, not all 6).
    assert!(
        candidate_a > 0 && candidate_a < 6,
        "sanity: prefilter must narrow some files but not all of the 6; got {}",
        candidate_a
    );

    cleanup_tmp(&tmp_dir);
}

/// Same distributivity property for `.*`-bearing alternations
/// (the canonical "OrgApp.*TypeId|App.*TypeId\\s*=\\s*\\d" shape from
/// the live Shared cross-validation, miniaturised). Each branch keeps
/// the words on both sides of `.*`, in either form, so the candidate set
/// is again equal.
/// This second test pins the *measured* root cause of why the
/// advisory's "~45x" promise materialised only when the user
/// non-semantically-equivalent rewrite dropped `.*` from one branch.
#[test]
fn test_xray_grep_prefilter_distributive_over_top_level_or_dotstar_blocked() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_grep_prefilter_distrib_dotstar_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // Files that contain `app` or `orgapp` together with `typeid` (the words
    // the extractor derives for `App.*TypeId` / `OrgApp.*TypeId`),
    // plus noise that should be filtered out.
    for (i, body) in [
        "public class AppFooTypeId = 1;",
        "OrgAppBar.TypeId = 2;",
        "AppQuxTypeId = 3;",
        "OrgAppQuux.TypeId = 4;",
        "GammaThree noise",
        "DeltaFour noise",
    ].iter().enumerate() {
        let mut f = std::fs::File::create(tmp_dir.join(format!("f{i}.cs"))).unwrap();
        writeln!(f, "{}", body).unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .with_metrics(true)
        .build();

    let result_a = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [r"OrgApp.*TypeId|App.*TypeId\s*=\s*\d"],
        "regex": true,
        "lineRegex": true,
    }));
    assert!(!result_a.is_error,
        "single OR'd .*-bearing term lineRegex should not error: {}", result_a.content[0].text);
    let out_a: Value = serde_json::from_str(&result_a.content[0].text).unwrap();
    let prefilter_a = &out_a["summary"]["literalPrefilter"];
    let candidate_a = prefilter_a["candidateFiles"].as_u64().unwrap();
    let fragments_a: Vec<String> = prefilter_a["extractedFragments"]
        .as_array().unwrap().iter()
        .map(|v| v.as_str().unwrap().to_string()).collect();

    let result_b = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [r"OrgApp.*TypeId", r"App.*TypeId\s*=\s*\d"],
        "regex": true,
        "lineRegex": true,
        "mode": "or",
    }));
    assert!(!result_b.is_error,
        "split .*-bearing terms (OR mode) should not error: {}", result_b.content[0].text);
    let out_b: Value = serde_json::from_str(&result_b.content[0].text).unwrap();
    let prefilter_b = &out_b["summary"]["literalPrefilter"];
    let candidate_b = prefilter_b["candidateFiles"].as_u64().unwrap();
    let fragments_b: Vec<String> = prefilter_b["extractedFragments"]
        .as_array().unwrap().iter()
        .map(|v| v.as_str().unwrap().to_string()).collect();

    assert_eq!(
        candidate_a, candidate_b,
        "prefilter is distributive even for `.*`-bearing branches: \
         single OR'd term must yield same candidateFiles as split. \
         A.candidateFiles={} B.candidateFiles={}. \
         A.fragments={:?} B.fragments={:?}. \
         This is the structural reason the live measurement on Shared \
         (2026-04-26) showed 22581 candidates for both forms; \
         the ~45x speedup the advisory implied was reachable only by \
         dropping `.*` from one branch (semantics-changing).",
        candidate_a, candidate_b, fragments_a, fragments_b,
    );

    let mut fa = fragments_a.clone(); fa.sort();
    let mut fb = fragments_b.clone(); fb.sort();
    assert_eq!(
        fa, fb,
        "extractedFragments must be identical: both forms require the \
         same words around `.*`. A={:?} B={:?}",
        fragments_a, fragments_b,
    );

    cleanup_tmp(&tmp_dir);
}



/// Scope-aware counters: when the query is scoped via `dir=`, the response
/// must surface BOTH the global `candidateFiles`/`totalFiles` (computed by the
/// trigram prefilter against the whole indexed corpus) AND the scope-aware
/// counters `candidateFilesAfterScope`/`totalFilesAfterScope` so callers can
/// distinguish "prefilter narrowed" from "scope narrowed". This is the
/// observability gap that motivated the alternation-split advisory revert
/// (cross-validation 2026-04-26): a scoped query reported the same
/// `candidateFiles=22581/totalFiles=66764` as its unscoped sibling, even
/// though only ~hundreds of files were ultimately scanned under the dir
/// prefix.
#[test]
fn test_xray_grep_literal_prefilter_scope_aware_counters_with_dir_scope() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_grep_scope_aware_dir_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let tmp_dir = crate::canonicalize_test_root(&tmp_dir);
    let inside = tmp_dir.join("inside");
    let outside = tmp_dir.join("outside");
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    // 4 files under `inside/` — 2 contain the literal, 2 do not.
    // 6 files under `outside/` — 2 contain the literal, 4 do not.
    // The literal-trigram prefilter sees all 4 matching files globally
    // (candidateFiles=4, totalFiles=10 — ratio 0.4, comfortably below the
    // 0.5 short-circuit threshold). Under `dir=inside` scope, only
    // 2 of those candidates and 4 total files are reachable.
    for (path, body) in [
        (inside.join("a.cs"),  "AlphaScopeMarker present"),
        (inside.join("b.cs"),  "AlphaScopeMarker present"),
        (inside.join("c.cs"),  "unrelated"),
        (inside.join("d.cs"),  "unrelated"),
        (outside.join("e.cs"), "AlphaScopeMarker present"),
        (outside.join("f.cs"), "AlphaScopeMarker present"),
        (outside.join("g.cs"), "unrelated"),
        (outside.join("h.cs"), "unrelated"),
        (outside.join("i.cs"), "unrelated"),
        (outside.join("j.cs"), "unrelated"),
    ] {
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "{}", body).unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    })
    .unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .with_metrics(true)
        .build();

    // Scoped query.
    let result = dispatch_tool(
        &ctx,
        "xray_grep",
        &json!({
            "terms": ["AlphaScopeMarker"],
            "regex": true,
            "lineRegex": true,
            "dir": inside.to_string_lossy().to_string(),
        }),
    );
    assert!(
        !result.is_error,
        "scoped lineRegex must not error: {}",
        result.content[0].text
    );
    let out: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let prefilter = &out["summary"]["literalPrefilter"];

    // Global counters reflect the full corpus (unchanged by scope).
    let total_global = prefilter["totalFiles"]
        .as_u64()
        .expect("totalFiles must be present");
    let candidate_global = prefilter["candidateFiles"]
        .as_u64()
        .expect("candidateFiles must be present");
    assert_eq!(total_global, 10, "global totalFiles must be the full corpus");
    assert_eq!(
        candidate_global, 4,
        "global candidateFiles must reflect ALL files containing the literal"
    );

    // New scope-aware counters.
    let total_after = prefilter["totalFilesAfterScope"]
        .as_u64()
        .expect("totalFilesAfterScope must be emitted for scoped queries");
    let candidate_after = prefilter["candidateFilesAfterScope"]
        .as_u64()
        .expect("candidateFilesAfterScope must be emitted for scoped queries");
    assert_eq!(
        total_after, 4,
        "totalFilesAfterScope must count only files under `inside/`; \
         got {} of expected 4",
        total_after
    );
    assert_eq!(
        candidate_after, 2,
        "candidateFilesAfterScope must count only candidate files \
         that survive scope; got {} of expected 2",
        candidate_after
    );

    let scan = &out["summary"]["lineRegexScan"];
    assert!(scan.is_object(),
        "scoped lineRegex summary should include scan telemetry; got: {}", out["summary"]);
    assert_eq!(scan["schemaVersion"].as_u64(), Some(2));
    assert_eq!(scan["filesConsidered"].as_u64(), Some(10));
    assert_eq!(scan["scopeFiles"].as_u64(), Some(4));
    assert_eq!(scan["scheduledFiles"].as_u64(), Some(2));
    assert_eq!(scan["filesSkippedByScope"].as_u64(), Some(6),
        "scope should reject the six outside files before prefilter accounting; got: {}", scan);
    assert_eq!(scan["filesSkippedByPrefilter"].as_u64(), Some(2),
        "prefilter should reject the two in-scope non-candidates; got: {}", scan);
    assert_eq!(scan["filesVisited"].as_u64(), Some(2));
    assert_eq!(scan["filesRead"].as_u64(), Some(2),
        "scoped query should read only the two inside candidate files; got: {}", scan);
    assert_eq!(scan["matchedFiles"].as_u64(), Some(2),
        "scoped query should report two final matched files; got: {}", scan);
    assert_eq!(out["execution"]["filesScanned"].as_u64(), Some(2));
    assert_eq!(out["execution"]["filesConsidered"].as_u64(), Some(10));

    cleanup_tmp(&tmp_dir);
}

/// Negative case: when the query carries no scoping filter at all,
/// the new fields must be omitted (lean JSON for the common
/// unscoped path). `ext` is also a scoping filter, so to truly
/// exercise the no-scope path we use neither `dir`, `file`, nor
/// `ext`. The legacy fields (`candidateFiles`, `totalFiles`) are
/// still present and unchanged.
#[test]
fn test_xray_grep_literal_prefilter_scope_aware_counters_omitted_when_unscoped() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_grep_scope_aware_unscoped_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    for i in 0..3 {
        let mut f = std::fs::File::create(tmp_dir.join(format!("f{i}.cs"))).unwrap();
        writeln!(f, "BetaScopelessMarker {i}").unwrap();
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    })
    .unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .with_metrics(true)
        .build();

    let result = dispatch_tool(
        &ctx,
        "xray_grep",
        &json!({
            "terms": ["BetaScopelessMarker"],
            "regex": true,
            "lineRegex": true,
        }),
    );
    assert!(
        !result.is_error,
        "unscoped lineRegex must not error: {}",
        result.content[0].text
    );
    let out: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let prefilter = &out["summary"]["literalPrefilter"];
    assert!(
        prefilter["totalFilesAfterScope"].is_null(),
        "totalFilesAfterScope must be omitted when no scope filter is set; \
         got {}",
        prefilter
    );
    assert!(
        prefilter["candidateFilesAfterScope"].is_null(),
        "candidateFilesAfterScope must be omitted when no scope filter is set; \
         got {}",
        prefilter
    );
    // Legacy fields remain present.
    assert!(prefilter["candidateFiles"].is_u64());
    assert!(prefilter["totalFiles"].is_u64());

    cleanup_tmp(&tmp_dir);
}

/// `ext` filter alone (no `dir`/`file`) MUST also trip the scope-aware
/// counters. This is the most common real-world scoping shape (every
/// query that pins the language family does this) and was the exact
/// case that surfaced the cognitive trap in cross-validation — the
/// `ext=["cs"]` scoped query reported the same global counts as the
/// unscoped corpus.
#[test]
fn test_xray_grep_literal_prefilter_scope_aware_counters_with_ext_scope() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_grep_scope_aware_ext_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    // 3 .cs containing literal, 2 .md containing literal, plus noise. We need the
    // prefilter ratio to stay BELOW the short-circuit threshold so a real
    // candidate set is produced — otherwise `candidate_file_ids` is None and
    // `candidateFilesAfterScope` cannot be computed (correct semantics, but
    // would make this test redundant with the unscoped one).
    // Layout (11 files total):
    //   3 .cs WITH literal     (idx 0..2)
    //   2 .md WITH literal     (idx 3..4)
    //   4 .cs noise            (idx 5..8)
    //   2 .md noise            (idx 9..10)
    // -> ratio 5/11 ≈ 0.45 (< 0.50 short-circuit threshold).
    // With ext=["cs"]: 7 .cs survive scope; of those, 3 are candidates.
    let layout: &[(&str, bool)] = &[
        ("cs", true),  ("cs", true),  ("cs", true),
        ("md", true),  ("md", true),
        ("cs", false), ("cs", false), ("cs", false), ("cs", false),
        ("md", false), ("md", false),
    ];
    for (i, (ext, has_literal)) in layout.iter().enumerate() {
        let mut f = std::fs::File::create(tmp_dir.join(format!("f{i}.{ext}"))).unwrap();
        if *has_literal {
            writeln!(f, "GammaExtMarker hit").unwrap();
        } else {
            writeln!(f, "unrelated content").unwrap();
        }
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        threads: 4,
        ..Default::default()
    })
    .unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(tmp_dir.to_string_lossy().to_string())
        .with_index_base(tmp_dir.join(".index"))
        .with_metrics(true)
        .build();

    let result = dispatch_tool(
        &ctx,
        "xray_grep",
        &json!({
            "terms": ["GammaExtMarker"],
            "regex": true,
            "lineRegex": true,
            "ext": ["cs"],
        }),
    );
    assert!(
        !result.is_error,
        "ext-scoped lineRegex must not error: {}",
        result.content[0].text
    );
    let out: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let prefilter = &out["summary"]["literalPrefilter"];

    let total_after = prefilter["totalFilesAfterScope"]
        .as_u64()
        .unwrap_or_else(|| panic!("ext scope must trip totalFilesAfterScope; prefilter={}", prefilter));
    let candidate_after = prefilter["candidateFilesAfterScope"]
        .as_u64()
        .unwrap_or_else(|| panic!("ext scope must trip candidateFilesAfterScope; prefilter={}", prefilter));
    assert_eq!(total_after, 7,
        "7 .cs files survive ext scope (3 with literal + 4 noise); got {}", total_after);
    assert_eq!(candidate_after, 3,
        "3 .cs candidates survive ext scope; got {}", candidate_after);

    cleanup_tmp(&tmp_dir);
}


fn make_stale_phrase_test_context(
    label: &str,
    initial_content: &str,
) -> (HandlerContext, std::path::PathBuf, std::path::PathBuf) {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let temp_root = std::env::temp_dir().join(format!(
        "xray_stale_phrase_{}_{}_{}",
        label,
        std::process::id(),
        id,
    ));
    let _ = std::fs::remove_dir_all(&temp_root);
    std::fs::create_dir_all(&temp_root).unwrap();
    let temp_root = crate::canonicalize_test_root(&temp_root);
    let file = temp_root.join("Orders.cs");
    std::fs::write(&file, initial_content).unwrap();
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: temp_root.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(temp_root.to_string_lossy().to_string())
        .with_index_base(temp_root.join(".index"))
        .build();
    (ctx, temp_root, file)
}

fn assert_stale_phrase_partial(output: &Value, recovered: u64, unresolved: u64) {
    assert_eq!(output["resultStatus"]["status"], "partial");
    assert_eq!(output["resultStatus"]["totalKnown"], false);
    assert_eq!(output["resultStatus"]["safeForExhaustiveClaims"], false);
    assert!(output["resultStatus"]["reasons"].as_array().unwrap()
        .iter().any(|reason| reason == "stale_index"));
    let detail = &output["summary"]["phraseDetail"];
    assert!(detail["staleCandidateFiles"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(detail["recoveredStaleFiles"], recovered);
    assert_eq!(detail["unresolvedStaleFiles"], unresolved);
}

#[test]
fn e2e_phrase_stale_removed_match_is_partial() {
    let (ctx, temp_root, file) = make_stale_phrase_test_context(
        "removed",
        "public class Alpha {}\npublic class ZzNeedleUniqueToken {}\npublic class Beta {}\n",
    );
    std::fs::write(
        &file,
        "// FillerOnlyMarker aaa\n// FillerOnlyMarker bbb\npublic class Alpha {}\npublic class Beta {}\n",
    ).unwrap();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["class ZzNeedleUniqueToken"], "phrase": true,
    }));
    assert!(!result.is_error, "phrase grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 0);
    assert_stale_phrase_partial(&output, 0, 1);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_phrase_stale_count_only_recovers_moved_match() {
    let (ctx, temp_root, file) = make_stale_phrase_test_context(
        "count_only",
        "public class Alpha {}\npublic class ZzNeedleUniqueToken {}\npublic class Beta {}\n",
    );
    std::fs::write(
        &file,
        "// FillerOnlyMarker aaa\n// FillerOnlyMarker bbb\n// FillerOnlyMarker ccc\npublic class Alpha {}\npublic class ZzNeedleUniqueToken {}\npublic class Beta {}\n",
    ).unwrap();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["class ZzNeedleUniqueToken"], "phrase": true, "countOnly": true,
    }));
    assert!(!result.is_error, "phrase grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);
    assert_eq!(output["summary"]["totalOccurrences"], 1);
    assert_stale_phrase_partial(&output, 1, 0);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_phrase_stale_recovers_match_shifted_up() {
    let (ctx, temp_root, file) = make_stale_phrase_test_context(
        "shifted_up",
        "// filler a\n// filler b\n// filler c\npublic class Alpha {}\npublic class ZzNeedleUniqueToken {}\npublic class Beta {}\n",
    );
    std::fs::write(
        &file,
        "public class Alpha {}\npublic class ZzNeedleUniqueToken {}\npublic class Beta {}\n",
    ).unwrap();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["class ZzNeedleUniqueToken"], "phrase": true, "showLines": true,
    }));
    assert!(!result.is_error, "phrase grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["files"][0]["lines"], json!([2]));
    assert_stale_phrase_partial(&output, 1, 0);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_phrase_stale_recovers_all_current_occurrences() {
    let (ctx, temp_root, file) = make_stale_phrase_test_context(
        "multiple",
        "public class Alpha {}\npublic class ZzNeedleUniqueToken {}\npublic class Middle {}\npublic class More {}\npublic class ZzNeedleUniqueToken {}\npublic class Omega {}\n",
    );
    std::fs::write(
        &file,
        "// filler a\n// filler b\n// filler c\npublic class Alpha {}\npublic class ZzNeedleUniqueToken {}\npublic class Middle {}\npublic class More {}\npublic class ZzNeedleUniqueToken {}\npublic class Omega {}\n",
    ).unwrap();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["class ZzNeedleUniqueToken"], "phrase": true, "showLines": true,
    }));
    assert!(!result.is_error, "phrase grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["files"][0]["lines"], json!([5, 8]));
    assert_stale_phrase_partial(&output, 1, 0);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_multi_phrase_stale_or_recovers_matches() {
    let (ctx, temp_root, file) = make_stale_phrase_test_context(
        "multi_or",
        "public class Alpha {}\npublic class ZzNeedleUniqueToken {}\npublic class OtherUniqueToken {}\npublic class Beta {}\n",
    );
    std::fs::write(
        &file,
        "// filler a\n// filler b\n// filler c\npublic class Alpha {}\npublic class ZzNeedleUniqueToken {}\npublic class OtherUniqueToken {}\npublic class Beta {}\n",
    ).unwrap();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["class ZzNeedleUniqueToken", "class OtherUniqueToken"],
        "phrase": true,
        "mode": "or",
        "showLines": true,
    }));
    assert!(!result.is_error, "phrase grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["files"][0]["lines"], json!([5, 6]));
    assert_stale_phrase_partial(&output, 1, 0);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_phrase_stale_punctuation_recovers_exact_match() {
    let (ctx, temp_root, file) = make_stale_phrase_test_context(
        "punctuation",
        "public class Alpha {}\n<Switch name=\"Contoso_BE\" />\npublic class Beta {}\n",
    );
    std::fs::write(
        &file,
        "// filler a\n// name Contoso_BE\n// filler c\npublic class Alpha {}\n<Switch name=\"Contoso_BE\" />\npublic class Beta {}\n",
    ).unwrap();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["name=\"Contoso_BE\""], "phrase": true, "showLines": true,
    }));
    assert!(!result.is_error, "phrase grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["files"][0]["lines"], json!([5]), "{}", output);
    assert_stale_phrase_partial(&output, 1, 0);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_multi_phrase_stale_non_last_diagnostics_are_aggregated() {
    let (ctx, temp_root, file) = make_stale_phrase_test_context(
        "multi_non_last",
        "public class Alpha {}\npublic class FirstUniqueToken {}\npublic class Middle {}\npublic class SecondUniqueToken {}\n",
    );
    std::fs::write(
        &file,
        "public class Alpha {}\n// FirstUniqueToken filler\npublic class FirstUniqueToken {}\npublic class SecondUniqueToken {}\n",
    ).unwrap();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["class FirstUniqueToken", "class SecondUniqueToken"],
        "phrase": true,
        "mode": "or",
    }));
    assert!(!result.is_error, "phrase grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_stale_phrase_partial(&output, 1, 0);
    assert_eq!(output["summary"]["phraseDetail"]["staleCandidateFiles"], 1);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_phrase_candidate_read_error_is_partial() {
    let (ctx, temp_root, file) = make_stale_phrase_test_context(
        "read_error",
        "public class ZzNeedleUniqueToken {}\n",
    );
    std::fs::remove_file(&file).unwrap();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["class ZzNeedleUniqueToken"], "phrase": true,
    }));
    assert!(!result.is_error, "phrase grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "partial");
    assert_eq!(output["resultStatus"]["totalKnown"], false);
    assert!(output["resultStatus"]["reasons"].as_array().unwrap()
        .iter().any(|reason| reason == "file_read_error"));
    assert_eq!(output["summary"]["phraseDetail"]["readErrorFiles"], 1);
    assert!(output["summary"]["warnings"].as_array().unwrap()
        .iter().any(|warning| warning.as_str().unwrap().contains("could not be read")));
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_phrase_review_multi_and_count_only_uses_aggregate_diagnostics() {
    let (ctx, temp_root, file) = make_stale_phrase_test_context(
        "multi_and_count",
        "public class Alpha {}\npublic class FirstUniqueToken {}\npublic class Middle {}\npublic class SecondUniqueToken {}\n",
    );
    std::fs::write(
        &file,
        "public class Alpha {}\n// FirstUniqueToken filler\npublic class FirstUniqueToken {}\npublic class SecondUniqueToken {}\n",
    ).unwrap();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["class FirstUniqueToken", "class SecondUniqueToken"],
        "phrase": true,
        "mode": "and",
        "countOnly": true,
    }));
    assert!(!result.is_error, "phrase grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 1);
    assert_stale_phrase_partial(&output, 1, 0);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_phrase_review_max_results_preserves_stale_reason() {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let temp_root = std::env::temp_dir().join(format!(
        "xray_phrase_max_results_{}_{}",
        std::process::id(),
        id,
    ));
    let _ = std::fs::remove_dir_all(&temp_root);
    std::fs::create_dir_all(&temp_root).unwrap();
    let temp_root = crate::canonicalize_test_root(&temp_root);
    let first_file = temp_root.join("OrdersA.cs");
    let second_file = temp_root.join("OrdersB.cs");
    let initial = "public class Alpha {}\npublic class ZzNeedleUniqueToken {}\n";
    std::fs::write(&first_file, initial).unwrap();
    std::fs::write(&second_file, initial).unwrap();
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: temp_root.to_string_lossy().to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(temp_root.to_string_lossy().to_string())
        .with_index_base(temp_root.join(".index"))
        .build();
    std::fs::write(
        &first_file,
        "// filler a\n// filler b\npublic class Alpha {}\npublic class ZzNeedleUniqueToken {}\n",
    ).unwrap();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["class ZzNeedleUniqueToken"],
        "phrase": true,
        "maxResults": 1,
    }));
    assert!(!result.is_error, "phrase grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalFiles"], 2);
    assert_eq!(output["files"].as_array().unwrap().len(), 1);
    let reasons = output["resultStatus"]["reasons"].as_array().unwrap();
    assert!(reasons.iter().any(|reason| reason == "max_results"));
    assert!(reasons.iter().any(|reason| reason == "stale_index"));
    assert_stale_phrase_partial(&output, 1, 0);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_explicit_unindexed_file_returns_coverage_status() {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let temp_root = std::env::temp_dir().join(format!(
        "xray_unindexed_scope_{}_{}",
        std::process::id(),
        id,
    ));
    let _ = std::fs::remove_dir_all(&temp_root);
    std::fs::create_dir_all(&temp_root).unwrap();
    let temp_root = crate::canonicalize_test_root(&temp_root);
    std::fs::write(temp_root.join("Orders.cs"), "public class Orders {}\n").unwrap();
    std::fs::write(temp_root.join("Cargo.toml"), "[package]\nname = \"contoso-orders\"\n").unwrap();

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: temp_root.to_string_lossy().to_string(),
        ext: "cs".to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(temp_root.to_string_lossy().to_string())
        .with_server_ext("cs")
        .with_index_base(temp_root.join(".index"))
        .build();

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["package"],
        "file": ["Cargo.toml"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "unindexed_scope", "{}", output);
    assert_eq!(output["resultStatus"]["complete"], false);
    assert_eq!(output["resultStatus"]["totalKnown"], false);
    assert!(output["resultStatus"]["reasons"].as_array().unwrap()
        .iter().any(|reason| reason == "extension_not_indexed"));
    assert_eq!(output["coverage"]["matchedFiles"], 1);
    assert_eq!(output["coverage"]["indexedFiles"], 0);
    assert_eq!(output["coverage"]["unindexedFiles"], 1);
    assert_eq!(output["coverage"]["extensions"], json!(["toml"]));
    assert_eq!(output["coverageWarning"]["reason"], "extension_not_indexed");
    assert!(output["summary"]["nextStepHint"].as_str().unwrap().contains("read_file"));
    cleanup_tmp(&temp_root);
}

fn make_grep_scope_coverage_context(
    label: &str,
) -> (HandlerContext, std::path::PathBuf) {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let temp_root = std::env::temp_dir().join(format!(
        "xray_scope_coverage_{}_{}_{}",
        label,
        std::process::id(),
        id,
    ));
    let _ = std::fs::remove_dir_all(&temp_root);
    std::fs::create_dir_all(&temp_root).unwrap();
    let temp_root = crate::canonicalize_test_root(&temp_root);
    std::fs::write(
        temp_root.join("ScopeIndexed.cs"),
        "public class SharedNeedle {}\n",
    ).unwrap();
    std::fs::write(
        temp_root.join("ScopeUnindexed.toml"),
        "[package]\nname = \"sharedneedle\"\n",
    ).unwrap();

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: temp_root.to_string_lossy().to_string(),
        ext: "cs".to_string(),
        threads: 1,
        ..Default::default()
    }).unwrap();
    let ctx = HandlerContextBuilder::new()
        .with_content_index(content_index)
        .with_server_dir(temp_root.to_string_lossy().to_string())
        .with_server_ext("cs")
        .with_index_base(temp_root.join(".index"))
        .build();
    (ctx, temp_root)
}

#[test]
fn e2e_grep_extension_scope_cache_tracks_both_publications() {
    let (mut ctx, temp_root) = make_grep_scope_coverage_context("extension_cache");
    ctx.metrics = true;
    let call = |tool, args: Value| {
        let result = dispatch_tool(&ctx, tool, &args);
        assert!(!result.is_error, "{}", result.content[0].text);
        serde_json::from_str::<Value>(&result.content[0].text).unwrap()
    };
    let mut args = json!({"terms": ["sharedneedle"], "substring": false,
                          "countOnly": true, "ext": ["CS"]});
    let cold = call("xray_grep", args.clone());
    let hot = call("xray_grep", args.clone());
    assert_eq!(cold["summary"]["totalOccurrences"], 1);
    assert_eq!(hot["summary"]["totalOccurrences"], 1);
    assert_eq!(hot["coverage"], cold["coverage"]);
    assert_eq!(hot["summary"]["scope"]["cacheHit"], true);

    // This file is visible to the file list but has not reached the content index.
    std::fs::write(temp_root.join("New.cs"), "replacement\nreplacement\n").unwrap();
    ctx.file_index_dirty.store(true, std::sync::atomic::Ordering::Relaxed);
    let partial = call("xray_grep", args.clone());
    assert_eq!(partial["resultStatus"]["status"], "partial");
    assert_eq!(partial["coverage"]["unindexedFiles"], 1);
    assert_eq!(partial["summary"]["totalOccurrences"], 1);
    assert!(partial["summary"]["scope"]["cacheHit"].is_null());

    // Replace the one-file content index with a different one of the same size.
    std::fs::remove_file(temp_root.join("ScopeIndexed.cs")).unwrap();
    call("xray_reindex", json!({}));
    let replaced = call("xray_grep", args.clone());
    assert_eq!(replaced["summary"]["scope"]["indexFiles"], 1);
    assert_eq!(replaced["summary"]["totalFiles"], 0);
    assert_eq!(replaced["coverage"]["unindexedFiles"], 0);
    assert!(replaced["summary"]["scope"]["cacheHit"].is_null());

    args["terms"] = json!(["replacement"]);
    let reused = call("xray_grep", args.clone());
    assert_eq!(reused["summary"]["totalOccurrences"], 2);
    assert_eq!(reused["summary"]["scope"]["cacheHit"], true);

    let order = std::sync::atomic::Ordering::Relaxed;
    let file_list_generation = ctx.file_index_generation.load(order);
    let edit = call("xray_edit", json!({
        "path": temp_root.join("New.cs"),
        "operations": [{"startLine": 2, "endLine": 2, "content": "other"}],
    }));
    assert_eq!(edit["contentIndexUpdated"], true);
    let updated = call("xray_grep", args.clone());
    assert_eq!(ctx.file_index_generation.load(order), file_list_generation);
    assert_eq!(updated["summary"]["totalOccurrences"], 1);
    assert!(updated["summary"]["scope"]["cacheHit"].is_null());

    let unindexed = call("xray_grep", json!({
        "terms": ["sharedneedle"], "substring": false, "countOnly": true, "ext": ["toml"],
    }));
    assert_eq!(unindexed["resultStatus"]["status"], "unindexed_scope");
    let evicted = call("xray_grep", args.clone());
    assert_eq!(evicted["summary"]["totalOccurrences"], 1);
    assert!(evicted["summary"]["scope"]["cacheHit"].is_null());

    args["exclude"] = json!(["new.cs"]);
    let excluded = call("xray_grep", args);
    assert_eq!(excluded["summary"]["totalFiles"], 0);
    assert_eq!(excluded["resultStatus"]["status"], "scope_not_found");
    assert!(excluded["summary"]["scope"]["cacheHit"].is_null());
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_missing_file_is_not_search_not_found() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("missing");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["sharedneedle"],
        "file": ["Missing.toml"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "scope_not_found");
    assert_eq!(output["resultStatus"]["complete"], false);
    assert_eq!(output["resultStatus"]["totalKnown"], false);
    assert_eq!(output["resultStatus"]["reasons"], json!(["scope_not_found"]));
    assert_eq!(output["coverage"]["matchedFiles"], 0);
    assert!(output["summary"]["nextStepHint"].as_str().unwrap().contains("xray_fast"));
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_token_regex_empty_scope_skips_expansion_and_postings() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("token_regex_empty");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [".*"],
        "regex": true,
        "substring": false,
        "countOnly": true,
        "file": ["Missing.toml"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let expansion = &output["summary"]["regexExpansion"];
    assert_eq!(expansion["schemaVersion"], 2);
    assert_eq!(expansion["strategy"], "emptyScope");
    assert_eq!(expansion["strategyReason"], "emptyResolvedScope");
    assert_eq!(expansion["accountingScope"], "none");
    assert_eq!(expansion["tokensExamined"], 0);
    assert_eq!(expansion["matchedTokenCount"], 0);
    assert_eq!(expansion["postingListsVisited"], 0);
    assert_eq!(expansion["postingsChecked"], 0);
    assert_eq!(expansion["postingsInScope"], 0);
    let timings = &expansion["timings"];
    assert!(timings["compileMs"].as_f64().is_some());
    assert!(timings["planMs"].as_f64().is_some());
    assert_eq!(timings["universeBuildMs"], 0.0);
    assert_eq!(timings["scanCollectMs"], 0.0);
    assert_eq!(timings["sortDedupMs"], 0.0);
    assert_eq!(timings["postingScoreMs"], 0.0);
    assert!(
        timings["expansionTotalMs"].as_f64().unwrap() + 0.001
            >= timings["planMs"].as_f64().unwrap()
    );
    assert_eq!(output["resultStatus"]["status"], "scope_not_found");
    assert!(expansion.get("matchedTokenPreview").is_none());
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_token_regex_invalid_pattern_precedes_empty_scope() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("token_regex_invalid");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["["],
        "regex": true,
        "substring": false,
        "file": ["Missing.toml"],
    }));
    assert!(result.is_error, "invalid regex must fail before empty-scope handling");
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_token_regex_exclude_only_empty_scope_preserves_status() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("token_regex_exclude");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [".*"],
        "regex": true,
        "substring": false,
        "exclude": ["ScopeIndexed.cs"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "not_found", "{}", output);
    assert_eq!(output["resultStatus"]["reasons"], json!(["no_matches"]));
    assert_eq!(output["summary"]["totalFiles"], 0);
    let expansion = &output["summary"]["regexExpansion"];
    assert_eq!(expansion["tokensExamined"], 0);
    assert_eq!(expansion["postingListsVisited"], 0);
    assert_eq!(expansion["postingsChecked"], 0);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_token_regex_empty_scope_preserves_invert_contract() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("token_regex_invert");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": [".*"],
        "regex": true,
        "substring": false,
        "invert": true,
        "file": ["Missing.toml"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "scope_not_found", "{}", output);
    assert_eq!(output["summary"]["invert"], true);
    assert_eq!(output["summary"]["totalFiles"], 0);
    assert_eq!(output["summary"]["totalFilesInScope"], 0);
    assert!(output["files"].as_array().unwrap().is_empty());
    let expansion = &output["summary"]["regexExpansion"];
    assert_eq!(expansion["tokensExamined"], 0);
    assert_eq!(expansion["postingListsVisited"], 0);
    assert_eq!(expansion["postingsChecked"], 0);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_mixed_scope_is_partial() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("mixed");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["sharedneedle"],
        "file": ["Scope"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "partial");
    assert_eq!(output["resultStatus"]["totalKnown"], false);
    let reasons = output["resultStatus"]["reasons"].as_array().unwrap();
    assert!(reasons.iter().any(|reason| reason == "partial_index_coverage"));
    assert!(reasons.iter().any(|reason| reason == "extension_not_indexed"));
    assert_eq!(output["coverage"]["matchedFiles"], 2);
    assert_eq!(output["coverage"]["indexedFiles"], 1);
    assert_eq!(output["coverage"]["unindexedFiles"], 1);
    assert_eq!(output["files"].as_array().unwrap().len(), 1);
    assert!(output["summary"]["nextStepHint"].as_str().unwrap().contains("--ext"));
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_count_only_has_no_trusted_zero() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("count_only");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["sharedneedle"],
        "file": ["ScopeUnindexed.toml"],
        "countOnly": true,
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "unindexed_scope");
    assert_eq!(output["resultStatus"]["totalKnown"], false);
    assert_eq!(output["coverage"]["unindexedFiles"], 1);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_indexed_no_match_stays_not_found() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("indexed_no_match");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["absenttoken"],
        "file": ["ScopeIndexed.cs"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "not_found");
    assert_eq!(output["resultStatus"]["complete"], true);
    assert_eq!(output["resultStatus"]["totalKnown"], true);
    assert_eq!(output["coverage"]["matchedFiles"], 1);
    assert_eq!(output["coverage"]["indexedFiles"], 1);
    assert_eq!(output["coverage"]["unindexedFiles"], 0);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_explicit_extension_is_typed() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("extension");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["sharedneedle"],
        "ext": ["toml"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "unindexed_scope");
    assert_eq!(output["resultStatus"]["reasons"], json!(["extension_not_indexed"]));
    assert_eq!(output["coverage"]["extensions"], json!(["toml"]));
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_explicit_directory_is_partial() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("directory");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["sharedneedle"],
        "dir": temp_root.to_string_lossy(),
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "partial");
    assert_eq!(output["coverage"]["matchedFiles"], 2);
    assert_eq!(output["coverage"]["indexedFiles"], 1);
    assert_eq!(output["coverage"]["unindexedFiles"], 1);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_all_search_modes_are_typed() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("modes");
    let cases = [
        json!({"terms": ["sharedneedle"], "file": ["ScopeUnindexed.toml"]}),
        json!({"terms": ["shared needle"], "file": ["ScopeUnindexed.toml"], "phrase": true}),
        json!({"terms": ["sharedneedle"], "file": ["ScopeUnindexed.toml"], "lineRegex": true}),
        json!({"terms": ["shared.*"], "file": ["ScopeUnindexed.toml"], "regex": true}),
        json!({"terms": ["sharedneedle"], "file": ["ScopeUnindexed.toml"], "substring": false}),
    ];
    for args in cases {
        let result = dispatch_tool(&ctx, "xray_grep", &args);
        assert!(!result.is_error, "grep failed: {}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["resultStatus"]["status"], "unindexed_scope", "{}", output);
        assert_eq!(output["resultStatus"]["totalKnown"], false);
    }
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_broad_search_does_not_build_file_index() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("broad");
    assert!(ctx.file_index.read().unwrap().is_none());
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["sharedneedle"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    assert!(ctx.file_index.read().unwrap().is_none());
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_exact_dir_file_is_typed() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("exact_dir_file");
    let file = temp_root.join("ScopeUnindexed.toml");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["sharedneedle"],
        "dir": file.to_string_lossy(),
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "unindexed_scope");
    assert_eq!(output["coverage"]["matchedFiles"], 1);
    assert_eq!(output["coverage"]["unindexedFiles"], 1);
    assert!(output["summary"]["dirAutoConverted"].as_str().unwrap().contains("exactly that one file"));
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_active_extension_file_uses_file_reason() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("active_extension");
    std::fs::write(
        temp_root.join("LateAdded.cs"),
        "public class LateNeedle {}\n",
    ).unwrap();
    ctx.file_index_dirty.store(true, std::sync::atomic::Ordering::Relaxed);

    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["lateneedle"],
        "file": ["LateAdded.cs"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "unindexed_scope");
    assert_eq!(output["resultStatus"]["reasons"], json!(["file_not_indexed"]));
    assert_eq!(output["coverageWarning"]["reason"], "file_not_indexed");
    assert_eq!(output["coverage"]["extensions"], json!(["cs"]));
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_mixed_no_indexed_matches_is_partial() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("mixed_no_indexed_match");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["package"],
        "file": ["Scope"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert!(output["files"].as_array().unwrap().is_empty());
    let status = &output["resultStatus"];
    assert_eq!(status["status"], "partial");
    assert_eq!(status["totalKnown"], false);
    let reasons = status["reasons"].as_array().unwrap();
    assert!(reasons.iter().any(|reason| reason == "partial_index_coverage"));
    assert!(!reasons.iter().any(|reason| reason == "no_matches"));
    assert_eq!(status["accountingScope"], "indexed_only");
    assert_eq!(status["unknownFiles"], 1);

    let coverage = &output["coverage"];
    assert_eq!(coverage["matchedFiles"], 2);
    assert_eq!(coverage["indexedFiles"], 1);
    assert_eq!(coverage["unindexedFiles"], 1);
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_regex_invert_keeps_unindexed_status() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("regex_invert");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["shared.*"],
        "regex": true,
        "invert": true,
        "ext": ["toml"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "unindexed_scope", "{}", output);
    assert_eq!(output["resultStatus"]["complete"], false);
    assert_eq!(output["resultStatus"]["totalKnown"], false);
    assert_eq!(output["coverageWarning"]["reason"], "extension_not_indexed");
    assert!(output["summary"].get("hint").is_none(), "{}", output["summary"]);
    assert!(output["summary"]["nextStepHint"].as_str().unwrap().contains("read_file"));
    cleanup_tmp(&temp_root);
}

#[test]
fn e2e_grep_scope_coverage_token_invert_keeps_unindexed_status() {
    let (ctx, temp_root) = make_grep_scope_coverage_context("token_invert");
    let result = dispatch_tool(&ctx, "xray_grep", &json!({
        "terms": ["sharedneedle"],
        "substring": false,
        "invert": true,
        "file": ["ScopeUnindexed.toml"],
    }));
    assert!(!result.is_error, "grep failed: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["resultStatus"]["status"], "unindexed_scope", "{}", output);
    assert_eq!(output["resultStatus"]["complete"], false);
    assert_eq!(output["resultStatus"]["totalKnown"], false);
    assert_eq!(output["coverageWarning"]["reason"], "extension_not_indexed");
    assert!(output["summary"].get("hint").is_none(), "{}", output["summary"]);
    cleanup_tmp(&temp_root);
}
