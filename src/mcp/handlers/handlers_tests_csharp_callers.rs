//! C# callers tests -- extracted from handlers_tests_csharp.rs.
//! Split from handlers_tests.rs for maintainability.

use super::*;
use super::handlers_test_utils::make_ctx_with_defs;
use crate::index::build_trigram_index;
use crate::Posting;
use crate::definitions::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

// ─── xray_callers tests ────────────────────────────────────────────
#[test]
fn test_xray_callers_missing_method() {
    let ctx = make_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("Missing required parameter: method"));
}

#[test]
fn test_xray_callers_finds_callers() {
    let ctx = make_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["ExecuteQueryAsync"],
        "depth": 2
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty(), "Call tree should not be empty");
    assert!(output["summary"]["totalNodes"].as_u64().unwrap() > 0);
    assert!(output["summary"]["searchTimeMs"].as_f64().is_some());
}

#[test]
fn test_xray_callers_clean_csharp_result_has_expected_graph_without_foreign_reasons() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(
        &root,
        "type-a.cs",
        r#"
class TypeA {
    void methodA() {
        methodB();
    }

    void methodB() {}
}
"#,
    );

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["methodA"],
            "class": "TypeA",
            "direction": "down",
            "depth": 1,
            "ext": ["cs"]
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert_eq!(tree.len(), 1, "{}", output);
    assert_eq!(tree[0]["class"], "TypeA", "{}", output);
    assert_eq!(tree[0]["method"], "methodB", "{}", output);
    // Compatibility pin for a clean direct call, not proof of C# exhaustiveness.
    assert!(
        output["resultStatus"]["reasons"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{}",
        output
    );
}

#[test]
fn test_xray_callers_nonexistent_method() {
    let ctx = make_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["NonExistentMethodXYZ"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(tree.is_empty(), "Call tree should be empty for nonexistent method");
}

#[test]
fn test_xray_callers_max_total_nodes() {
    let ctx = make_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["ExecuteQueryAsync"],
        "depth": 5,
        "maxTotalNodes": 2
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let total = output["summary"]["totalNodes"].as_u64().unwrap();
    assert!(total <= 2, "Total nodes should be capped at 2, got {}", total);
}

#[test]
fn test_xray_callers_max_per_level() {
    let ctx = make_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["ExecuteQueryAsync"],
        "depth": 1,
        "maxCallersPerLevel": 1
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(tree.len() <= 1, "Should have at most 1 caller per level, got {}", tree.len());
}

#[test]
fn test_xray_callers_has_class_and_file() {
    let ctx = make_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["ExecuteQueryAsync"],
        "depth": 1
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    for node in tree {
        assert!(node["method"].is_string(), "Node should have method name");
        assert!(node["file"].is_string(), "Node should have file name");
        assert!(node["line"].is_number(), "Node should have line number");
    }
}

#[test]
fn test_xray_callers_field_prefix_m_underscore() {
    let mut content_idx = HashMap::new();
    content_idx.insert("submitasync".to_string(), vec![
        Posting { file_id: 0, lines: vec![45] },
        Posting { file_id: 1, lines: vec![30] },
    ]);
    content_idx.insert("orderprocessor".to_string(), vec![
        Posting { file_id: 0, lines: vec![1, 45] },
    ]);
    content_idx.insert("m_orderprocessor".to_string(), vec![
        Posting { file_id: 1, lines: vec![5, 30] },
    ]);
    content_idx.insert("checkouthandler".to_string(), vec![
        Posting { file_id: 1, lines: vec![1] },
    ]);

    let trigram = build_trigram_index(&content_idx);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "C:\\src\\OrderProcessor.cs".to_string(),
            "C:\\src\\CheckoutHandler.cs".to_string(),
        ],
        index: content_idx, total_tokens: 200,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![100, 100],
        trigram, ..Default::default()
    };

    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "OrderProcessor".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 100,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "SubmitAsync".to_string(),
            kind: DefinitionKind::Method, line_start: 45, line_end: 60,
            parent: Some("OrderProcessor".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "CheckoutHandler".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "HandleRequest".to_string(),
            kind: DefinitionKind::Method, line_start: 25, line_end: 40,
            parent: Some("CheckoutHandler".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\OrderProcessor.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\CheckoutHandler.cs")), 1);

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(3, vec![CallSite {
        method_name: "SubmitAsync".to_string(),
        receiver_type: Some("OrderProcessor".to_string()),
        line: 30,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![
            "C:\\src\\OrderProcessor.cs".to_string(),
            "C:\\src\\CheckoutHandler.cs".to_string(),
        ],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls, ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["SubmitAsync"],
        "class": "OrderProcessor",
        "depth": 1
    }));
    assert!(!result.is_error, "xray_callers should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty(),
        "Call tree should find caller through m_orderProcessor field prefix. Got: {}",
        serde_json::to_string_pretty(&output).unwrap());
    assert_eq!(tree[0]["method"], "HandleRequest");
    assert_eq!(tree[0]["class"], "CheckoutHandler");
}

#[test]
fn test_xray_callers_field_prefix_underscore() {
    let mut content_idx = HashMap::new();
    content_idx.insert("getuserasync".to_string(), vec![
        Posting { file_id: 0, lines: vec![15] },
        Posting { file_id: 1, lines: vec![15] },
    ]);
    content_idx.insert("userservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
    ]);
    content_idx.insert("_userservice".to_string(), vec![
        Posting { file_id: 1, lines: vec![3, 15] },
    ]);

    let trigram = build_trigram_index(&content_idx);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec!["C:\\src\\UserService.cs".to_string(), "C:\\src\\AccountController.cs".to_string()],
        index: content_idx, total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50, 50],
        trigram, ..Default::default()
    };

    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "UserService".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "GetUserAsync".to_string(),
            kind: DefinitionKind::Method, line_start: 15, line_end: 30,
            parent: Some("UserService".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "AccountController".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 30,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "GetAccount".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 25,
            parent: Some("AccountController".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\UserService.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\AccountController.cs")), 1);

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(3, vec![CallSite {
        method_name: "GetUserAsync".to_string(),
        receiver_type: Some("UserService".to_string()),
        line: 15,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec!["C:\\src\\UserService.cs".to_string(), "C:\\src\\AccountController.cs".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls, ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["GetUserAsync"],
        "class": "UserService",
        "depth": 1
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty(), "Should find caller through _userService field prefix");
    assert_eq!(tree[0]["method"], "GetAccount");
    assert_eq!(tree[0]["class"], "AccountController");
}

#[test]
fn test_xray_callers_no_trigram_no_regression() {
    let ctx = make_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["ExecuteQueryAsync"],
        "class": "ResilientClient",
        "depth": 1
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["summary"]["searchTimeMs"].as_f64().is_some());
}

#[test]
fn test_xray_callers_multi_ext_filter() {
    let ctx = make_ctx_with_defs();
    let multi_ext_ctx = HandlerContext {
        index: ctx.index.clone(),
        def_index: ctx.def_index.clone(),
        workspace: ctx.workspace.clone(),
        server_ext: "cs,xml,sql".to_string(),
        ..Default::default()
    };

    let result = dispatch_tool(&multi_ext_ctx, "xray_callers", &json!({
        "method": ["ExecuteQueryAsync"],
        "depth": 1
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty(),
        "Multi-ext server_ext should NOT filter out .cs files. Got empty callTree.");
}
#[test]
fn test_resolve_call_site_with_class_scope() {
    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "ServiceA".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![],
            base_types: vec!["IService".to_string()],
        },
        DefinitionEntry {
            file_id: 0, name: "Execute".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("ServiceA".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "ServiceB".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![],
            base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "Execute".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("ServiceB".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut base_type_index: HashMap<String, Vec<u32>> = HashMap::new();

    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
        for bt in &def.base_types {
            base_type_index.entry(bt.to_lowercase()).or_default().push(idx);
        }
    }

    let def_index = DefinitionIndex {
        root: ".".to_string(),
        created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec!["a.cs".to_string(), "b.cs".to_string()],
        definitions,
        name_index,
        kind_index,
        attribute_index: HashMap::new(),
        base_type_index,
        file_index,
        path_to_id: HashMap::new(),
        method_calls: HashMap::new(), ..Default::default()
    };

    let call_a = CallSite {
        method_name: "Execute".to_string(),
        receiver_type: Some("ServiceA".to_string()),
        line: 5,
        call_kind: Default::default(),
        receiver_is_generic: false,
            };
    let resolved_a = resolve_call_site(&call_a, &def_index, None);
    assert_eq!(resolved_a.len(), 1);
    assert_eq!(def_index.definitions[resolved_a[0] as usize].parent.as_deref(), Some("ServiceA"));

    let call_b = CallSite {
        method_name: "Execute".to_string(),
        receiver_type: Some("ServiceB".to_string()),
        line: 10,
        call_kind: Default::default(),
        receiver_is_generic: false,
            };
    let resolved_b = resolve_call_site(&call_b, &def_index, None);
    assert_eq!(resolved_b.len(), 1);
    assert_eq!(def_index.definitions[resolved_b[0] as usize].parent.as_deref(), Some("ServiceB"));

    let call_no_recv = CallSite {
        method_name: "Execute".to_string(),
        receiver_type: None,
        line: 15,
        call_kind: Default::default(),
        receiver_is_generic: false,
            };
    let resolved_none = resolve_call_site(&call_no_recv, &def_index, None);
    assert!(resolved_none.is_empty());

    let call_iface = CallSite {
        method_name: "Execute".to_string(),
        receiver_type: Some("IService".to_string()),
        line: 20,
        call_kind: Default::default(),
        receiver_is_generic: false,
            };
    let resolved_iface = resolve_call_site(&call_iface, &def_index, None);
    assert!(!resolved_iface.is_empty());
    assert!(resolved_iface.iter().any(|&di| {
        def_index.definitions[di as usize].parent.as_deref() == Some("ServiceA")
    }));
}

// ─── xray_callers "down" direction + class filter tests ────────────

#[test]
fn test_xray_callers_down_class_filter() {
    let definitions = vec![
        DefinitionEntry { file_id: 0, name: "IndexSearchService".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 900, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 0, name: "SearchInternalAsync".to_string(), kind: DefinitionKind::Method, line_start: 766, line_end: 833, parent: Some("IndexSearchService".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 0, name: "ShouldIssueVectorSearch".to_string(), kind: DefinitionKind::Method, line_start: 200, line_end: 220, parent: Some("IndexSearchService".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 1, name: "IndexedSearchQueryExecuter".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 400, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 1, name: "SearchInternalAsync".to_string(), kind: DefinitionKind::Method, line_start: 328, line_end: 341, parent: Some("IndexedSearchQueryExecuter".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 1, name: "TraceInformation".to_string(), kind: DefinitionKind::Method, line_start: 50, line_end: 55, parent: Some("IndexedSearchQueryExecuter".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(1, vec![CallSite { method_name: "ShouldIssueVectorSearch".to_string(), receiver_type: None, line: 780, call_kind: Default::default(), receiver_is_generic: false }]);
    method_calls.insert(4, vec![CallSite { method_name: "TraceInformation".to_string(), receiver_type: None, line: 333, call_kind: Default::default(), receiver_is_generic: false }]);

    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\IndexSearchService.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\IndexedSearchQueryExecuter.cs")), 1);

    let def_index = DefinitionIndex {
        root: ".".to_string(), extensions: vec!["cs".to_string()],
        files: vec!["C:\\src\\IndexSearchService.cs".to_string(), "C:\\src\\IndexedSearchQueryExecuter.cs".to_string()],
        definitions, name_index, kind_index,
        file_index, path_to_id, method_calls,
        ..Default::default()
    };

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec!["C:\\src\\IndexSearchService.cs".to_string(), "C:\\src\\IndexedSearchQueryExecuter.cs".to_string()],
        index: HashMap::new(), total_tokens: 0, extensions: vec!["cs".to_string()],
        file_token_counts: vec![100, 100], ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    let result = dispatch_tool(&ctx, "xray_callers", &json!({ "method": ["SearchInternalAsync"], "class": "IndexSearchService", "direction": "down", "depth": 1 }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    let callee_names: Vec<&str> = tree.iter().filter_map(|n| n["method"].as_str()).collect();
    assert!(callee_names.contains(&"ShouldIssueVectorSearch"));
    assert!(!callee_names.contains(&"TraceInformation"));

    let result2 = dispatch_tool(&ctx, "xray_callers", &json!({ "method": ["SearchInternalAsync"], "class": "IndexedSearchQueryExecuter", "direction": "down", "depth": 1 }));
    assert!(!result2.is_error);
    let output2: Value = serde_json::from_str(&result2.content[0].text).unwrap();
    let tree2 = output2["callTree"].as_array().unwrap();
    let callee_names2: Vec<&str> = tree2.iter().filter_map(|n| n["method"].as_str()).collect();
    assert!(callee_names2.contains(&"TraceInformation"));
    assert!(!callee_names2.contains(&"ShouldIssueVectorSearch"));

    let result3 = dispatch_tool(&ctx, "xray_callers", &json!({ "method": ["SearchInternalAsync"], "direction": "down", "depth": 1 }));
    assert!(!result3.is_error);
    let output3: Value = serde_json::from_str(&result3.content[0].text).unwrap();
    let tree3 = output3["callTree"].as_array().unwrap();
    let callee_names3: Vec<&str> = tree3.iter().filter_map(|n| n["method"].as_str()).collect();
    assert!(callee_names3.contains(&"ShouldIssueVectorSearch"));
    assert!(callee_names3.contains(&"TraceInformation"));
    assert!(output3.get("warning").is_some());
}

#[test]
fn test_xray_callers_interface_duplicate_does_not_consume_total_budget() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let source_file = root.join("InterfaceDuplicate.cs");
    std::fs::write(
        &source_file,
        r#"public interface ITarget {
    void Execute();
}
public sealed class Target : ITarget {
    public void Execute() { }
}
public sealed class Caller {
    public void Call(Target concrete, ITarget contract) {
        concrete.Execute();
        contract.Execute();
    }
}
"#,
    )
    .unwrap();

    let mut definition_index = DefinitionIndex {
        root: root.to_string_lossy().to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    crate::definitions::update_file_definitions(&mut definition_index, &source_file);
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "cs".to_string(),
        threads: 1,
        ..Default::default()
    })
    .unwrap();
    let context = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(definition_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(
            root.to_string_lossy().to_string(),
        ))),
        server_ext: "cs".to_string(),
        ..Default::default()
    };

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["Execute"],
            "class": "ITarget",
            "depth": 1,
            "resolveInterfaces": true,
            "maxCallersPerLevel": 10,
            "maxTotalNodes": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);

    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["callTree"].as_array().unwrap().len(), 1, "{output:#}");
    let status = &output["resultStatus"];
    assert_eq!(status["status"], "complete", "{output:#}");
    assert_eq!(status["complete"], true, "{output:#}");
    assert_eq!(status["totalKnown"], true, "{output:#}");
    assert_eq!(status["shown"]["nodes"], 1, "{output:#}");
    assert_eq!(status["total"]["nodes"], 1, "{output:#}");
    assert_eq!(status["omitted"]["nodes"], 0, "{output:#}");

    let batch_result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["Execute", "Missing"],
            "class": "ITarget",
            "depth": 1,
            "resolveInterfaces": true,
            "maxCallersPerLevel": 10,
            "maxTotalNodes": 1
        }),
    );
    assert!(!batch_result.is_error, "{}", batch_result.content[0].text);
    let batch_output: Value = serde_json::from_str(&batch_result.content[0].text).unwrap();
    assert_eq!(batch_output["results"][0]["nodesInTree"], 1, "{batch_output:#}");
    assert_eq!(batch_output["results"][0]["truncated"], false, "{batch_output:#}");
    assert_eq!(batch_output["resultStatus"]["status"], "complete", "{batch_output:#}");
    assert_eq!(batch_output["resultStatus"]["totalKnown"], true, "{batch_output:#}");
    assert_eq!(batch_output["resultStatus"]["omitted"]["nodes"], 0, "{batch_output:#}");

    for methods in [vec!["Execute"], vec!["Execute", "Missing"]] {
        let zero_result = dispatch_tool(
            &context,
            "xray_callers",
            &json!({
                "method": methods,
                "class": "ITarget",
                "depth": 1,
                "resolveInterfaces": true,
                "maxCallersPerLevel": 0,
                "maxTotalNodes": 10
            }),
        );
        assert!(!zero_result.is_error, "{}", zero_result.content[0].text);
        let zero_output: Value = serde_json::from_str(&zero_result.content[0].text).unwrap();
        let status = &zero_output["resultStatus"];
        assert_eq!(status["status"], "partial", "{zero_output:#}");
        assert_eq!(status["totalKnown"], false, "{zero_output:#}");
        assert_eq!(status["shown"]["nodes"], 0, "{zero_output:#}");
        assert_eq!(status["total"]["nodes"], 1, "{zero_output:#}");
        assert_eq!(status["omitted"]["nodes"], 1, "{zero_output:#}");
        assert_eq!(zero_output["summary"]["callersDroppedPerLevel"], 1, "{zero_output:#}");
    }
}

#[test]
fn test_xray_callers_down_respects_resolve_interfaces_policy() {
    fn tree_contains(nodes: &[Value], class_name: &str, method_name: &str) -> bool {
        nodes.iter().any(|node| {
            (node["class"] == class_name && node["method"] == method_name)
                || node["callees"]
                    .as_array()
                    .is_some_and(|children| tree_contains(children, class_name, method_name))
        })
    }
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let source_file = root.join("ResolveInterfacesDown.cs");
    std::fs::write(
        &source_file,
        r#"public interface IDispatch {
    void Ping();
}
public sealed class DispatchImpl : IDispatch {
    public void Ping() { PingTarget(); }
    private void PingTarget() { }
}
public sealed class DispatchCaller {
    public void Call(IDispatch dispatch) { dispatch.Ping(); }
}
public sealed class ImplementationCaller {
    public void Call(DispatchImpl dispatch) { dispatch.Ping(); }
}
public sealed class DispatchRoot {
    public void Start(DispatchCaller caller, IDispatch dispatch) { caller.Call(dispatch); }
}
public class BaseDispatch {
    public virtual void Route() { }
}
public sealed class DerivedDispatch : BaseDispatch {
    public override void Route() { RouteTarget(); }
    private void RouteTarget() { }
}
public sealed class ConcreteCaller {
    public void Call(BaseDispatch dispatch) { dispatch.Route(); }
}
public interface IGenericDispatch<T> {
    void Send();
}
public sealed class GenericDispatchImpl : IGenericDispatch<string> {
    public void Send() { GenericTarget(); }
    private void GenericTarget() { }
}
public sealed class GenericDispatchCaller {
    public void Call(IGenericDispatch<string> dispatch) { dispatch.Send(); }
}
"#,
    )
    .unwrap();

    let mut definition_index = DefinitionIndex {
        root: root.to_string_lossy().to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    crate::definitions::update_file_definitions(&mut definition_index, &source_file);
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "cs".to_string(),
        threads: 1,
        ..Default::default()
    })
    .unwrap();
    let context = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(definition_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(
            root.to_string_lossy().to_string(),
        ))),
        server_ext: "cs".to_string(),
        ..Default::default()
    };

    let query = |class_name: &str,
                 method_name: &str,
                 resolve_interfaces: bool,
                 max_total_nodes: usize| {
        let result = dispatch_tool(
            &context,
            "xray_callers",
            &json!({
                "method": [method_name],
                "class": class_name,
                "direction": "down",
                "depth": 3,
                "resolveInterfaces": resolve_interfaces,
                "maxCallersPerLevel": 10,
                "maxTotalNodes": max_total_nodes
            }),
        );
        assert!(!result.is_error, "{}", result.content[0].text);
        serde_json::from_str::<Value>(&result.content[0].text).unwrap()
    };

    let direct_only = query("DispatchCaller", "Call", false, 1);
    assert_eq!(direct_only["query"]["resolveInterfaces"], false, "{direct_only:#}");
    let direct_tree = direct_only["callTree"].as_array().unwrap();
    assert_eq!(direct_tree.len(), 1, "{direct_only:#}");
    assert_eq!(direct_tree[0]["class"], "IDispatch", "{direct_only:#}");
    assert_eq!(direct_tree[0]["method"], "Ping", "{direct_only:#}");
    assert!(direct_tree[0].get("callees").is_none(), "{direct_only:#}");
    assert_eq!(direct_only["resultStatus"]["status"], "complete", "{direct_only:#}");
    assert_eq!(direct_only["resultStatus"]["total"]["nodes"], 1, "{direct_only:#}");
    assert_eq!(direct_only["resultStatus"]["omitted"]["nodes"], 0, "{direct_only:#}");

    let expanded = query("DispatchCaller", "Call", true, 20);
    assert_eq!(expanded["query"]["resolveInterfaces"], true, "{expanded:#}");
    let expanded_tree = expanded["callTree"].as_array().unwrap();
    let implementation = expanded_tree
        .iter()
        .find(|node| node["class"] == "DispatchImpl" && node["method"] == "Ping")
        .unwrap_or_else(|| panic!("implementation missing: {expanded:#}"));
    assert!(
        implementation["callees"]
            .as_array()
            .is_some_and(|nodes| nodes.iter().any(|node| node["method"] == "PingTarget")),
        "{expanded:#}"
    );

    let generic_direct = query("GenericDispatchCaller", "Call", false, 20);
    let generic_direct_tree = generic_direct["callTree"].as_array().unwrap();
    assert!(
        tree_contains(generic_direct_tree, "IGenericDispatch", "Send"),
        "{generic_direct:#}"
    );
    assert!(
        !tree_contains(generic_direct_tree, "GenericDispatchImpl", "Send"),
        "{generic_direct:#}"
    );
    assert!(
        !tree_contains(generic_direct_tree, "GenericDispatchImpl", "GenericTarget"),
        "{generic_direct:#}"
    );

    let generic_expanded = query("GenericDispatchCaller", "Call", true, 20);
    let generic_expanded_tree = generic_expanded["callTree"].as_array().unwrap();
    assert!(
        tree_contains(generic_expanded_tree, "GenericDispatchImpl", "GenericTarget"),
        "{generic_expanded:#}"
    );

    let mid_tree_direct = query("DispatchRoot", "Start", false, 20);
    let mid_tree_direct_nodes = mid_tree_direct["callTree"].as_array().unwrap();
    assert!(tree_contains(mid_tree_direct_nodes, "IDispatch", "Ping"), "{mid_tree_direct:#}");
    assert!(
        !tree_contains(mid_tree_direct_nodes, "DispatchImpl", "Ping"),
        "{mid_tree_direct:#}"
    );
    assert!(
        !tree_contains(mid_tree_direct_nodes, "DispatchImpl", "PingTarget"),
        "{mid_tree_direct:#}"
    );

    let mid_tree_expanded = query("DispatchRoot", "Start", true, 20);
    let mid_tree_expanded_nodes = mid_tree_expanded["callTree"].as_array().unwrap();
    assert!(
        tree_contains(mid_tree_expanded_nodes, "DispatchImpl", "PingTarget"),
        "{mid_tree_expanded:#}"
    );

    let concrete_direct = query("ConcreteCaller", "Call", false, 20);
    let concrete_expanded = query("ConcreteCaller", "Call", true, 20);
    assert_eq!(
        concrete_direct["callTree"], concrete_expanded["callTree"],
        "concrete inheritance must not depend on resolveInterfaces"
    );

    let batch_result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["Call", "Missing"],
            "class": "DispatchCaller",
            "direction": "down",
            "depth": 3,
            "resolveInterfaces": false,
            "maxCallersPerLevel": 10,
            "maxTotalNodes": 20
        }),
    );
    assert!(!batch_result.is_error, "{}", batch_result.content[0].text);
    let batch_output: Value = serde_json::from_str(&batch_result.content[0].text).unwrap();
    assert_eq!(batch_output["query"]["resolveInterfaces"], false, "{batch_output:#}");

    let query_up = |resolve_interfaces| {
        let result = dispatch_tool(
            &context,
            "xray_callers",
            &json!({
                "method": ["Ping"],
                "class": "IDispatch",
                "direction": "up",
                "depth": 2,
                "resolveInterfaces": resolve_interfaces,
                "maxCallersPerLevel": 10,
                "maxTotalNodes": 20
            }),
        );
        assert!(!result.is_error, "{}", result.content[0].text);
        serde_json::from_str::<Value>(&result.content[0].text).unwrap()
    };

    let up_direct = query_up(false);
    assert_eq!(up_direct["query"]["resolveInterfaces"], false, "{up_direct:#}");
    let up_direct_nodes = up_direct["callTree"].as_array().unwrap();
    assert!(tree_contains(up_direct_nodes, "DispatchCaller", "Call"), "{up_direct:#}");
    assert!(
        !tree_contains(up_direct_nodes, "ImplementationCaller", "Call"),
        "{up_direct:#}"
    );

    let up_expanded = query_up(true);
    assert_eq!(up_expanded["query"]["resolveInterfaces"], true, "{up_expanded:#}");
    let up_expanded_nodes = up_expanded["callTree"].as_array().unwrap();
    assert!(tree_contains(up_expanded_nodes, "DispatchCaller", "Call"), "{up_expanded:#}");
    assert!(
        tree_contains(up_expanded_nodes, "ImplementationCaller", "Call"),
        "{up_expanded:#}"
    );
}

#[test]
fn test_xray_callers_direct_receiver_types() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let source_file = root.join("InlineReceivers.cs");
    std::fs::write(
        &source_file,
        r#"public sealed class NoArgTarget {
    public void Execute() { }
}
public sealed class ArgTarget {
    public ArgTarget(int first, int second) { }
    public void Execute() { }
}
public sealed class ParameterTarget {
    public void Execute() { }
}
public sealed class UnrelatedTarget {
    public void Execute() { }
}
namespace TestTypes {
    public sealed class GenericTarget<T> {
        public void Execute() { }
    }
}
public sealed class InlineReceiverCaller {
    private readonly UnrelatedTarget target = new UnrelatedTarget();
    public void NoArgs() => new NoArgTarget().Execute();
    public void WithArgs(int first, int second) => new ArgTarget(first, second).Execute();
    public void Generic() => new TestTypes.GenericTarget<System.String>().Execute();
    public void Parameter(ParameterTarget target) => target.Execute();
    public void NullConditional(ParameterTarget? target) => target?.Execute();
    public void SameTernary(bool condition, ParameterTarget first, ParameterTarget second) =>
        (condition ? first : second).Execute();
    public void DifferentTernary(bool condition, ParameterTarget first, UnrelatedTarget second) =>
        (condition ? first : second).Execute();
    public void SameCoalescing(ParameterTarget? first, ParameterTarget fallback) =>
        (first ?? fallback).Execute();
    public void DifferentCoalescing(ParameterTarget? first, UnrelatedTarget fallback) =>
        (first ?? fallback).Execute();
}
"#,
    )
    .unwrap();

    let mut definition_index = DefinitionIndex {
        root: root.to_string_lossy().to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    crate::definitions::update_file_definitions(&mut definition_index, &source_file);
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "cs".to_string(),
        threads: 1,
        ..Default::default()
    })
    .unwrap();
    let context = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(definition_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(
            root.to_string_lossy().to_string(),
        ))),
        server_ext: "cs".to_string(),
        ..Default::default()
    };

    for (class_name, caller_name) in
        [
            ("NoArgTarget", "NoArgs"),
            ("ArgTarget", "WithArgs"),
            ("GenericTarget", "Generic"),
        ]
    {
        let result = dispatch_tool(
            &context,
            "xray_callers",
            &json!({
                "method": ["Execute"],
                "class": class_name,
                "depth": 1
            }),
        );
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let call_tree = output["callTree"].as_array().unwrap();
        assert_eq!(call_tree.len(), 1, "{}", output);
        assert_eq!(
            call_tree[0]["method"].as_str(),
            Some(caller_name),
            "{}",
            output
        );
    }

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["Execute"],
            "class": "ParameterTarget",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let caller_methods: Vec<_> = output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|node| node["method"].as_str())
        .collect();
    assert_eq!(
        caller_methods,
        vec!["Parameter", "NullConditional", "SameTernary", "SameCoalescing"],
        "{}",
        output
    );

    for (method_name, expected_class) in [
        ("SameTernary", Some("ParameterTarget")),
        ("DifferentTernary", None),
        ("SameCoalescing", Some("ParameterTarget")),
        ("DifferentCoalescing", None),
    ] {
        let result = dispatch_tool(
            &context,
            "xray_callers",
            &json!({
                "method": [method_name],
                "class": "InlineReceiverCaller",
                "direction": "down",
                "depth": 1
            }),
        );
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let execute_nodes: Vec<_> = output["callTree"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|node| node["method"].as_str() == Some("Execute"))
            .collect();
        assert_eq!(execute_nodes.len(), 1, "{}", output);
        if let Some(expected_class) = expected_class {
            assert_eq!(
                execute_nodes[0]["nodeKind"].as_str(),
                Some("callee"),
                "{}",
                output
            );
            assert_eq!(
                execute_nodes[0]["class"].as_str(),
                Some(expected_class),
                "{}",
                output
            );
        } else {
            assert_eq!(
                execute_nodes[0]["nodeKind"].as_str(),
                Some("ambiguousCall"),
                "{}",
                output
            );
        }
    }

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["WithArgs"],
            "class": "InlineReceiverCaller",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let execute_nodes: Vec<_> = output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["method"].as_str() == Some("Execute"))
        .collect();
    assert_eq!(execute_nodes.len(), 1, "{}", output);
    assert_eq!(
        execute_nodes[0]["class"].as_str(),
        Some("ArgTarget"),
        "{}",
        output
    );
}

const D20_DI_IMPLEMENTATION_SOURCE: &str = r#"namespace Demo;
public interface IWorkflowMarker { }
public interface IWorkflowManager {
    void Fetch();
}
public sealed class WorkflowManagerBlock : IWorkflowMarker, IWorkflowManager {
    public void Fetch() { }
}
"#;

const D20_DI_CALLER_SOURCE: &str = r#"namespace Demo;
public sealed class WorkflowController {
    private readonly IWorkflowManager _manager;
    public WorkflowController(IWorkflowManager manager) { _manager = manager; }
    public void Handle() {
        _manager
            .Fetch();
    }
}
"#;

const D20_OVERLOAD_SOURCE: &str = r#"namespace Demo {
public sealed class Router {
    public void Route(int value) => IntTarget();
    public void Route(string value) => StringTarget();
    public void CallInt() => Route(1);
    public void CallString() => Route("x");
    public void CallUnknown(dynamic value) => Route(value);
    private readonly Router router = new Router();
    public void CallThroughThis() => this.router.Route(1);
    private void IntTarget() { }
    private void StringTarget() { }
}
}
"#;

const D20_NAMESPACE_SOURCE: &str = r#"namespace One {
public sealed class Collision {
    public void SameName() => OneTarget();
    private void OneTarget() { }
}
}
namespace Two {
public sealed class Collision {
    public void SameName() => TwoTarget();
    private void TwoTarget() { }
}
}
public sealed class NamespaceCaller {
    public void CallOne() => new One.Collision().SameName();
}
"#;


const D20_PRODUCTION_SOURCE: &str = r#"namespace Demo;
public sealed partial class Router {
    public void Route(int value) => IntTarget();
    public void CallUnknown(dynamic value) => Route(value);
    private void IntTarget() { }
}
"#;

const D20_TEST_SOURCE: &str = r#"namespace Demo;
public sealed partial class Router {
    public void Route(string value) => StringTarget();
    private void StringTarget() { }
}
"#;


const D20_EXPLICIT_INTERFACE_SOURCE: &str = r#"namespace Demo;
public interface IFoo { void Run(int value); }
public interface IBar { void Run(int value); }
public sealed class ExplicitRunner : IFoo, IBar {
    void IFoo.Run(int value) { }
    void IBar.Run(int value) { }
}
"#;

const D20_GENERIC_ALIAS_SOURCE: &str = r#"namespace Demo;
public sealed class FormatTarget {
    public void Map(List<int> value) { }
}
"#;

const D20_GENERIC_CANONICAL_SOURCE: &str = r#"namespace Demo;
public sealed class FormatTarget {
    public void Map(List< System.Int32 > value) { }
}
"#;


const D20_PARTIAL_SOURCE: &str = r#"namespace Demo;
public sealed partial class PartialTarget {
    partial void Run();
    partial void Run() { }
}
"#;


const D20_NAMED_ARGUMENT_SOURCE: &str = r#"namespace Demo;
public sealed class Binder {
    public void Pick(int a, string b) => NamedTarget();
    public void Pick(string a, int b) => OtherTarget();
    public void CallNamed() => Pick(b: "x", a: 1);
    private void NamedTarget() { }
    private void OtherTarget() { }
}
"#;

const D20_INTEGER_SUFFIX_SOURCE: &str = r#"namespace Demo;
public sealed class NumericRouter {
    public void Number(int value) => IntTarget();
    public void Number(long value) => LongTarget();
    public void CallLong() => Number(1L);
    private void IntTarget() { }
    private void LongTarget() { }
}
"#;

const D20_NESTED_RECEIVER_SOURCE: &str = r#"namespace Demo;
public sealed class Router { public void Route(int value) { } }
public sealed class OtherRouter { public void Route(int value) { } }
public sealed class Holder { public OtherRouter router = new OtherRouter(); }
public sealed class NestedCaller {
    private readonly Router router = new Router();
    private readonly Holder holder = new Holder();
    public void CallNested() => this.holder.router.Route(1);
}
"#;

const D20_MULTIPLE_BODIES_SOURCE: &str = r#"namespace Demo;
public sealed partial class ConditionalTarget {
#if FIRST
    public void Run() => FirstTarget();
#else
    public void Run() => SecondTarget();
#endif
    private void FirstTarget() { }
    private void SecondTarget() { }
}
"#;


const D20_PARAMS_SOURCE: &str = r#"namespace Demo;
public sealed class ParamsTarget {
    public void Pack(params int[] values) => ParamsBody();
    public void Pack(string value) => StringBody();
    public void CallExpanded() => Pack(1, 2);
    private void ParamsBody() { }
    private void StringBody() { }
}
"#;


const D20_DIRECT_THIS_SOURCE: &str = r#"namespace Demo;
public sealed class SelfTarget {
    public void Route(int value) => SelfBody();
    public void CallSelf() => this.Route(1);
    private void SelfBody() { }
}
public sealed class OtherTarget {
    public void Route(int value) { }
}
"#;

const D20_BASE_SOURCE: &str = r#"namespace Demo;
public class BaseTarget {
    public virtual void Route(int value) => BaseBody();
    private void BaseBody() { }
}
public sealed class DerivedTarget : BaseTarget {
    public override void Route(int value) { }
    public void CallBase() => base.Route(1);
}
public sealed class OtherTarget {
    public void Route(int value) { }
}
"#;

fn d20_callers_context(
    root: &std::path::Path,
    file_name: &str,
    source: &str,
) -> HandlerContext {
    d20_callers_context_files(root, &[(file_name, source)])
}

fn d20_callers_context_files(
    root: &std::path::Path,
    files: &[(&str, &str)],
) -> HandlerContext {
    d20_callers_context_extensions(root, files, "cs")
}

fn d20_callers_context_extensions(
    root: &std::path::Path,
    files: &[(&str, &str)],
    extensions: &str,
) -> HandlerContext {
    let mut definition_index = DefinitionIndex {
        root: root.to_string_lossy().to_string(),
        extensions: extensions.split(',').map(str::to_string).collect(),
        ..Default::default()
    };
    for (file_name, source) in files {
        let source_file = root.join(file_name);
        std::fs::create_dir_all(source_file.parent().unwrap()).unwrap();
        std::fs::write(&source_file, source).unwrap();
        crate::definitions::update_file_definitions(&mut definition_index, &source_file);
    }
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: extensions.to_string(),
        threads: 1,
        ..Default::default()
    })
    .unwrap();

    HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(definition_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(
            root.to_string_lossy().to_string(),
        ))),
        server_ext: extensions.to_string(),
        ..Default::default()
    }
}

#[test]
fn test_dispatch_callers_waits_for_content_then_finds_caller() {
    use std::sync::atomic::Ordering;

    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let ctx = d20_callers_context_files(&root, &[
        ("Worker.cs", "class Worker {\n  public void Run(int value) {}\n}\n"),
        ("Main.cs", "class Main {\n  void Go(Worker w) { w.Run(1); }\n}\n"),
    ]);
    let args = json!({"method": ["Run"], "class": "Worker", "direction": "up"});
    let content = std::mem::take(&mut *ctx.index.write().unwrap());
    ctx.content_ready.store(false, Ordering::Release);
    let pending = dispatch_tool(&ctx, "xray_callers", &args);
    assert!(pending.is_error, "{}", pending.content[0].text);
    let body: Value = serde_json::from_str(&pending.content[0].text).unwrap();
    assert_eq!(body["error"], "INDEX_BUILDING");
    assert_eq!(body["phase"], "content");
    assert!(body.get("callTree").is_none());

    let definitions = dispatch_tool(&ctx, "xray_definitions", &json!({"name": ["Run"]}));
    assert!(!definitions.is_error, "{}", definitions.content[0].text);

    *ctx.index.write().unwrap() = content;
    ctx.content_ready.store(true, Ordering::Release);
    let ready = dispatch_tool(&ctx, "xray_callers", &args);
    assert!(!ready.is_error, "{}", ready.content[0].text);
    let body: Value = serde_json::from_str(&ready.content[0].text).unwrap();
    assert_eq!(body["callTree"][0]["class"], "Main");
    assert_eq!(body["callTree"][0]["method"], "Go");

    let empty = dispatch_tool(&ctx, "xray_callers", &json!({"method": ["Go"], "class": "Main"}));
    assert!(!empty.is_error, "{}", empty.content[0].text);
    let body: Value = serde_json::from_str(&empty.content[0].text).unwrap();
    assert_eq!(body["callTree"], json!([]));
    assert_eq!(body["resultStatus"]["complete"], true);
}

fn d20_symbol_id(context: &HandlerContext, method: &str, signature_fragment: &str) -> String {
    let index = context.def_index.as_ref().unwrap().read().unwrap();
    let definition_index = index.name_index[&method.to_lowercase()]
        .iter()
        .copied()
        .find(|&candidate| {
            index.definitions[candidate as usize].signature.as_deref()
                .is_some_and(|signature| signature.contains(signature_fragment))
        })
        .unwrap();
    index.csharp_semantics.symbol_id_for_definition(definition_index)
        .unwrap()
        .as_public_id()
}

#[test]
fn test_d20_call_int_resolves_only_int_overload() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallInt"],
            "class": "Router",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let route_nodes: Vec<_> = output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["method"].as_str() == Some("Route"))
        .collect();

    assert_eq!(route_nodes.len(), 1, "{}", output);
    assert_eq!(route_nodes[0]["line"].as_u64(), Some(3), "{}", output);
}

#[test]
fn test_d20_call_string_resolves_only_string_overload() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallString"],
            "class": "Router",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let route_nodes: Vec<_> = output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["method"].as_str() == Some("Route"))
        .collect();

    assert_eq!(route_nodes.len(), 1, "{}", output);
    assert_eq!(route_nodes[0]["line"].as_u64(), Some(4), "{}", output);
}

#[test]
fn test_d20_this_field_receiver_uses_declared_type() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallThroughThis"],
            "class": "Router",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let route_nodes: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"].as_str() == Some("Route"))
        .collect();
    assert_eq!(route_nodes.len(), 1, "{}", output);
    assert_eq!(route_nodes[0]["line"].as_u64(), Some(3), "{}", output);
}

#[test]
fn test_d20_production_only_filters_test_overload_before_resolution() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_files(
        &root,
        &[
            ("Router.cs", D20_PRODUCTION_SOURCE),
            ("Router_tests.cs", D20_TEST_SOURCE),
        ],
    );

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallUnknown"],
            "class": "Router",
            "direction": "down",
            "depth": 1,
            "productionOnly": true
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let route_nodes: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"].as_str() == Some("Route"))
        .collect();
    assert_eq!(route_nodes.len(), 1, "{}", output);
    assert_eq!(route_nodes[0]["file"].as_str(), Some("Router.cs"), "{}", output);
    assert!(!output["resultStatus"]["reasons"].as_array().unwrap().iter()
        .any(|reason| reason.as_str() == Some("ambiguous_overload")), "{}", output);
}

#[test]
fn test_d20_direct_this_call_uses_current_type() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(
        &root,
        "D20DirectThis.cs",
        D20_DIRECT_THIS_SOURCE,
    );

    {
        let index = context.def_index.as_ref().unwrap().read().unwrap();
        let caller = index.name_index["callself"][0];
        let shape = index.csharp_semantics.call_shape(caller, 0).unwrap();
        let crate::definitions::CSharpTypeEvidence::Exact(receiver) = shape.receiver else {
            panic!("{shape:?}");
        };
        assert_eq!(index.csharp_semantics.strings.get(receiver), Some("Demo.SelfTarget"));
        assert!(!shape.base_receiver);
    }

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallSelf"],
            "class": "SelfTarget",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let route_nodes: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"].as_str() == Some("Route"))
        .collect();
    assert_eq!(route_nodes.len(), 1, "{}", output);
    assert_eq!(route_nodes[0]["nodeKind"].as_str(), Some("callee"), "{}", output);
    assert_eq!(route_nodes[0]["class"].as_str(), Some("SelfTarget"), "{}", output);
}

#[test]
fn test_d20_base_call_selects_base_without_dispatch_expansion() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Base.cs", D20_BASE_SOURCE);

    {
        let index = context.def_index.as_ref().unwrap().read().unwrap();
        let caller = index.name_index["callbase"][0];
        let shape = index.csharp_semantics.call_shape(caller, 0).unwrap();
        let crate::definitions::CSharpTypeEvidence::Exact(receiver) = shape.receiver else {
            panic!("{shape:?}");
        };
        assert_eq!(index.csharp_semantics.strings.get(receiver), Some("BaseTarget"));
        assert!(shape.base_receiver);
    }

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallBase"],
            "class": "DerivedTarget",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let route_nodes: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"].as_str() == Some("Route"))
        .collect();
    assert_eq!(route_nodes.len(), 1, "{}", output);
    assert_eq!(route_nodes[0]["nodeKind"].as_str(), Some("callee"), "{}", output);
    assert_eq!(route_nodes[0]["class"].as_str(), Some("BaseTarget"), "{}", output);
}


#[test]
fn test_d20_named_arguments_bind_by_parameter_name() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Named.cs", D20_NAMED_ARGUMENT_SOURCE);

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallNamed"],
            "class": "Binder",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let pick_nodes: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"].as_str() == Some("Pick"))
        .collect();
    assert_eq!(pick_nodes.len(), 1, "{}", output);
    assert_eq!(pick_nodes[0]["line"].as_u64(), Some(3), "{}", output);
}

fn csharp_target_lines(source: &str) -> Vec<u64> {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "Binding.cs", source);
    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["Caller"],
            "class": "Binder",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let mut lines: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"] == "Target" && node["nodeKind"] == "callee")
        .map(|node| node["line"].as_u64().unwrap())
        .collect();
    lines.sort_unstable();
    lines
}

#[test]
fn test_csharp_argument_binding_follows_modifier_and_name_rules() {
    let cases = [
        ("in int value", "in local", true),
        ("in int value", "local", true),
        ("in int value", "ref local", true),
        ("in int value", "out local", false),
        ("ref readonly int value", "in local", true),
        ("ref readonly int value", "ref local", true),
        ("ref readonly int value", "local", true),
        ("ref readonly int value", "out local", false),
        ("ref int value", "ref local", true),
        ("ref int value", "local", false),
        ("ref int value", "in local", false),
        ("out int value", "out local", true),
        ("out int value", "ref local", false),
        ("out int value", "out var created", true),
        ("out int value", "value: out _", true),
        ("ref int value", "ref items[0]", true),
        ("ref int value", "ref this.field", true),
        ("scoped ref int value", "ref local", true),
        ("ref Item value", "ref item", true),
        ("ref Item value", "item", false),
        ("ref readonly Item value", "item", true),
        ("scoped ref Span<int> value", "ref span", true),
        ("scoped ref Span<int> value", "span", false),
        ("System.Action value", "() => Other(out local)", true),
        ("int value", "in local", false),
        ("int @value", "value: 1", true),
        ("int value", "@value: 1", true),
        ("int @value", "@value: 1", true),
        ("int value", "Value: 1", false),
        ("in int @value", "value: in local", true),
        // Words inside an expression or a default value are not modifiers.
        ("string value", "\"ran out of space in ref data\"", true),
        ("string value = \"runs out of b\"", "\"x\"", true),
        ("object value", "from item in items select item", true),
    ];
    let mut failures = Vec::new();
    for (parameter, argument, binds) in cases {
        let source = format!(
            "class Binder {{\n    private void Target({parameter}) {{}}\n    public void Caller() {{ int local = 1; Target({argument}); }}\n}}\n",
        );
        let expected: &[u64] = if binds { &[2] } else { &[] };
        let actual = csharp_target_lines(&source);
        if actual != expected {
            failures.push(format!(
                "parameter `{parameter}`, argument `{argument}`: expected {expected:?}, got {actual:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn test_csharp_unmodified_argument_prefers_by_value_overload() {
    for (argument, expected) in [("local", 2), ("in local", 3)] {
        let source = format!(
            "class Binder {{\n    void Target(int value) {{}}\n    void Target(in int value) {{}}\n    public void Caller() {{ int local = 1; Target({argument}); }}\n}}\n",
        );
        assert_eq!(csharp_target_lines(&source), [expected], "argument `{argument}`");
    }
}

#[test]
fn test_csharp_by_value_preference_spans_partial_type_parts() {
    let source = "partial class Binder {\n    void Target(int value) {}\n    public void Caller() { int local = 1; Target(local); }\n}\npartial class Binder {\n    void Target(in int value) {}\n}\n";
    assert_eq!(csharp_target_lines(source), [2]);
}

#[test]
fn test_csharp_by_value_overload_does_not_hide_interface_implementation() {
    let source = "interface IRouter {\n    void Target(in int value);\n}\nclass Router : IRouter {\n    public void Target(in int value) {}\n    public void Target(int value) {}\n}\nclass Binder {\n    private IRouter router;\n    public void Caller() { int local = 1; router.Target(local); }\n}\n";
    assert_eq!(csharp_target_lines(source), [2, 5]);
}

/// `Caller` in `Binder` calls `Target`. Returns resolved lines, lines reported as
/// ambiguous, and whether the answer claims to be exhaustive.
fn csharp_caller_targets(source: &str) -> (Vec<u64>, Vec<u64>, bool) {
    csharp_caller_targets_in(&[("Binding.cs", source)])
}

fn csharp_caller_targets_in(files: &[(&str, &str)]) -> (Vec<u64>, Vec<u64>, bool) {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_files(&root, files);
    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({ "method": ["Caller"], "class": "Binder", "direction": "down", "depth": 1 }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let sorted_lines = |nodes: Vec<&Value>| {
        let mut lines: Vec<_> = nodes.iter().map(|node| node["line"].as_u64().unwrap()).collect();
        lines.sort_unstable();
        lines
    };
    let targets: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"] == "Target")
        .collect();
    let resolved = targets.iter().copied().filter(|node| node["nodeKind"] == "callee").collect();
    let ambiguous = targets.iter()
        .filter(|node| node["nodeKind"] == "ambiguousCall")
        .flat_map(|node| node["resolution"]["candidates"].as_array().unwrap())
        .collect();
    (
        sorted_lines(resolved),
        sorted_lines(ambiguous),
        output["resultStatus"]["safeForExhaustiveClaims"].as_bool().unwrap(),
    )
}

#[test]
fn test_csharp_ambiguous_candidates_are_ordered_by_distance_from_the_caller() {
    let binder = "class Binder {\n    object Find() { return null; }\n    public void Caller() { Find().Target(1); }\n}\nclass Own { public void Target(object own) {} }\n";
    let mut files = vec![
        ("app/ui/Binding.cs".to_string(), binder.to_string()),
        ("app/ui/Near.cs".to_string(), "class Near { public void Target(object value) {} }".to_string()),
        ("app/Middle.cs".to_string(), "class Middle { public void Target(object value) {} }".to_string()),
    ];
    let expected_files = [
        "Binding.cs", "Near.cs", "Middle.cs",
        "Far10.cs", "Far11.cs", "Far12.cs", "Far13.cs", "Far14.cs", "Far15.cs", "Far16.cs",
    ];
    // (files outside `app`, total candidates, whether the list is cut)
    for (far_files, total, truncated) in [(7, 10, false), (9, 12, true)] {
        files.truncate(3);
        files.extend((10..10 + far_files).map(|number| (
            format!("lib/Far{number}.cs"),
            format!("class Far{number} {{ public void Target(object value) {{}} }}"),
        )));
        let mut order: Vec<(&str, &str)> = files.iter()
            .map(|(name, source)| (name.as_str(), source.as_str()))
            .collect();
        // The order of files in the index must not change the answer.
        for _ in 0..2 {
            order.reverse();
            let temp = tempfile::tempdir().unwrap();
            let root = crate::canonicalize_test_root(temp.path());
            let context = d20_callers_context_files(&root, &order);
            let symbol_id = d20_symbol_id(&context, "Target", "object own");
            for (arguments, node_kind) in [
                (json!({ "method": ["Caller"], "class": "Binder", "direction": "down", "depth": 1 }), "ambiguousCall"),
                (json!({ "targets": [{ "symbolId": symbol_id }], "direction": "up", "depth": 1 }), "ambiguousCaller"),
            ] {
                let result = dispatch_tool(&context, "xray_callers", &arguments);
                assert!(!result.is_error, "{}", result.content[0].text);
                let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
                let resolution = output["callTree"].as_array().unwrap().iter()
                    .find(|node| node["nodeKind"] == node_kind)
                    .map(|node| &node["resolution"])
                    .unwrap_or_else(|| panic!("{output}"));
                let candidates: Vec<_> = resolution["candidates"].as_array().unwrap().iter()
                    .map(|candidate| candidate["file"].as_str().unwrap())
                    .collect();
                assert_eq!(candidates, expected_files, "{node_kind}, {order:?}");
                assert_eq!(resolution["totalCandidates"], total, "{node_kind}");
                assert_eq!(resolution["candidatesTruncated"], truncated, "{node_kind}");
            }
        }
    }
}

#[test]
fn test_csharp_callers_with_the_same_name_and_line_stay_separate() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_files(&root, &[
        ("Target.cs", "namespace Lib;\npublic class Target { public void Do() {} }\n"),
        ("a/Worker.cs", "namespace A;\nclass Worker {\n  public void Run() {\n    new Lib.Target().Do();\n  }\n}\n"),
        ("b/Worker.cs", "namespace B;\nclass Worker {\n  public void Run() {\n    int x = 1;\n    new Lib.Target().Do();\n    new Lib.Target().Do();\n  }\n}\n"),
    ]);
    let symbol_id = d20_symbol_id(&context, "Do", "Do()");
    let query = |arguments: Value| {
        let result = dispatch_tool(&context, "xray_callers", &arguments);
        assert!(!result.is_error, "{}", result.content[0].text);
        serde_json::from_str::<Value>(&result.content[0].text).unwrap()
    };
    let call_lines = |tree: &Value| {
        let mut lines: Vec<_> = tree.as_array().unwrap().iter()
            .map(|node| {
                assert_eq!(node["method"], "Run", "{node}");
                node.get("callSites").cloned().unwrap_or_else(|| json!([node["callSite"]])).to_string()
            })
            .collect();
        lines.sort();
        lines
    };
    for arguments in [
        json!({ "method": ["Do"], "class": "Target", "depth": 1 }),
        json!({ "method": ["Do"], "class": "Target", "depth": 1, "resolveInterfaces": false }),
        json!({ "targets": [{ "symbolId": symbol_id }], "depth": 1 }),
    ] {
        let output = query(arguments);
        assert_eq!(call_lines(&output["callTree"]), ["[4]", "[5,6]"], "{output}");
        assert_eq!(output["resultStatus"]["complete"], true, "{output}");
    }

    let batch = query(json!({ "method": ["Do", "Missing"], "class": "Target", "depth": 1 }));
    assert_eq!(call_lines(&batch["results"][0]["callTree"]), ["[4]", "[5,6]"], "{batch}");

    let page = query(json!({ "method": ["Do"], "class": "Target", "depth": 1, "maxResults": 1 }));
    assert_eq!(page["callTree"].as_array().unwrap().len(), 1, "{page}");
    assert_eq!(page["resultStatus"]["page"]["total"], 2, "{page}");

    let limited = query(json!({ "method": ["Do"], "class": "Target", "depth": 1, "maxCallersPerLevel": 1 }));
    assert_eq!(limited["callTree"].as_array().unwrap().len(), 1, "{limited}");
    assert_eq!(limited["resultStatus"]["complete"], false, "{limited}");
}

/// Callers of the exact method `signature`, as an indented list of `file:line` entries.
fn csharp_exact_caller_tree(files: &[(&str, &str)], signature: &str) -> Vec<String> {
    fn collect(nodes: &Value, level: usize, lines: &mut Vec<String>) {
        for node in nodes.as_array().into_iter().flatten() {
            lines.push(format!("{}{}:{}", "  ".repeat(level), node["file"].as_str().unwrap(), node["line"]));
            collect(&node["callers"], level + 1, lines);
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_files(&root, files);
    let symbol_id = d20_symbol_id(&context, "Run", signature);
    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({ "targets": [{ "symbolId": symbol_id }], "depth": 5 }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let mut lines = Vec::new();
    collect(&output["callTree"], 0, &mut lines);
    lines
}

#[test]
fn test_csharp_exact_root_keeps_callers_of_a_same_named_caller() {
    let target = "namespace A;\nclass Worker {\n  public void Run(int target) {}\n}\n";
    let main = ("Main.cs", "class Main {\n  void Go() { new B.Worker().Run(); }\n}\n");
    for blank_lines in [0, 1] {
        let twin = format!(
            "{}namespace B;\nclass Worker {{\n  public void Run() {{\n    new A.Worker().Run(1);\n  }}\n}}\n",
            "\n".repeat(blank_lines),
        );
        // The order of files in the index must not change the answer.
        for files in [
            [("A.cs", target), ("B.cs", twin.as_str()), main],
            [("B.cs", twin.as_str()), ("A.cs", target), main],
        ] {
            assert_eq!(
                csharp_exact_caller_tree(&files, "int target"),
                [format!("B.cs:{}", 3 + blank_lines), "  Main.cs:2".to_string()],
                "{files:?}",
            );
        }
    }
}

#[test]
fn test_csharp_exact_root_keeps_callers_of_a_calling_overload() {
    // `Direct` calls the target itself, so it must not appear under the overload.
    let main = ("Main.cs", "class Main {\n  void Go() { new Worker().Run(); }\n  void Direct() { new Worker().Run(1); }\n}\n");
    for (overloads, caller_line) in [
        ("  public void Run() => Run(1);\n  public void Run(int target) {}\n", 2),
        ("  public void Run(int target) {}\n  public void Run() { Run(1); }\n", 3),
        ("  public void Run(int target) {}\n  public void Run() {\n    Run(1);\n  }\n", 3),
        ("  public void Run() {\n    Run(1);\n  }\n  public void Run(int target) {}\n", 2),
    ] {
        let worker = format!("class Worker {{\n{overloads}}}\n");
        for files in [[("Worker.cs", worker.as_str()), main], [main, ("Worker.cs", worker.as_str())]] {
            let mut tree = csharp_exact_caller_tree(&files, "int target");
            let direct = tree.iter().position(|line| line == "Main.cs:3").unwrap_or_else(|| panic!("{tree:?}"));
            tree.remove(direct);
            assert_eq!(tree, [format!("Worker.cs:{caller_line}"), "  Main.cs:2".to_string()]);
        }
    }
}

#[test]
fn test_csharp_declaration_line_requires_a_real_call() {
    let source = "class Worker {
  public void Run() => Run(1);
  public void Run(int target) {}
  public void Run(bool flag) { Run(); }
  public void Run(string text) { /* Run(1); */ var label = \"Run(1)\"; }
  public void Repeat() => Repeat();
}";
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "Worker.cs", source);
    let id = d20_symbol_id(&context, "Run", "int target");
    for (args, expected) in [
        (json!({"targets": [{"symbolId": id}], "depth": 1}), vec![2]),
        (json!({"method": ["Run"], "ambiguityPolicy": "legacy", "depth": 1}), vec![2, 4]),
        (json!({"method": ["Repeat"], "class": "Worker", "depth": 5}), vec![6]),
    ] {
        let result = dispatch_tool(&context, "xray_callers", &args);
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let mut lines: Vec<_> = output["callTree"].as_array().unwrap().iter().map(|node| {
            assert_eq!(node["nodeKind"], "caller", "{output}");
            assert_eq!(node["callSite"], node["line"], "{output}");
            assert!(node["callers"].as_array().is_none_or(Vec::is_empty), "{output}");
            node["line"].as_u64().unwrap()
        }).collect();
        lines.sort_unstable();
        assert_eq!(lines, expected, "{output}");
        if args.get("targets").is_some() {
            assert_eq!(output["resultStatus"]["complete"], true, "{output}");
        }
    }
}

#[test]
fn test_csharp_exact_root_keeps_nested_calls_it_cannot_resolve() {
    // The resolver counts comments as arguments, so `Go` fits no overload.
    let worker = ("Worker.cs", "class Worker {\n  public static void Run(bool a, int b, int target) {}\n  public static void Run(bool a, int b) {\n    Run(a, b, 1);\n  }\n}\n");
    let main = ("Main.cs", "class Main {\n  void Go() {\n    Worker.Run(\n      true, // first\n      2 // second\n    );\n  }\n}\n");
    assert_eq!(csharp_exact_caller_tree(&[worker, main], "int target"), ["Worker.cs:3", "  Main.cs:2"]);
}

#[test]
fn test_csharp_interface_walk_keeps_exact_overload_and_unknown_arguments() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "Work.cs", r#"interface IWork {
    void Run(int number);
    void Run(string text);
}
class Worker : IWork {
    public void Run(int value) {}
    public void Run(string value) {}
}
class Other { public void Run(int value) {} }
class Main {
    void ByInt(IWork w) { w.Run(1); }
    void ByText(IWork w, Other other) { w.Run("a"); other.Run(1); }
    void Concrete(Worker w) { w.Run("a"); }
    void Unknown(IWork w, dynamic x) { w.Run(x); }
}"#);
    for (signature, expected) in [
        ("int number", vec!["ByInt", "Unknown"]),
        ("string text", vec!["ByText", "Concrete", "Unknown"]),
        ("int value", vec!["ByInt", "Unknown"]),
        ("string value", vec!["ByText", "Concrete", "Unknown"]),
    ] {
        let symbol_id = d20_symbol_id(&context, "Run", signature);
        let result = dispatch_tool(&context, "xray_callers", &json!({
            "targets": [{ "symbolId": symbol_id }], "depth": 1
        }));
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let mut names: Vec<_> = output["callTree"].as_array().unwrap().iter()
            .map(|node| node["method"].as_str().unwrap()).collect();
        names.sort_unstable();
        assert_eq!(names, expected, "{signature}: {output:#}");
    }
}

#[test]
fn test_csharp_interface_walk_reaches_second_interface_at_depth_one() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "Bridge.cs", r#"interface ILeft { void Run(); }
interface IRight { void Run(); }
class First : ILeft { public void Run() {} }
class Bridge : ILeft, IRight { public void Run() {} }
class Last : IRight { public void Run() {} }
class Main {
    void Go(Last last) { last.Run(); }
}"#);
    for expand in [true, false] {
        let result = dispatch_tool(&context, "xray_callers", &json!({
            "method": ["Run"], "class": "First", "depth": 1, "resolveInterfaces": expand
        }));
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["callTree"].as_array().unwrap().len(), usize::from(expand), "{output:#}");
        if expand { assert_eq!(output["callTree"][0]["method"], "Go"); }
    }
}

#[test]
fn test_csharp_interface_walk_finds_last_of_many_implementations() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let mut source = String::from("interface IJob { void Run(); }\n");
    for i in 0..500 {
        source.push_str(&format!("class C{i} : IJob {{ public void Run() {{}} }}\n"));
    }
    source.push_str("class Main {\n    void Go(C499 job) { job.Run(); }\n}\n");
    let context = d20_callers_context(&root, "Jobs.cs", &source);
    let result = dispatch_tool(&context, "xray_callers", &json!({
        "method": ["Run"], "class": "C0", "depth": 1
    }));
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["callTree"].as_array().unwrap().len(), 1, "{output:#}");
    assert_eq!(output["callTree"][0]["method"], "Go");
    assert_eq!(output["resultStatus"]["complete"], true);
}

#[test]
fn test_csharp_interface_walk_keeps_constructed_generic_implementation() {
    let tree = csharp_exact_caller_tree(&[("Jobs.cs", r#"interface IJob<T> {
    void Run(T item);
}
class Job : IJob<int> {
    public void Run(int number) {}
}
class Main {
    void Go(Job job) { job.Run(1); }
}"#)], "Run(T item");
    assert_eq!(tree, ["Jobs.cs:8"]);
}

#[test]
fn test_csharp_interface_walk_separates_constructed_interfaces() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "Handlers.cs", r#"interface IHandler<T> { void Run(T item); }
class Foo {}
class Bar {}
class FooHandler : IHandler<Foo> { public void Run(Foo target) {} }
class Another : IHandler<Foo> { public void Run(Foo item) {} }
class BarHandler : IHandler<Bar> { public void Run(Bar item) {} }
class Both : IHandler<Foo>, IHandler<Bar> {
    public void Run(Foo item) {}
    public void Run(Bar item) {}
}
class Main {
    void GoFoo(Another h) { h.Run(new Foo()); }
    void GoBar(BarHandler h) { h.Run(new Bar()); }
}"#);
    let id = d20_symbol_id(&context, "Run", "Foo target");
    let open = d20_symbol_id(&context, "Run", "T item");
    for (query, expected) in [
        (json!({ "method": ["Run"], "class": "FooHandler", "depth": 1 }), vec!["GoFoo"]),
        (json!({ "targets": [{ "symbolId": id }], "depth": 1 }), vec!["GoFoo"]),
        (json!({ "targets": [{ "symbolId": open }], "depth": 1 }), vec!["GoBar", "GoFoo"]),
    ] {
        let result = dispatch_tool(&context, "xray_callers", &query);
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let mut names: Vec<_> = output["callTree"].as_array().unwrap().iter()
            .map(|node| node["method"].as_str().unwrap()).collect();
        names.sort_unstable();
        assert_eq!(names, expected, "{query}");
    }
}

#[test]
fn test_csharp_interface_walk_skips_explicit_base_dispatch() {
    let tree = csharp_exact_caller_tree(&[("Work.cs", r#"interface IWork { void Run(int x); }
class Base { public virtual void Run(int x) {} }
class Worker : Base, IWork {
    public override void Run(int target) {
        base.Run(target);
    }
}
class Main {
    void Dispatch(Base b) { b.Run(1); }
}"#)], "Run(int target");
    assert_eq!(tree, ["Work.cs:9"]);
}

#[test]
fn test_csharp_interface_walk_skips_hidden_base_method() {
    let tree = csharp_exact_caller_tree(&[("Work.cs", r#"interface IWork { void Run(int x); }
class Base { public void Run(int x) {} }
class Worker : Base, IWork {
    public new void Run(int target) {}
}
class Main {
    void Dispatch(Base b) { b.Run(1); }
    void Contract(IWork w) { w.Run(1); }
}"#)], "Run(int target");
    assert_eq!(tree, ["Work.cs:8"]);
}

#[test]
fn test_csharp_exact_root_keeps_overloads_behind_an_interface_apart() {
    let main = ("Main.cs", "class Main {\n  void Go() { new Worker().Run(); }\n  void Direct() { new Worker().Run(1); }\n  void DirectInterface(IWorker w) { w.Run(1); }\n  void UseOther(Other o) { o.Run(1); }\n}\n");
    let go_interface = ("Interface.cs", "class ByInterface {\n  void Go(IWorker w) { w.Run(); }\n}\n");
    let full = ("  void Run();\n", "  public void Run() {}\n", vec!["  Interface.cs:2", "  Main.cs:2"]);
    let partial = ("", "", vec!["  Main.cs:2"]);
    for (interface_run, other_run, expected) in [full, partial] {
        for (overloads, caller_line) in [
            ("  public void Run() {\n    Run(1);\n  }\n  public void Run(int target) {}\n", 2),
            ("  public void Run(int target) {}\n  public void Run() {\n    Run(1);\n  }\n", 3),
        ] {
            let interface = format!("interface IWorker {{\n{interface_run}  void Run(int target);\n}}\n");
            let worker = format!("class Worker : IWorker {{\n{overloads}}}\n");
            let other = format!("class Other : IWorker {{\n{other_run}  public void Run(int number) {{}}\n}}\n");
            let mut files = vec![
                ("IWorker.cs", interface.as_str()), ("Worker.cs", worker.as_str()), ("Other.cs", other.as_str()), main,
            ];
            if !interface_run.is_empty() { files.push(go_interface); }
            let tree = csharp_exact_caller_tree(&files, "public void Run(int target");
            let overload = tree.iter().position(|line| *line == format!("Worker.cs:{caller_line}")).unwrap();
            let mut nested: Vec<_> = tree[overload + 1..].iter().take_while(|line| line.starts_with(' ')).collect();
            nested.sort();
            assert_eq!(nested, expected, "{tree:?}");
        }
    }
}

#[test]
fn test_csharp_partial_field_callers() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_files(&root, &[
        ("Gateway.cs", "interface IGateway { void Deliver(); }\nclass Gateway : IGateway { public void Deliver() {} }\nclass Other { public void Deliver() {} }"),
        ("Use.cs", "namespace App;\npartial class Worker {\n  void First() { dep.Deliver(); }\n  void Second() { var copy = dep; dep.Deliver(); }\n  void Shadow(Other dep) { dep.Deliver(); }\n}"),
        ("Fields.cs", "namespace App { partial class Worker { private readonly IGateway dep; } }"),
        ("Unrelated.cs", "namespace Elsewhere;\npartial class Worker {\n  void Unrelated() { dep.Deliver(); }\n}"),
        ("Generic.cs", "namespace App;\npartial class Worker<T> {\n  void Generic() { dep.Deliver(); }\n}"),
    ]);
    let query = |args: Value| -> Value {
        let result = dispatch_tool(&context, "xray_callers", &args);
        assert!(!result.is_error, "{}", result.content[0].text);
        serde_json::from_str(&result.content[0].text).unwrap()
    };
    let up = |class: &str, expand: bool| query(json!({
        "method": ["Deliver"], "class": class, "depth": 1,
        "productionOnly": true, "resolveInterfaces": expand,
    }));
    let id = d20_symbol_id(&context, "Deliver", "void Deliver");
    for output in [
        up("IGateway", true), up("Gateway", true), up("IGateway", false),
        query(json!({"targets": [{"symbolId": id}], "depth": 1})),
    ] {
        let mut sites: Vec<_> = output["callTree"].as_array().unwrap().iter()
            .map(|node| (node["method"].as_str().unwrap(), node["callSite"].as_u64().unwrap()))
            .collect();
        sites.sort_unstable();
        assert_eq!(sites, [("First", 3), ("Second", 4)], "{output}");
    }
    assert_eq!(up("Gateway", false)["callTree"], json!([]));
    assert_eq!(query(json!({
        "method": ["Deliver"], "class": "IGateway", "excludeFile": ["Use.cs"]
    }))["callTree"], json!([]));
    let down = query(json!({"method": ["First"], "class": "Worker", "direction": "down", "depth": 1}));
    assert!(down["callTree"].as_array().unwrap().iter().any(|node| {
        node["class"] == "IGateway" && node["method"] == "Deliver" && node["receiverType"] == "IGateway"
    }), "{down}");

    let fields = root.join("Fields.cs");
    std::fs::write(&fields, "namespace App; partial class Worker { Other dep; }").unwrap();
    {
        let mut index = context.def_index.as_ref().unwrap().write().unwrap();
        crate::definitions::update_file_definitions(&mut index, &fields);
        crate::definitions::compact_definitions(&mut index);
        index.format_version = crate::definitions::DEFINITION_INDEX_VERSION;
        crate::definitions::save_definition_index(&index, &root).unwrap();
        *index = crate::definitions::load_definition_index(&index.root, "cs", &root).unwrap();
    }
    assert_eq!(up("IGateway", true)["callTree"], json!([]));
    assert_eq!(up("Other", true)["callTree"].as_array().unwrap().len(), 3);
    crate::definitions::remove_file_from_def_index(&mut context.def_index.as_ref().unwrap().write().unwrap(), &fields);
    assert_eq!(up("Other", true)["callTree"].as_array().unwrap().len(), 1);
}

#[test]
fn test_csharp_partial_field_untyped_shadow_is_not_a_confirmed_call() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_files(&root, &[
        ("Fields.cs", "interface IGateway { void Deliver(); }\npartial class Worker { IGateway dep; }"),
        ("Use.cs", r#"partial class Worker {
    void Local() { var dep = Unknown(); dep.Deliver(); }
    void Lambda() { Each(dep => dep.Deliver()); }
    void Pattern() { if (pair is var (dep, _)) dep.Deliver(); }
    void Continuation() { var q = from x in xs select x into dep select dep.Deliver(); }
    void GroupJoin() { var q = from x in xs join y in ys on x equals y into dep select dep.Deliver(); }
    void Case() { switch (pair) { case var (dep, _): dep.Deliver(); break; } }
    void Arm() { var q = pair switch { var (dep, _) => dep.Deliver() }; }
}"#),
    ]);
    let result = dispatch_tool(&context, "xray_callers", &json!({
        "method": ["Deliver"], "class": "IGateway", "depth": 1,
    }));
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["callTree"], json!([]), "{output}");
    assert_eq!(output["summary"]["unresolvedCallReasons"]["unverified_csharp_partial_field"], 7, "{output}");
    assert_eq!(output["resultStatus"]["safeForExhaustiveClaims"], false);
}

#[test]
fn test_csharp_partial_field_uncertainty_preserves_extension_calls() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_files(&root, &[
        ("Ext.cs", "static class Ext { public static void Slugify(this object value) {} }"),
        ("Fields.cs", "partial class Worker { IGateway dep; IGateway other; }"),
        ("Conflict.cs", "partial class Worker { IAlternative other; }"),
        ("Use.cs", "// Ext\npartial class Worker {\n  void Local() { var dep = Unknown(); dep.Slugify(); }\n  void Conflict() { other.Slugify(); }\n}"),
    ]);
    let query = |args: Value| -> Value {
        let result = dispatch_tool(&context, "xray_callers", &args);
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["resultStatus"]["safeForExhaustiveClaims"], false, "{output}");
        output
    };
    for method in ["Local", "Conflict"] {
        let output = query(json!({"method": [method], "class": "Worker", "direction": "down", "depth": 1}));
        assert_eq!(output["callTree"][0]["class"], "Ext", "{output}");
        assert_eq!(output["callTree"][0]["method"], "Slugify");
    }
    let id = d20_symbol_id(&context, "Slugify", "void Slugify");
    for output in [
        query(json!({"method": ["Slugify"], "class": "Ext", "depth": 1})),
        query(json!({"targets": [{"symbolId": id}], "depth": 1})),
    ] {
        let mut sites: Vec<_> = output["callTree"].as_array().unwrap().iter()
            .map(|node| node["callSite"].as_u64().unwrap()).collect();
        sites.sort_unstable();
        assert_eq!(sites, [3, 4], "{output}");
    }
}

#[test]
fn test_csharp_partial_field_conflict_is_not_exhaustive() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_files(&root, &[
        ("A.cs", "interface IGateway { void Deliver(); }\npartial class Worker { IGateway dep; }"),
        ("B.cs", "partial class Worker { dynamic dep; }"),
        ("Use.cs", "partial class Worker {\n  void First() { dep.Deliver(); }\n}"),
    ]);
    let result = dispatch_tool(&context, "xray_callers", &json!({
        "method": ["Deliver"], "class": "IGateway", "depth": 1,
    }));
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["callTree"], json!([]));
    assert_eq!(output["resultStatus"]["safeForExhaustiveClaims"], false, "{output}");
}

#[test]
fn test_csharp_exact_root_keeps_base_calls_to_a_partial_class() {
    let tree = csharp_exact_caller_tree(&[
        ("Base.cs", "partial class BaseWorker {\n  public virtual void Run() {}\n  public virtual void Run(int number) {}\n}\n"),
        ("Worker.cs", "partial class Worker : BaseWorker {\n  public override void Run(int target) {}\n}\n"),
        ("Worker.Run.cs", "partial class Worker {\n  public override void Run() {\n    Run(1);\n  }\n}\n"),
        ("Main.cs", "class Main {\n  void Go(BaseWorker b) { b.Run(); }\n}\n"),
    ], "override void Run(int target");
    assert_eq!(tree, ["Worker.Run.cs:2", "  Main.cs:2"]);
}

#[test]
fn test_csharp_exact_root_keeps_calls_to_an_overridden_method() {
    let base = "class Grand : IWorker {\n  public virtual void Run() {}\n  public virtual void Run(int number) {}\n}\nclass Mid : Grand {}\n";
    let interface = "interface IBase {\n  void Run();\n  void Run(int number);\n}\ninterface IWorker : IBase {}\n";
    let main = "class Main {\n  void Go(Grand g) { g.Run(); }\n  void GoInterface(IBase b) { b.Run(); }\n  void Other(Grand g) { g.Run(1); }\n}\nclass Sibling : Grand {\n  void Go() { base.Run(); }\n}\n";
    for (modifier, expected) in [
        ("override", vec!["Worker.cs:2", "  Main.cs:2", "  Main.cs:3"]),
        ("new", vec!["Worker.cs:2", "  Main.cs:3"]),
    ] {
        let worker = format!("class Worker : Mid, IWorker {{\n  public {modifier} void Run() {{\n    Run(1);\n  }}\n  public {modifier} void Run(int target) {{}}\n}}\n");
        let mut tree = csharp_exact_caller_tree(
            &[("IWorker.cs", interface), ("Base.cs", base), ("Worker.cs", worker.as_str()), ("Main.cs", main)],
            &format!("{modifier} void Run(int target"),
        );
        let start = tree.iter().position(|line| line == "Worker.cs:2").unwrap();
        let mut tree = tree.split_off(start);
        let end = tree[1..].iter().position(|line| !line.starts_with(' ')).map_or(tree.len(), |end| end + 1);
        tree.truncate(end);
        tree[1..].sort();
        assert_eq!(tree, expected);
    }
}

#[test]
fn test_csharp_exact_root_keeps_base_calls_with_unknown_arguments() {
    let tree = csharp_exact_caller_tree(&[
        ("IJob.cs", "interface IJob {\n  void Run(string text);\n  void Run(int number);\n}\n"),
        ("Grand.cs", "abstract class Grand : IJob {\n  public abstract void Run(string text);\n  public abstract void Run(int number);\n  void Unknown() { Run(External.Name()); }\n  void Number() { Run(1); }\n}\n"),
        ("Mid.cs", "abstract class Mid : Grand {\n  void Inherited() { Run(\"a\"); }\n}\n"),
        ("Worker.cs", "class Worker : Mid, IJob {\n  public override void Run(string text) {\n    Run(1);\n  }\n  public override void Run(int target) {}\n}\n"),
        ("Main.cs", "class Main {\n  void Go(Grand g) { g.Run(External.Name()); }\n  void Number(Grand g) { g.Run(1); }\n  void Unrelated(Other o) { o.Run(External.Name()); }\n}\nclass Other {\n  public void Run(string text) {}\n}\n"),
    ], "override void Run(int target");
    let start = tree.iter().position(|line| line == "Worker.cs:2").unwrap();
    let mut nested: Vec<_> = tree[start + 1..].iter().take_while(|line| line.starts_with(' ')).collect();
    nested.sort();
    assert_eq!(nested, ["  Grand.cs:4", "  Main.cs:2", "  Mid.cs:2"], "{tree:?}");
}

#[test]
fn test_csharp_exact_root_skips_base_calls_to_methods_it_does_not_override() {
    let tree = csharp_exact_caller_tree(&[
        ("Base.cs", "abstract class Visitor {\n  protected virtual void Run(Limit a, Shape b) {}\n  protected virtual void Run(Shape b) {}\n  protected virtual void Run(Axis a, Shape b) {}\n  void Limits() { Run(External.Limit(), External.Shape()); }\n  void One() { Run(External.Shape()); }\n  void Axes(Axis a, Shape b) { Run(a, b); }\n}\nclass Limit {}\nclass Shape {}\nclass Axis {}\n"),
        ("Worker.cs", "class Worker : Visitor {\n  protected override void Run(Limit a, Shape b) {\n    Run(1);\n  }\n  void Run(int target) {}\n}\n"),
    ], "void Run(int target");
    assert_eq!(tree, ["Worker.cs:2", "  Base.cs:5"]);
}

#[test]
fn test_csharp_exact_root_keeps_calls_on_a_resolved_member_chain() {
    let tree = csharp_exact_caller_tree(&[
        ("Worker.cs", "class Worker {\n  public void Run(string text) {\n    Run(1);\n  }\n  public void Run(int target) {}\n}\n"),
        ("Holder.cs", "class Holder {\n  public static Worker Instance { get; }\n}\n"),
        ("Main.cs", "class Main {\n  // Worker\n  void Go() { Holder.Instance.Run(\"a\"); }\n  void Number() { Holder.Instance.Run(1); }\n}\n"),
    ], "void Run(int target");
    assert_eq!(tree, ["Worker.cs:2", "  Main.cs:3", "Main.cs:4"]);
}

#[test]
fn test_csharp_generic_comments_preserve_exact_overload_edges() {
    for (parameter, argument) in [
        ("T", "int /* c */"),
        ("T /* c */", "int"),
        ("/* before */ T", "List<int> // after\n"),
    ] {
        let source = format!("class Worker {{
  public void Run<{parameter}>(int first) {{}}
  public void Run<T, U>(int second) {{}}
}}
class Main {{
  public void Go(Worker w) {{ w.Run<{argument}>(1); }}
  public void Pair(Worker w) {{ w.Run<int, string>(1); }}
}}");
        let temp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(temp.path());
        let context = d20_callers_context(&root, "Worker.cs", &source);
        let one = d20_symbol_id(&context, "Run", "int first");
        let two = d20_symbol_id(&context, "Run", "int second");
        assert_ne!(one, two, "{source}");
        for (id, caller, line) in [(one, "Go", 2), (two, "Pair", 3)] {
            for (args, kind, method) in [
                (json!({"targets": [{"symbolId": id}], "direction": "up"}), "caller", caller),
                (json!({"method": [caller], "class": "Main", "direction": "down"}), "callee", "Run"),
            ] {
                let result = dispatch_tool(&context, "xray_callers", &args);
                assert!(!result.is_error, "{}", result.content[0].text);
                let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
                let nodes = output["callTree"].as_array().unwrap();
                assert_eq!(nodes.len(), 1, "{source}\n{output}");
                assert_eq!(nodes[0]["nodeKind"], kind, "{output}");
                assert_eq!(nodes[0]["method"], method, "{output}");
                if kind == "callee" {
                    assert_eq!(nodes[0]["line"], line, "{output}");
                }
                assert_eq!(output["resultStatus"]["complete"], true, "{output}");
            }
        }
    }
}

#[test]
fn test_csharp_exact_root_does_not_count_comments_as_arguments() {
    let tree = csharp_exact_caller_tree(&[
        ("Worker.cs", "class Worker {\n  public void Run(string text) {\n    Run(1);\n  }\n  public void Run(int target) {}\n}\n"),
        ("Other.cs", "class Other {\n  public void Run(string text, int number) {}\n}\n"),
        ("Main.cs", "class Main {\n  void Go(Worker w) {\n    w.Run(\n      \"a\" // why\n    );\n  }\n}\n"),
    ], "void Run(int target");
    assert_eq!(tree, ["Worker.cs:2", "  Main.cs:2"]);

    let tree = csharp_exact_caller_tree(&[
        ("Worker.cs", "class Worker {\n  public void Run(int target) {}\n  public void Run(int first, int second) {}\n}\n"),
        ("Main.cs", "class Main {\n  void Go(Worker w) {\n    w.Run(/* before */ 1 /* after */);\n  }\n}\n"),
    ], "void Run(int target");
    assert_eq!(tree, ["Main.cs:2"]);
}

#[test]
fn test_csharp_exact_root_skips_interface_calls_to_a_hidden_method() {
    let tree = csharp_exact_caller_tree(&[
        ("IJob.cs", "interface IJob {\n  void Run(string text);\n}\n"),
        ("Base.cs", "class Grand : IJob {\n  public void Run(string text) {}\n}\nclass Mid : Grand {}\n"),
        ("Worker.cs", "class Worker : Mid {\n  public new void Run(string text) {\n    Run(1);\n  }\n  public void Run(int target) {}\n}\n"),
        ("Main.cs", "class Main {\n  void Go(Worker w) { w.Run(\"a\"); }\n  void Hidden(IJob j) { j.Run(\"a\"); }\n}\n"),
    ], "void Run(int target");
    assert_eq!(tree, ["Worker.cs:2", "  Main.cs:2"]);
}

#[cfg(feature = "lang-typescript")]
#[test]
fn test_typescript_root_does_not_list_csharp_callers_below_the_first_level() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_extensions(&root, &[
        ("api.ts", "export class Api {\n  fetchUser() {}\n}\n"),
        ("user.ts", "import { Api } from './api';\nexport class UserService {\n  constructor(private api: Api) {}\n  getUser() { return this.api.fetchUser(); }\n}\n"),
        ("User.cs", "class UserService {\n  public void GetUser() {}\n}\nclass Controller {\n  UserService service;\n  void Show() { service.GetUser(); }\n}\n"),
    ], "cs,ts");
    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({ "method": ["fetchUser"], "class": "Api", "depth": 3 }),
    );
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let caller = &output["callTree"][0];
    assert_eq!(caller["method"], "getUser", "{output}");
    assert!(caller["callers"].as_array().is_none_or(Vec::is_empty), "{output}");
}

#[test]
fn test_csharp_exact_root_stops_on_recursion() {
    let recursive = "class Worker {\n  public void Run(int target) {\n    Run(1);\n  }\n}\n";
    assert_eq!(csharp_exact_caller_tree(&[("Worker.cs", recursive)], "int target"), ["Worker.cs:2"]);

    let mutual = "class Worker {\n  public void Run(int target) { Back(); }\n  void Back() { Run(1); }\n}\n";
    assert_eq!(
        csharp_exact_caller_tree(&[("Worker.cs", mutual)], "int target"),
        ["Worker.cs:3", "  Worker.cs:2"],
    );

    let overloads = "class Worker {\n  public void Run(int target) {\n    Run();\n  }\n  public void Run() {\n    Run(1);\n  }\n}\n";
    assert_eq!(
        csharp_exact_caller_tree(&[("Worker.cs", overloads)], "int target"),
        ["Worker.cs:5", "  Worker.cs:2"],
    );
}

#[test]
fn test_csharp_caller_found_through_several_implementations_is_listed_once() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_files(&root, &[
        ("Work.cs", "interface IWork { void Do(); }\nclass First : IWork { public void Do() {} }\nclass Second : IWork { public void Do() {} }\n"),
        ("Caller.cs", "class Caller {\n  void Run(IWork work) { work.Do(); }\n}\n"),
    ]);
    for class in ["IWork", "First"] {
        let result = dispatch_tool(
            &context,
            "xray_callers",
            &json!({ "method": ["Do"], "class": class, "depth": 1 }),
        );
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["callTree"].as_array().unwrap().len(), 1, "{output}");
        assert_eq!(output["resultStatus"]["page"]["total"], 1, "{output}");
    }
}

#[test]
fn test_csharp_callees_with_the_same_name_and_line_stay_separate() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_files(&root, &[
        ("a/Worker.cs", "namespace A;\npublic class Worker {\n  public void Run() { First(); }\n  void First() {}\n}\n"),
        ("b/Worker.cs", "namespace B;\npublic class Worker {\n  public void Run(int x) { Second(); }\n  void Second() {}\n}\n"),
        ("Main.cs", "class Main { void Go() { new A.Worker().Run(); new B.Worker().Run(1); } }\n"),
    ]);
    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({ "method": ["Go"], "class": "Main", "direction": "down", "depth": 2 }),
    );
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let nested: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"] == "Run")
        .map(|node| node["callees"][0]["method"].as_str().unwrap_or("none"))
        .collect();
    assert_eq!(nested, ["First", "Second"], "{output}");
}

/// Extension methods start on line 2. `types` follow them on one line.
fn csharp_extension_source(methods: &[&str], types: &str, parameters: &str, call: &str) -> String {
    format!(
        "static class Ext {{\n{}\n}}\n{types}\nclass Binder {{\n    public void Caller({parameters}) {{ {call}; }}\n}}\n",
        methods.iter()
            .map(|method| format!("    public static void {method} {{}}"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn csharp_extension_import_targets(context: &HandlerContext) -> Vec<String> {
    let response = dispatch_tool(context, "xray_callers",
        &json!({"method": ["Caller"], "class": "Binder", "direction": "down", "depth": 1}));
    assert!(!response.is_error, "{}", response.content[0].text);
    let output: Value = serde_json::from_str(&response.content[0].text).unwrap();
    let nodes = output["callTree"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "{output}");
    let node = &nodes[0];
    match node["nodeKind"].as_str() {
        Some("callee") => vec![node["class"].as_str().unwrap().to_string()],
        Some("ambiguousCall") => {
            assert_eq!(output["resultStatus"]["safeForExhaustiveClaims"], false, "{output}");
            let mut candidates: Vec<_> = node["resolution"]["candidates"].as_array().unwrap()
                .iter().map(|candidate| candidate["qualifiedType"].as_str().unwrap().to_string())
                .collect();
            candidates.sort_unstable();
            candidates
        }
        _ => panic!("{output}"),
    }
}

#[test]
fn test_csharp_extension_imports_select_nearest_applicable_scope() {
    let red = "namespace Red { static class RedExt { public static void Target(this string x, long n) {} } }";
    let blue = "namespace Blue { static class BlueExt { public static void Target(this string x, int n) {} } }";
    let caller = "class Binder { public void Caller(string x) => x.Target(1); }";
    for (before, after, expected) in [
        ("using Red; namespace App;", "", "RedExt"),
        ("using Red; namespace App; using Blue;", "", "BlueExt"),
        ("using Blue; namespace App { using Red;", "}", "RedExt"),
        ("using Red; namespace Blue.Inner {", "}", "BlueExt"),
        ("using Blue; namespace App { using Red; } namespace Other {", "}", "BlueExt"),
        ("using Blue; namespace App; using Renamed = Red;", "", "BlueExt"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(temp.path());
        let source = format!("{before}\n{caller}\n{after}");
        let context = d20_callers_context_files(&root, &[
            ("Red.cs", red), ("Blue.cs", blue), ("Binder.cs", &source),
        ]);
        assert_eq!(csharp_extension_import_targets(&context), [expected], "{source}");
    }
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let red = red.replace("long n", "bool n");
    let source = format!("using Blue; namespace App {{ using Red; {caller} }}");
    let context = d20_callers_context_files(&root, &[
        ("Red.cs", &red), ("Blue.cs", blue), ("Binder.cs", &source),
    ]);
    assert_eq!(csharp_extension_import_targets(&context), ["BlueExt"]);
}

#[test]
fn test_csharp_extension_imports_leave_relative_static_binding_uncertain() {
    let nested = "namespace App.Helpers { static class Ext { public static void Target(this string x) {} } }";
    let root_type = "namespace Helpers { static class Ext { public static void Target(this string x) {} } }";
    for (qualifier, expected) in [
        ("", vec!["App.Helpers.Ext", "Helpers.Ext"]),
        ("global::", vec!["Ext"]),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(temp.path());
        let binder = format!("namespace App {{ using static {qualifier}Helpers.Ext; \
            class Binder {{ public void Caller(string x) => x.Target(); }} }}");
        let context = d20_callers_context_files(&root, &[
            ("Nested.cs", nested), ("Root.cs", root_type), ("Binder.cs", &binder),
        ]);
        assert_eq!(csharp_extension_import_targets(&context), expected);
    }
}

#[test]
fn test_csharp_extension_imports_skip_private_methods_in_another_class() {
    let public = "namespace Outer { static class Visible { public static void Target(this string x) {} } }";
    let binder = "using Outer; namespace App { class Binder { public void Caller(string x) => x.Target(); } }";
    for access in ["private ", ""] {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(temp.path());
        let hidden = format!("namespace App {{ static class Hidden {{ {access}static void Target(this string x) {{}} }} }}");
        let context = d20_callers_context_files(&root, &[
            ("Public.cs", public), ("Hidden.cs", &hidden), ("Binder.cs", binder),
        ]);
        assert_eq!(csharp_extension_import_targets(&context), ["Visible"]);
    }
}

#[test]
fn test_csharp_extension_imports_respect_project_and_file_access() {
    let common = "namespace Common; public static class Ext { public static void Target(this string x) {} }";
    let binder = "using Common; namespace Company.App; class Binder { public void Caller(string x) => x.Target(); }";
    for (access, expected) in [
        ("internal ", vec!["Common.Ext", "Company.App.ToolExt"]),
        ("", vec!["Common.Ext", "Company.App.ToolExt"]),
        ("file ", vec!["Ext"]),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(temp.path());
        let tools = format!("namespace Company.App; {access}static class ToolExt {{ public static void Target(this string x) {{}} }}");
        let context = d20_callers_context_files(&root, &[
            ("App/App.csproj", "<Project />"), ("Tools/Tools.csproj", "<Project />"),
            ("Common/Common.csproj", "<Project />"), ("App/Binder.cs", binder),
            ("Tools/Tools.cs", &tools), ("Common/Common.cs", common),
        ]);
        assert_eq!(csharp_extension_import_targets(&context), expected, "{access}");
    }
}

#[test]
fn test_csharp_extension_imports_keep_nested_private_and_escaped_namespace_targets() {
    let common = "namespace Common; static class Ext { public static void Target(this string x) {} }";
    let nested = "using Common;\nnamespace Local;\nstatic class Owner {\n\
        private static void Target(this string x) {}\n\
        class Binder { public void Caller(string x) => x.Target(); }\n}";
    let escaped = "using Common;\nnamespace @event;\n\
        class Binder { public void Caller(string x) => x.Target(); }";
    let local = "namespace @event; static class LocalExt { public static void Target(this string x) {} }";
    for (binder, expected) in [(nested, "Owner"), (escaped, "LocalExt")] {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(temp.path());
        let context = d20_callers_context_files(&root, &[
            ("Binder.cs", binder), ("Local.cs", local), ("Common.cs", common),
        ]);
        assert_eq!(csharp_extension_import_targets(&context), [expected]);
    }
}

#[test]
fn test_csharp_extension_global_imports_survive_reload_and_follow_directive_only_files() {
    use crate::definitions::{build_definition_index, load_definition_index, remove_file_definitions,
        save_definition_index, update_file_definitions, DefIndexArgs};

    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let red = "namespace Red { static class RedExt { public static void Target(this string x) {} } }";
    let blue = "namespace Blue { static class BlueExt { public static void Target(this string x) {} } }";
    let binder = "namespace App; class Binder { public void Caller(string x) => x.Target(); }";
    let context = d20_callers_context_files(&root, &[
        ("App/App.csproj", "<Project />"), ("Other/Other.csproj", "<Project />"),
        ("App/Binder.cs", binder), ("App/Red.cs", red), ("App/Blue.cs", blue),
        ("App/Global.cs", "global using Red;"), ("Other/Global.cs", "global using Blue;"),
    ]);
    let index = context.def_index.as_ref().unwrap();
    let dir = crate::clean_path(&root.to_string_lossy());
    *index.write().unwrap() = build_definition_index(&DefIndexArgs {
        dir: dir.clone(), ext: "cs".to_string(), threads: 1, respect_git_exclude: false,
    });
    assert_eq!(csharp_extension_import_targets(&context), ["RedExt"]);
    let cache = root.join("cache");
    save_definition_index(&index.read().unwrap(), &cache).unwrap();
    *index.write().unwrap() = load_definition_index(&dir, "cs", &cache).unwrap();
    assert_eq!(csharp_extension_import_targets(&context), ["RedExt"]);

    let original = root.join("App/Global.cs");
    std::fs::write(&original, "global using Blue;").unwrap();
    update_file_definitions(&mut index.write().unwrap(), &original);
    assert_eq!(csharp_extension_import_targets(&context), ["BlueExt"]);
    let moved = root.join("Other/Moved.cs");
    std::fs::rename(&original, &moved).unwrap();
    {
        let mut index = index.write().unwrap();
        let old_id = index.path_to_id[&crate::path_identity_key(&original)];
        remove_file_definitions(&mut index, old_id);
        update_file_definitions(&mut index, &moved);
    }
    assert_eq!(csharp_extension_import_targets(&context), ["Blue.BlueExt", "Red.RedExt"]);
    std::fs::write(&original, "global using Red;\nglobal using Blue;").unwrap();
    update_file_definitions(&mut index.write().unwrap(), &original);
    assert_eq!(csharp_extension_import_targets(&context), ["Blue.BlueExt", "Red.RedExt"]);
}

#[test]
fn test_csharp_extension_parameter_trivia_in_class_filtered_callers() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "Binding.cs", r#"
static class Ext {
    public static void Attributed([System.Diagnostics.CodeAnalysis.NotNull] this string value) {}
    public static void Multiline(
        this string value) {}
    public static void Plain(this string value) {}
    public static void StaticOnly(Receiver value) {}
}
class Receiver {
    public void StaticOnly() {}
}
class Binder {
    public void Caller(string text, Receiver receiver) {
        text.Attributed();
        text.Multiline();
        text.Plain();
        receiver.StaticOnly();
    }
    public void StaticCaller(Receiver receiver) => Ext.StaticOnly(receiver);
}
"#);
    let call_tree = |method, class, direction| {
        let result = dispatch_tool(&context, "xray_callers",
            &json!({ "method": [method], "class": class, "direction": direction, "depth": 1 }));
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        output["callTree"].as_array().unwrap().clone()
    };
    let down = call_tree("Caller", "Binder", "down");
    for method in ["Attributed", "Multiline", "Plain"] {
        assert!(down.iter().any(|node| node["method"] == method
            && node["class"] == "Ext" && node["nodeKind"] == "callee"), "{method}: {down:?}");
    }
    let static_only = call_tree("StaticOnly", "Ext", "up");
    assert_eq!(static_only.len(), 1, "{static_only:?}");
    assert_eq!(static_only[0]["method"], "StaticCaller", "{static_only:?}");
    let mut missing = Vec::new();
    for method in ["Plain", "Attributed", "Multiline"] {
        let up = call_tree(method, "Ext", "up");
        if up.len() != 1 || up[0]["method"] != "Caller" || up[0]["class"] != "Binder" {
            missing.push(format!("{method}: {up:?}"));
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn test_csharp_extension_call_on_value_resolves_to_extension_method() {
    let types = "interface IItem {} class Base {} class Mid : Base {} class Item : Mid, IItem {} class Bag<T> {} class Items : List<Item> {}";
    let cases = [
        ("Target(this string value)", "string text", "text.Target()"),
        ("Target(this string value)", "string text", "text?.Target()"),
        ("Target(this string value)", "string text", "(text).Target()"),
        ("Target(this string value, int count)", "string text", "text.Target(1)"),
        ("Target(this string value, int count)", "string text", "text.Target(count: 1)"),
        ("Target(this string value, int count = 1)", "string text", "text.Target()"),
        ("Target(this string value, params int[] items)", "string text", "text.Target()"),
        ("Target(this string value, params int[] items)", "string text", "text.Target(1, 2)"),
        ("Target([NotNull] this string value)", "string text", "text.Target()"),
        ("Target(this in Item value)", "Item item", "item.Target()"),
        ("Target(this Item value)", "Item item", "item.Target()"),
        ("Target(this Base value)", "Item item", "item.Target()"),
        ("Target(this IItem value)", "Item item", "item.Target()"),
        ("Target(this object value)", "Item item", "item.Target()"),
        ("Target<T>(this T value)", "Item item", "item.Target()"),
        ("Target<T>(this T value)", "Item item", "item.Target<Item>()"),
        ("Target<T>(this IEnumerable<T> source)", "List<Item> items", "items.Target()"),
        ("Target<T>(this IEnumerable<T> source)", "Item[] items", "items.Target()"),
        ("Target<T>(this IEnumerable<T> source)", "Items items", "items.Target()"),
        ("Target(this IEnumerable<int> source)", "List<int> items", "items.Target()"),
        ("Target<K, V>(this Dictionary<K, V> source)", "Dictionary<string, Item> map", "map.Target()"),
        ("Target<T>(this T[] source)", "int[] items", "items.Target()"),
        ("Target(this Bag<int> bag)", "Bag<int> bag", "bag.Target()"),
        ("Target(this Binder value)", "", "this.Target()"),
        ("Target(this List<string> values)", "List<string> values", "values.Target()"),
        ("Target(this IEnumerable values)", "List<int> values", "values.Target()"),
        ("Target(this ICollection<int> values)", "HashSet<int> values", "values.Target()"),
        ("Target<T>(this IEnumerable<T> source)", "Dictionary<string, Item> map", "map.Target()"),
        ("Target(this IEnumerable<char> source)", "string text", "text.Target()"),
        ("Target(this string value, object other)", "string text", "text.Target(Unknown())"),
        // Every argument converts to `object`.
        ("Target(this string value, params object[] items)", "string text", "text.Target(text, 1)"),
        ("Target(this string value, object other)", "string text", "text.Target(text)"),
        ("Target(this string value, long count)", "string text", "text.Target(1)"),
        ("Target(this string value, Base other)", "string text, Item item", "text.Target(item)"),
        // The receiver type is unknown, so only the name and the arguments decide.
        ("Target(this string value)", "string text", "text!.Target()"),
        ("Target(this string value)", "Item item", "item.Name.Target()"),
        ("Target(this string value)", "Item item", "item.GetName().Target()"),
        ("Target(this string value)", "", "\"x\".Target()"),
        ("Target(this string value, object other)", "Item item", "item.Name.Target(1)"),
        // The static form keeps working.
        ("Target(this string value)", "string text", "Ext.Target(text)"),
        ("Target(this string value, int count)", "string text", "Ext.Target(text, 1)"),
    ];
    let mut failures = Vec::new();
    for (method, parameters, call) in cases {
        let actual = csharp_caller_targets(&csharp_extension_source(&[method], types, parameters, call));
        if actual != (vec![2], vec![], true) {
            failures.push(format!("`{method}`, `{parameters}`, `{call}`: {actual:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn test_csharp_extension_call_is_not_bound_when_it_cannot_apply() {
    let types = "interface IItem {} class Item {} class Bag<T> {}";
    let cases = [
        ("Target(this int value)", "string text", "text.Target()"),
        ("Target(this Item value)", "string text", "text.Target()"),
        ("Target(this string value)", "Item item", "item.Target()"),
        ("Target(this IItem value)", "Item item", "item.Target()"),
        ("Target(this IItem value)", "List<Item> items", "items.Target()"),
        ("Target(this Bag<string> bag)", "Bag<int> bag", "bag.Target()"),
        ("Target<T>(this Bag<T> bag)", "Item item", "item.Target()"),
        ("Target(this List<int> values)", "IEnumerable<int> values", "values.Target()"),
        ("Target(this IEnumerable<string> values)", "List<int> values", "values.Target()"),
        ("Target<T>(this T[] values)", "List<int> values", "values.Target()"),
        ("Target(this string value)", "string text", "text.Target(1)"),
        ("Target(this string value)", "string text", "text.Target(text)"),
        ("Target(this string value, int count)", "string text", "text.Target()"),
        ("Target(this string value)", "", "Target()"),
        ("Target(this Binder value)", "", "Target()"),
        ("Target(this object value)", "", "base.Target()"),
        ("Target(this string value, string other)", "string text", "string.Target(text)"),
        ("Target(this object value)", "dynamic item", "item.Target()"),
    ];
    let mut failures = Vec::new();
    for (method, parameters, call) in cases {
        let (resolved, ambiguous, _) =
            csharp_caller_targets(&csharp_extension_source(&[method], types, parameters, call));
        if !resolved.is_empty() || !ambiguous.is_empty() {
            failures.push(format!("`{method}`, `{parameters}`, `{call}`: {resolved:?} {ambiguous:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn test_csharp_extension_call_with_unproven_receiver_is_ambiguous() {
    let types = "interface IItem {} class Item : ExternalBase {}";
    let cases = [
        ("Target(this IItem value)", "Item item", "item.Target()"),
        ("Target(this IItem value)", "External item", "item.Target()"),
        ("Target(this IComparable value)", "string text", "text.Target()"),
        ("Target<T>(this T value) where T : IItem", "Item item", "item.Target()"),
        ("Target<T>(this IEnumerable<T> source) where T : IItem", "List<Item> items", "items.Target()"),
        ("Target(this IEnumerable<object> source)", "List<Item> items", "items.Target()"),
        ("Target(this IList values)", "List<Item> values", "values.Target()"),
        // The index does not show these argument conversions.
        ("Target(this string value, Money count)", "string text", "text.Target(1)"),
        ("Target(this string value, Item other)", "string text, Other other", "text.Target(other)"),
        ("Target<T>(this string value, T other)", "string text", "text.Target(text)"),
        // `Name` may be an inherited property or a type.
        ("Target(this string value)", "", "Name.Target()"),
    ];
    let mut failures = Vec::new();
    for (method, parameters, call) in cases {
        let actual = csharp_caller_targets(&csharp_extension_source(&[method], types, parameters, call));
        if actual != (vec![], vec![2], false) {
            failures.push(format!("`{method}`, `{parameters}`, `{call}`: {actual:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn test_csharp_extension_overload_with_closest_receiver_wins() {
    let types = "class Base {} class Item : Base {}";
    type Case<'a> = (&'a [&'a str], &'a str, &'a str, &'a [u64]);
    let cases: [Case; 6] = [
        (&["Target(this object value)", "Target(this Item value)"], "Item item", "item.Target()", &[3]),
        (&["Target(this object value)", "Target(this Base value)"], "Item item", "item.Target()", &[3]),
        (&["Target<T>(this T value)", "Target(this Item value)"], "Item item", "item.Target()", &[3]),
        (&["Target<T>(this T value)", "Target(this Base value)"], "Item item", "item.Target()", &[2]),
        (&["Target(this string value)", "Target(this string value, int count)"], "string text", "text.Target(1)", &[3]),
        // The static form does not bind the longer overload to its receiver.
        (&["Target(this string value)", "Target(this string value, string other)"], "string text", "Ext.Target(text)", &[2]),
    ];
    for (methods, parameters, call, expected) in cases {
        let actual = csharp_caller_targets(&csharp_extension_source(methods, types, parameters, call));
        assert_eq!(actual, (expected.to_vec(), vec![], true), "{methods:?}, `{call}`");
    }

    // The same extension method in two classes: `using` directives decide.
    let source = csharp_extension_source(
        &["Target(this Item value)"],
        "class Item {} static class Other { public static void Target(this Item value) {} }",
        "Item item",
        "item.Target()",
    );
    assert_eq!(csharp_caller_targets(&source), (vec![], vec![2, 4], false));

    // An exact argument type wins over a conversion, and a numeric conversion may
    // win over a conversion to `object`.
    let source = csharp_extension_source(
        &["Target(this string value, object other)", "Target(this string value, int count)"],
        "", "string text", "text.Target(1)",
    );
    assert_eq!(csharp_caller_targets(&source), (vec![3], vec![], true));
    let source = csharp_extension_source(
        &["Target(this string value, object other)", "Target(this string value, long count)"],
        "", "string text", "text.Target(1)",
    );
    assert_eq!(csharp_caller_targets(&source), (vec![], vec![2, 3], false));

    // A `this` parameter closer to the receiver competes with an exact argument
    // type: here C# selects the generic method.
    for closer in ["Target<T>(this Item value, T key)", "Target<T>(this Base value, T key)"] {
        let source = csharp_extension_source(
            &["Target(this object value, string key)", closer], types, "Item item", "item.Target(\"k\")",
        );
        assert_eq!(csharp_caller_targets(&source), (vec![], vec![2, 3], false), "`{closer}`");
    }
    // The exact argument type wins when its `this` parameter is at least as close.
    for other in ["Target<T>(this Item value, T key)", "Target<T>(this object value, T key)"] {
        let source = csharp_extension_source(
            &["Target(this Item value, string key)", other], types, "Item item", "item.Target(\"k\")",
        );
        assert_eq!(csharp_caller_targets(&source), (vec![2], vec![], true), "`{other}`");
    }

    // Different other parameters: an argument of unknown type decides, not the receiver.
    let source = csharp_extension_source(
        &["Target(this Item value, int count)", "Target(this object value, string name)"],
        types,
        "Item item",
        "item.Target(Unknown())",
    );
    assert_eq!(csharp_caller_targets(&source), (vec![], vec![2, 3], false));
}

/// Nothing is known about the type of `item.Name`, so a method that needs an
/// argument conversion can be the target as well.
#[test]
fn test_csharp_extension_call_on_unknown_receiver_keeps_every_possible_target() {
    let cases: [(&[&str], &str, &str, &[u64]); 5] = [
        (&["Target(this string value)", "Target(this int value)"], "", "item.Name.Target()", &[2, 3]),
        (&["Target(this string value, int count)", "Target(this Item value, long count)"], "", "item.Name.Target(1)", &[2, 3]),
        (&["Target(this string value, int count)"], "class Label { public void Target(long count) {} }", "item.Name.Target(1)", &[2, 4]),
        (&["Target(this string value, long count)"], "class Label { public void Target(double count) {} }", "item.Name.Target(1)", &[2, 4]),
        (&["Target(this string value, object other)"], "class Label { public void Target(long count) {} }", "item.Name.Target(1)", &[2, 4]),
    ];
    for (methods, types, call, expected) in cases {
        let actual = csharp_caller_targets(&csharp_extension_source(methods, types, "Item item", call));
        assert_eq!(actual, (vec![], expected.to_vec(), false), "{methods:?}, `{types}`, `{call}`");
    }

    // A method that cannot take the argument does not compete.
    let source = csharp_extension_source(
        &["Target(this string value, int count)", "Target(this Item value, string text)"],
        "class Label { public void Target(bool flag) {} }",
        "Item item",
        "item.Name.Target(1)",
    );
    assert_eq!(csharp_caller_targets(&source), (vec![2], vec![], true));
}

#[test]
fn test_csharp_instance_method_wins_over_extension_method() {
    type Case<'a> = (&'a str, &'a str, &'a str, &'a [u64], &'a [u64]);
    let cases: [Case; 8] = [
        ("Target(this Item value)", "class Item { public void Target() {} }", "item.Target()", &[4], &[]),
        // Not applicable, so C# continues with extension methods.
        ("Target(this Item value)", "class Item { public void Target(int count) {} }", "item.Target()", &[2], &[]),
        // An unrelated type does not compete with the extension method.
        ("Target(this Item value)", "class Item {} class Other { public void Target() {} }", "item.Target()", &[2], &[]),
        // An inherited method wins, but the inheritance itself is reported as unproven.
        ("Target(this Item value)", "class Item : Base {} class Base { public void Target() {} }", "item.Target()", &[], &[4]),
        ("Target(this Item value, string text)", "class Item { public void Target(object value) {} }", "item.Target(\"a\")", &[], &[2, 4]),
        ("Target(this Item value, string text)", "class Item { public void Target(int value) {} }", "item.Target(\"a\")", &[2], &[]),
        // An exact instance method is not doubted because of a converted argument.
        ("Target(this Item value, object other)", "class Item { public void Target(int value) {} }", "item.Target(1)", &[4], &[]),
        // C# selects the instance method, but both are reported.
        ("Target(this Item value, int count)", "class Item { public void Target(long count) {} }", "item.Target(1)", &[], &[2, 4]),
    ];
    for (method, types, call, resolved, ambiguous) in cases {
        let actual = csharp_caller_targets(&csharp_extension_source(&[method], types, "Item item", call));
        assert_eq!(
            actual,
            (resolved.to_vec(), ambiguous.to_vec(), ambiguous.is_empty()),
            "`{method}`, `{types}`, `{call}`"
        );
    }
}

#[test]
fn test_csharp_extension_symbol_id_finds_instance_form_callers() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let source = csharp_extension_source(
        &["Target(this string value)", "Target(this Binder value)"],
        "",
        "string text",
        "text.Target()",
    );
    let context = d20_callers_context(&root, "Binding.cs", &source);
    for (signature, expected) in [("string value", 1), ("Binder value", 0)] {
        let symbol_id = d20_symbol_id(&context, "Target", signature);
        let result = dispatch_tool(
            &context,
            "xray_callers",
            &json!({ "targets": [{ "symbolId": symbol_id }], "direction": "up", "depth": 1 }),
        );
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["callTree"].as_array().unwrap().len(), expected, "{signature}: {output}");
    }
}

#[test]
fn test_csharp_attribute_argument_does_not_make_parameter_optional() {
    for (parameter, optional) in [
        ("[Range(1)] int value", false),
        ("[Range(Min = 1)] int value", false),
        ("[Range(Min = 1)] int value = 5", true),
        ("int value = 5", true),
        ("string value = \"a=b\"", true),
    ] {
        let source = format!(
            "class Binder {{\n    private void Target({parameter}) {{}}\n    public void Caller() {{ Target(); }}\n}}\n",
        );
        let expected: &[u64] = if optional { &[2] } else { &[] };
        assert_eq!(csharp_target_lines(&source), expected, "`{parameter}`");
    }
    let source = "class Binder {\n    void Target([Range(Min = 1)] int value) {}\n    void Target() {}\n    public void Caller() { Target(); }\n}\n";
    assert_eq!(csharp_caller_targets(source), (vec![3], vec![], true));
}

/// `types` is line 1. `Binder` starts on line 2 with `members`, one per line.
fn csharp_conversion_source(types: &str, members: &[&str], parameters: &str, call: &str) -> String {
    format!(
        "{types}\nclass Binder {{\n{}\n    public void Caller({parameters}) {{ {call}; }}\n}}\n",
        members.join("\n"),
    )
}

#[test]
fn test_csharp_call_with_converted_argument_is_not_lost() {
    let types = "interface IItem {} class Base {} class Item : Base, IItem {}";
    let cases = [
        ("Target(object value)", "", "Target(\"a\")"),
        ("Target(object value)", "", "Target(1)"),
        ("Target(object value)", "", "this.Target(1)"),
        ("Target(object value)", "Item item", "Target(item)"),
        ("Target(object value)", "", "Target(value: 1)"),
        ("Target(params object[] values)", "", "Target(1, \"a\")"),
        ("Target(string text, object value)", "", "Target(\"a\", 1)"),
        ("Target(long value)", "", "Target(1)"),
        ("Target(double value)", "", "Target(1)"),
        ("Target(byte value)", "", "Target(1)"),
        ("Target(long? value)", "", "Target(1)"),
        ("Target(int? value)", "", "Target(1)"),
        ("Target(in long value)", "", "Target(1)"),
        ("Target(Base value)", "Item item", "Target(item)"),
        ("Target(IItem value)", "Item item", "Target(item)"),
        ("Target(IEnumerable<string> value)", "List<string> items", "Target(items)"),
        ("Target(ILogger value)", "ExternalLogger logger", "Target(logger)"),
        ("Target<T>(T value)", "", "Target(1)"),
        ("Target(XName value)", "", "Target(\"a\")"),
    ];
    let mut failures = Vec::new();
    for (method, parameters, call) in cases {
        let member = format!("    void {method} {{}}");
        let actual = csharp_caller_targets(&csharp_conversion_source(types, &[&member], parameters, call));
        if actual != (vec![3], vec![], true) {
            failures.push(format!("`{method}`, `{parameters}`, `{call}`: {actual:?}"));
        }
    }

    // The same method in another class: a parameter, a class name, a constructor.
    for (types, parameters, call) in [
        ("class Log { public void Target(object value) {} }", "Log log", "log.Target(\"a\")"),
        ("static class Log { public static void Target(object value) {} }", "", "Log.Target(\"a\")"),
        ("class Log<T> { public static void Target(object value) {} }", "", "Log<int>.Target(\"a\")"),
        ("static class Log { public static void Target(long value) {} } class Other { public void Target(int value) {} }", "", "Log.Target(1)"),
        ("class Log<T> { public static void Target(long value) {} } class Other { public void Target(int value) {} }", "", "Log<int>.Target(1)"),
        ("class Target { public Target(object value) {} }", "", "new Target(\"a\")"),
        ("class Target { public Target(long value) {} }", "", "new Target(1)"),
    ] {
        let actual = csharp_caller_targets(&csharp_conversion_source(types, &[], parameters, call));
        if actual != (vec![1], vec![], true) {
            failures.push(format!("`{types}`, `{parameters}`, `{call}`: {actual:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn test_csharp_call_with_impossible_argument_is_not_reported() {
    let cases = [
        ("Target(int value)", "", "Target(\"a\")"),
        ("Target(string value)", "", "Target(1)"),
        ("Target(bool value)", "", "Target(1)"),
        ("Target(int value)", "bool flag", "Target(flag)"),
        ("Target(int value)", "double value", "Target(value)"),
        ("Target(char value)", "", "Target(1)"),
        ("Target(object value)", "", "Target(1, 2)"),
        ("Target(ref long value)", "int count", "Target(ref count)"),
        ("Target(out object value)", "string text", "Target(out text)"),
    ];
    for (method, parameters, call) in cases {
        let member = format!("    void {method} {{}}");
        let actual = csharp_caller_targets(&csharp_conversion_source("", &[&member], parameters, call));
        assert_eq!((actual.0, actual.1), (vec![], vec![]), "`{method}`, `{parameters}`, `{call}`");
    }
    // Neither the receiver type nor its bases declare the method.
    for (types, parameters, call) in [
        ("class Log { public void Target(object value) {} } class Item {}", "Item item", "item.Target(\"a\")"),
        ("class Log { public void Target(object value) {} }", "", "Console.Target(\"a\")"),
        ("class Log { public static void Target(object value) {} }", "", "string.Target(\"a\")"),
        ("class Log { public static void Target(object value) {} }", "", "List<int>.Target(\"a\")"),
        ("class Log { public void Target(object value) {} } class Item { public Log Name; }", "", "Name.Target(\"a\")"),
        ("class Log { public void Target(object value) {} }", "", "Target(\"a\")"),
        ("class Log { public Log(object value) {} }", "", "new Target(\"a\")"),
    ] {
        let actual = csharp_caller_targets(&csharp_conversion_source(types, &[], parameters, call));
        assert_eq!((actual.0, actual.1), (vec![], vec![]), "`{types}`, `{call}`");
    }
}

#[test]
fn test_csharp_exact_receiver_rejects_unrelated_static_targets() {
    let mut failures = Vec::new();
    for receiver in ["int", "Other<int>", "Config<int>"] {
        let source = format!(
            "class Config {{ public static void Target(string value) {{}} }}\n\
             class Binder {{ public void Caller() {{ {receiver}.Target(\"1\"); }} }}"
        );
        let (resolved, ambiguous, _) = csharp_caller_targets(&source);
        if !resolved.is_empty() || !ambiguous.is_empty() {
            failures.push((receiver, resolved, ambiguous));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn test_csharp_exact_receiver_keeps_possible_aliases_ambiguous() {
    for receiver in ["Console", "Ns.Log", "Alias"] {
        let source = format!(
            "using Alias = Ns.Config;\n\
             namespace Ns {{ public class Config {{ public static void Target(string value) {{}} }} }}\n\
             class Binder {{\n    public void Caller() {{ {receiver}.Target(\"1\"); }}\n}}"
        );
        let temp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(temp.path());
        let ctx = d20_callers_context(&root, "Binding.cs", &source);
        let id = d20_symbol_id(&ctx, "Target", "string value");
        for (args, kind) in [
            (json!({"method": ["Caller"], "class": "Binder", "direction": "down"}), "ambiguousCall"),
            (json!({"targets": [{"symbolId": id}], "direction": "up"}), "ambiguousCaller"),
        ] {
            let result = dispatch_tool(&ctx, "xray_callers", &args);
            assert!(!result.is_error, "{}", result.content[0].text);
            let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
            let tree = output["callTree"].as_array().unwrap();
            assert_eq!(tree.len(), 1, "{receiver}: {kind}");
            assert_eq!(tree[0]["nodeKind"], kind, "{receiver}");
            assert_eq!(tree[0]["resolution"]["candidates"][0]["line"], 2);
            assert_eq!(output["resultStatus"]["safeForExhaustiveClaims"], false);
        }
    }
    let chain = "class Log { public void Target() {} }\n\
                 class Binder { public void Caller(Item item) { item.Name.Target(); } }";
    assert_eq!(csharp_caller_targets(chain), (vec![], vec![1], false));
    let extension = "using Alias = Extensions;\n\
                     static class Extensions { public static void Target(this string value) {} }\n\
                     class Binder { public void Caller() { Alias.Target(\"1\"); } }";
    assert_eq!(csharp_caller_targets(extension), (vec![], vec![2], false));
}

#[test]
fn test_csharp_exact_receiver_alias_collision_keeps_both_owners() {
    let source = "using Alias = Ns.Config;\n\
                  namespace Ns { public class Config { public static void Target(string first) {} } }\n\
                  namespace Other { public class Alias { public static void Target(string second) {} } }\n\
                  class Binder {\n    public void Caller() { Alias.Target(\"1\"); }\n}";
    assert_eq!(csharp_caller_targets(source), (vec![], vec![2, 3], false));
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let ctx = d20_callers_context(&root, "Binding.cs", source);
    for parameter in ["string first", "string second"] {
        let id = d20_symbol_id(&ctx, "Target", parameter);
        let result = dispatch_tool(&ctx, "xray_callers", &json!({"targets": [{"symbolId": id}]}));
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["callTree"][0]["nodeKind"], "ambiguousCaller", "{parameter}");
        assert_eq!(output["callTree"][0]["resolution"]["totalCandidates"], 2);
    }
}

#[test]
fn test_csharp_exact_receiver_preserves_shared_shape_on_member_chain() {
    let generic = "class Cache<T> { public void Target() {} }\n\
                   class Holder { public static Cache<int> Instance { get; } }\n\
                   class Binder { public void Caller() { Holder.Instance.Target(); } }";
    assert_eq!(csharp_caller_targets(generic), (vec![1], vec![], true));
    let non_generic = generic.replace("class Cache<T>", "class Cache");
    assert_eq!(csharp_caller_targets(&non_generic), (vec![], vec![1], false));
    let other = "class Cache { public void Target() {} }";
    for (source, expected) in [
        (format!("{generic}\n{other}"), 1),
        (format!("{other}\n{generic}"), 2),
    ] {
        assert_eq!(csharp_caller_targets(&source), (vec![expected], vec![], true));
    }

    for members in [
        "    public partial void Target();\n    public partial void Target() {}",
        "#if DEBUG\n    public void Target() {}\n#else\n    public void Target() {}\n#endif",
    ] {
        let source = format!(
            "partial class Worker {{\n{members}\n}}\n\
             class Holder {{ public static Worker Instance {{ get; }} }}\n\
             class Binder {{ public void Caller() {{ Holder.Instance.Target(); }} }}"
        );
        let (resolved, ambiguous, safe) = csharp_caller_targets(&source);
        assert_eq!(resolved.len(), 2, "{members}: {ambiguous:?}");
        assert!(ambiguous.is_empty() && safe);
    }
}

#[test]
fn test_csharp_exact_receiver_preserves_inherited_same_name_member() {
    let source = "class Log { public void Target(string value) {} }\n\
                  class Base { protected Log Log { get; } }\n\
                  class Binder : Base { public void Caller() { Log.Target(\"1\"); } }";
    assert_eq!(csharp_caller_targets(source), (vec![1], vec![], true));
}

#[test]
fn test_csharp_exact_receiver_preserves_static_and_value_targets() {
    for receiver in ["Config", "Ns.Config", "Derived", "@Config"] {
        let source = format!(
            "namespace Ns {{ public class Config {{ public static void Target(string value) {{}} }} }}\n\
             class Derived : Ns.Config {{}}\n\
             class Binder {{ public void Caller() {{ {receiver}.Target(\"1\"); }} }}"
        );
        assert_eq!(csharp_caller_targets(&source), (vec![1], vec![], true), "{receiver}");
    }
    let generic = "namespace Ns { class Cache<T> { public static void Target(string value) {} } }\n\
                   class Binder { public void Caller() { Ns.Cache<int>.Target(\"1\"); } }";
    assert_eq!(csharp_caller_targets(generic), (vec![1], vec![], true));
    for member in ["public Log Name;", "public Log Name { get; }"] {
        let source = format!(
            "class Log {{ public void Target() {{}} }}\n\
             class Binder {{ {member} public void Caller() {{ Name.Target(); }} }}"
        );
        assert_eq!(csharp_caller_targets(&source), (vec![1], vec![], true), "{member}");
    }
    let source = "class Log { public void Target(string value) {} }\n\
                  class Other { public void Target(string value) {} }\n\
                  class Binder { public void Caller() { Find().Target(\"1\"); } }";
    assert_eq!(csharp_caller_targets(source), (vec![], vec![1, 2], false));
    let inherited = "class Log { public void Target() {} }\n\
                     class Base { protected Log Name { get; } }\n\
                     class Binder : Base { public void Caller() { Name.Target(); } }";
    assert_eq!(csharp_caller_targets(inherited), (vec![], vec![1], false));
}

#[test]
fn test_csharp_unknown_argument_keeps_converting_overload_in_both_directions() {
    let source = "class Text {} class Note {}
class Sender {
    public void Send(Text text, int count) {}
    public void Send(Note note, long count) {}
    public void Send(Note note, bool flag) {}
}
class B { public void Go(Sender s, External e) { s.Send(e.Note, 1); } }";
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "Sender.cs", source);
    let first = d20_symbol_id(&context, "Send", "Text text");
    let second = d20_symbol_id(&context, "Send", "long count");
    assert_ne!(first, second);
    for (args, kind) in [
        (json!({"class":"B", "method":["Go"], "direction":"down", "depth":2}), "ambiguousCall"),
        (json!({"targets":[{"symbolId":first}], "direction":"up"}), "ambiguousCaller"),
        (json!({"targets":[{"symbolId":second}], "direction":"up"}), "ambiguousCaller"),
    ] {
        let result = dispatch_tool(&context, "xray_callers", &args);
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let nodes = output["callTree"].as_array().unwrap();
        assert_eq!(nodes.len(), 1, "{output}");
        assert_eq!(nodes[0]["nodeKind"], kind, "{output}");
        let resolution = &nodes[0]["resolution"];
        assert_eq!(resolution["totalCandidates"], 2, "{output}");
        let candidates = resolution["candidates"].as_array().unwrap();
        for id in [&first, &second] {
            assert!(candidates.iter().any(|candidate| candidate["symbolId"] == *id), "{output}");
        }
        assert_eq!(output["resultStatus"]["safeForExhaustiveClaims"], false, "{output}");
    }
}

#[test]
fn test_csharp_unknown_argument_conversion_controls() {
    for (other, args, resolved, ambiguous) in [
        ("Note value, long count", "count: 1, value: e.Note", vec![], vec![3, 4]),
        ("long count, Note value", "count: 1, value: e.Note", vec![], vec![3, 4]),
        ("long count, Text value", "count: 1, value: e.Note", vec![3], vec![]),
        ("Note value, long count", "e.Note, 1L", vec![4], vec![]),
        ("Note value, long count", "new Text(), 1", vec![3], vec![]),
        ("Text value, long count", "e.Note, 1", vec![3], vec![]),
        ("Note value, bool flag", "e.Note, 1", vec![3], vec![]),
    ] {
        let source = format!("class Text {{}} class Note {{}}
class Sender {{
    public void Target(Text value, int count) {{}}
    public void Target({other}) {{}}
}}
class Binder {{ public void Caller(Sender s, External e) {{ s.Target({args}); }} }}");
        let safe = ambiguous.is_empty();
        assert_eq!(csharp_caller_targets(&source), (resolved, ambiguous, safe), "{source}");
    }
    let source = "class Text {} class Note {} class Sender {}
static class Extensions {
    public static void Target(this Sender s, Text value, int count) {}
    public static void Target(this Sender s, Note value, long count) {}
}
class Binder { public void Caller(Sender s, External e) { s.Target(e.Note, 1); } }";
    assert_eq!(csharp_caller_targets(source), (vec![], vec![3, 4], false));
    let source = "class Text {} class Note {}
class Sender {
    public void Target(int count, params Text[] values) {}
    public void Target(long count, params Note[] values) {}
}
class Binder { public void Caller(Sender s, External e) { s.Target(1, e.First, e.Second); } }";
    assert_eq!(csharp_caller_targets(source), (vec![], vec![3, 4], false));
}

#[test]
fn test_csharp_unknown_argument_requires_viable_params_conversion() {
    for (element, resolved, ambiguous) in [
        ("bool", vec![3], vec![]),
        ("long", vec![], vec![3, 4]),
    ] {
        for (extra, suffix) in [("", ""), (", int second", ", 2")] {
            let source = format!("class Text {{}} class Note {{}}
class Sender {{
    public void Target(Text text, int first{extra}) {{}}
    public void Target(Note note, params {element}[] values) {{}}
}}
class Binder {{ public void Caller(Sender s, External e) {{ s.Target(e.Note, 1{suffix}); }} }}");
            let safe = ambiguous.is_empty();
            assert_eq!(csharp_caller_targets(&source), (resolved.clone(), ambiguous.clone(), safe), "{source}");
        }
    }
}

#[test]
fn test_csharp_converted_argument_overload_selection() {
    type Case<'a> = (&'a str, &'a [&'a str], &'a str, &'a str, &'a [u64], &'a [u64]);
    let cases: [Case; 23] = [
        // The exact argument type wins over a conversion.
        ("", &["void Target(object value) {}", "void Target(string value) {}"], "", "Target(\"a\")", &[4], &[]),
        ("", &["void Target(long value) {}", "void Target(int value) {}"], "", "Target(1)", &[4], &[]),
        // C# selects one of these, the index does not show which.
        ("", &["void Target(object value) {}", "void Target(long value) {}"], "", "Target(1)", &[], &[3, 4]),
        // An overload that cannot take the argument does not compete.
        ("", &["void Target(object value) {}", "void Target(int value) {}"], "", "Target(\"a\")", &[3], &[]),
        // An inherited method is reported as unproven, as with exact argument types.
        ("class Base { public void Target(object value) {} }\nclass Item : Base {}", &[], "Item item", "item.Target(1)", &[], &[1]),
        // The receiver's own method wins over an inherited one, unless it is an override.
        ("class Base { public void Target(int value) {} } class Item : Base {\n public void Target(object value) {} }", &[], "Item item", "item.Target(1)", &[2], &[]),
        ("class Base { public virtual void Target(object value) {} public void Target(int value) {} } class Item : Base {\n public override void Target(object value) {} }", &[], "Item item", "item.Target(1)", &[], &[1, 2]),
        // Implementations of the selected interface method are reported as well.
        ("interface ILog { void Target(object value); }\nclass Log : ILog { public void Target(object value) {} }", &[], "ILog log", "log.Target(1)", &[1, 2], &[]),
        // `using static Log` makes the method available by its simple name.
        ("static class Log { public static void Target(object value) {} }", &[], "", "Target(1)", &[], &[1]),
        ("class Base { public static void Target(object value) {} }\nclass Cache<T> : Base {}", &[], "", "Cache<int>.Target(1)", &[], &[1]),
        // Only the name points to the method.
        ("class Log { public void Target(object value) {} }", &["object Find() { return null; }"], "", "Find().Target(1)", &[], &[1]),
        // The receiver has the name of the class.
        ("class Log { public void Target(object value) {} }", &[], "External app", "app.Log.Target(1)", &[1], &[]),
        ("class Log { public External inner; public void Target(object value) {} }", &[], "Log log", "log.inner.Target(1)", &[], &[1]),
        // The type of `Log` is not indexed: a class does not have instance methods.
        ("class Log { public void Target(object value) {} }\nclass Other { public void Target(int value) {} }", &[], "", "Log.Target(1)", &[], &[1, 2]),
        // `Log` and `Log<T>` are different classes.
        ("static class Log { public static void Target(object value) {} }\nclass Log<T> { public static void Target(object value) {} }", &[], "", "Log.Target(1)", &[1], &[]),
        ("static class Log { public static void Target(object value) {} }\nclass Log<T> { public static void Target(object value) {} }", &[], "", "Log<int>.Target(1)", &[2], &[]),
        // The call reaches a protected override in a derived class.
        ("", &["protected virtual void Target(object value) {}", "class Item : Binder { protected override void Target(object value) {} }"], "", "Target(1)", &[3, 4], &[]),
        // The receiver's own method is not accessible, so the inherited one is called.
        ("interface ILog { void Target(object value); }\nclass Base { public void Target(int value) {} }\nclass Item : Base, ILog { void ILog.Target(object value) {} }", &[], "Item item", "item.Target(1)", &[], &[2]),
        ("class Base { public void Target(int value) {} }\nclass Item : Base { private void Target(object value) {} }", &[], "Item item", "item.Target(1)", &[], &[1]),
        ("class Base { public void Target(int value) {} }\nclass Item : Base { void Target(object value) {} }", &[], "Item item", "item.Target(1)", &[], &[1]),
        ("class Base { public void Target(int value) {} }\nclass Item : Base { protected void Target(object value) {} }", &[], "Item item", "item.Target(1)", &[], &[1]),
        // An explicit implementation is called through its interface.
        ("interface ILog { void Target(object value); }\nclass Item : ILog { void ILog.Target(object value) {} }", &[], "ILog log", "log.Target(1)", &[1, 2], &[]),
        // A property with the name of its type leads to the same method.
        ("class Log { public void Target(object value) {} }", &["protected Log Log { get; }"], "", "Log.Target(1)", &[1], &[]),
    ];
    let mut failures = Vec::new();
    for (types, members, parameters, call, resolved, ambiguous) in cases {
        let actual = csharp_caller_targets(&csharp_conversion_source(types, members, parameters, call));
        if actual != (resolved.to_vec(), ambiguous.to_vec(), ambiguous.is_empty()) {
            failures.push(format!("`{types}`, {members:?}, `{call}`: {actual:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    // `Name` is an inherited property, its type is not known.
    let source = "class Log { public void Target(object value) {} }\nclass Base { protected Log Name { get; } }\nclass Binder : Base {\n    public void Caller() { Name.Target(1); }\n}\n";
    assert_eq!(csharp_caller_targets(source), (vec![], vec![1], false));
    // `Log` is a member of the calling class or an unrelated class.
    let log_types = "class AppLogger { public void Target(string value) {} }\nstatic class Log { public static void Target(object value) {} }\n";
    for (binder, expected) in [
        ("class Base { protected AppLogger Log { get; } }\nclass Binder : Base {", (vec![], vec![1, 2], false)),
        ("class Base { protected Log Log { get; } }\nclass Binder : Base {", (vec![2], vec![], true)),
        ("class Other { protected AppLogger Log { get; } }\nclass Binder {", (vec![2], vec![], true)),
        ("record Binder(AppLogger Log) {", (vec![], vec![1, 2], false)),
        ("class Binder<T>(int Count, [Optional] AppLogger Log = null) : Base(Count) {", (vec![], vec![1, 2], false)),
        ("record Base(AppLogger Log);\nrecord Binder : Base {", (vec![], vec![1, 2], false)),
        ("record Base(AppLogger Log);\nrecord Binder(AppLogger Inner) : Base(Inner) {", (vec![], vec![1, 2], false)),
        ("record Base(int Id) { protected AppLogger Log { get; } }\nrecord Binder(int Id) : Base(Id) {", (vec![], vec![1, 2], false)),
        ("record Binder([Description(\"a) b\")] AppLogger Log) {", (vec![], vec![1, 2], false)),
        ("record Binder(Log Log) {", (vec![2], vec![], true)),
        ("class Base(AppLogger Log) {}\nclass Binder : Base {", (vec![2], vec![], true)),
        ("record Binder(AppLogger Logger, int Log2) {", (vec![2], vec![], true)),
    ] {
        let source = format!("{log_types}{binder}\n    public void Caller() {{ Log.Target(\"a\"); }}\n}}\n");
        assert_eq!(csharp_caller_targets(&source), expected, "{source}");
    }
    let source = "class AppLogger {}\nstatic class Ext { public static void Target(this AppLogger log, string value) {} }\nstatic class Log { public static void Target(object value) {} }\nclass Base { protected AppLogger Log { get; } }\nclass Binder : Base { public void Caller() { Log.Target(\"a\"); } }\n";
    assert_eq!(csharp_caller_targets(source), (vec![], vec![2, 3], false));
    let other_part = format!("{log_types}partial class Binder {{ AppLogger Log {{ get; }} }}\n");
    let calling_part = "partial class Binder {\n    public void Caller() { Log.Target(\"a\"); }\n}\n";
    assert_eq!(
        csharp_caller_targets_in(&[("Other.cs", &other_part), ("Binding.cs", calling_part)]),
        (vec![], vec![1, 2], false),
    );
    // A nested or derived type can call a method that is not public.
    for source in [
        "class Item {\n    private void Target(object value) {}\n    class Binder {\n        public void Caller(Item item) { item.Target(1); }\n    }\n}\n",
        "class Item {\n    protected static void Target(object value) {}\n}\nclass Binder : Item {\n    public void Caller() { Item.Target(1); }\n}\n",
    ] {
        assert_eq!(csharp_caller_targets(source), (vec![2], vec![], true), "{source}");
    }
    // `Base(Id)` in a base list names the type `Base`.
    for kind in ["record", "class"] {
        let source = format!("{kind} Base(int Id) {{ protected void Target(object value) {{}} }}\n{kind} Binder(int Id) : Base(Id) {{\n    public void Caller() {{ Target(1); }}\n}}\n");
        assert_eq!(csharp_caller_targets(&source), (vec![], vec![1], false), "{source}");
    }
    // An enclosing type can declare the method.
    let source = "class Outer {\n    void Target(object value) {}\n    class Binder {\n        public void Caller(Outer outer) { Target(1); }\n    }\n}\n";
    assert_eq!(csharp_caller_targets(source), (vec![], vec![2], false));
}

#[test]
fn test_d20_integer_suffix_selects_long_overload() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(
        &root,
        "D20IntegerSuffix.cs",
        D20_INTEGER_SUFFIX_SOURCE,
    );

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallLong"],
            "class": "NumericRouter",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let number_nodes: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"].as_str() == Some("Number"))
        .collect();
    assert_eq!(number_nodes.len(), 1, "{}", output);
    assert_eq!(number_nodes[0]["line"].as_u64(), Some(4), "{}", output);
}

#[test]
fn test_d20_nested_this_receiver_remains_ambiguous() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(
        &root,
        "D20NestedReceiver.cs",
        D20_NESTED_RECEIVER_SOURCE,
    );

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallNested"],
            "class": "NestedCaller",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let route_nodes: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"].as_str() == Some("Route"))
        .collect();
    assert_eq!(route_nodes.len(), 1, "{}", output);
    assert_eq!(route_nodes[0]["nodeKind"].as_str(), Some("ambiguousCall"), "{}", output);
    assert_eq!(
        route_nodes[0]["resolution"]["candidates"].as_array().unwrap().len(),
        2,
        "{}",
        output
    );
}


#[test]
fn test_d20_params_array_expanded_form_resolves_element_type() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Params.cs", D20_PARAMS_SOURCE);

    {
        let index = context.def_index.as_ref().unwrap().read().unwrap();
        let pack_definitions = &index.name_index["pack"];
        let params_definition = pack_definitions.iter().copied()
            .find(|&candidate| index.definitions[candidate as usize].line_start == 3)
            .unwrap();
        let callable = index.csharp_semantics.callable_for_definition(params_definition).unwrap();
        assert!(callable.parameters[0].is_params, "{:?}", callable.parameters);
        assert_eq!(
            index.csharp_semantics.strings.get(callable.parameters[0].ty),
            Some("System.Int32[]")
        );
        let caller = index.name_index["callexpanded"][0];
        let shape = index.csharp_semantics.call_shape(caller, 0).unwrap();
        assert_eq!(shape.arguments.len(), 2, "{shape:?}");
    }

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallExpanded"],
            "class": "ParamsTarget",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let pack_nodes: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"].as_str() == Some("Pack"))
        .collect();
    assert_eq!(pack_nodes.len(), 1, "{}", output);
    assert_eq!(pack_nodes[0]["line"].as_u64(), Some(3), "{}", output);
}

#[test]
fn test_d20_unknown_argument_reports_ambiguity_without_traversal() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallUnknown"],
            "class": "Router",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let call_tree = output["callTree"].as_array().unwrap();
    let exact_route_nodes: Vec<_> = call_tree
        .iter()
        .filter(|node| {
            node["nodeKind"].as_str() == Some("callee")
                && node["method"].as_str() == Some("Route")
        })
        .collect();
    let ambiguous_route_nodes: Vec<_> = call_tree
        .iter()
        .filter(|node| {
            node["nodeKind"].as_str() == Some("ambiguousCall")
                && node["method"].as_str() == Some("Route")
        })
        .collect();
    let reasons = output["resultStatus"]["reasons"].as_array().unwrap();

    assert!(exact_route_nodes.is_empty(), "{}", output);
    assert_eq!(ambiguous_route_nodes.len(), 1, "{}", output);
    assert!(
        reasons.iter().any(|reason| reason.as_str() == Some("ambiguous_overload")),
        "{}",
        output
    );
}

#[test]
fn test_d20_qualified_receiver_avoids_namespace_collision() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Namespaces.cs", D20_NAMESPACE_SOURCE);

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["CallOne"],
            "class": "NamespaceCaller",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let same_name_nodes: Vec<_> = output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["method"].as_str() == Some("SameName"))
        .collect();

    assert_eq!(same_name_nodes.len(), 1, "{}", output);
    assert_eq!(same_name_nodes[0]["line"].as_u64(), Some(3), "{}", output);
}

#[test]
fn test_d20_definitions_exposes_distinct_overload_symbol_ids() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);

    let result = dispatch_tool(
        &context,
        "xray_definitions",
        &json!({
            "name": ["Route"],
            "parent": ["Router"],
            "exactNameOnly": true
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let definitions = output["definitions"].as_array().unwrap();
    assert_eq!(definitions.len(), 2, "{}", output);
    let symbol_ids: std::collections::HashSet<_> = definitions.iter()
        .map(|definition| definition["symbolId"].as_str().unwrap())
        .collect();
    assert_eq!(symbol_ids.len(), 2, "{}", output);
    assert!(definitions.iter().all(|definition| {
        definition["qualifiedType"].as_str() == Some("Demo.Router")
    }), "{}", output);
}

#[test]
fn test_xray_callers_di_implementation_roots_find_interface_receiver() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context_files(
        &root,
        &[
            ("WorkflowManagerBlock.cs", D20_DI_IMPLEMENTATION_SOURCE),
            ("WorkflowController.cs", D20_DI_CALLER_SOURCE),
        ],
    );
    let symbol_id = {
        let index = context.def_index.as_ref().unwrap().read().unwrap();
        let definition_index = index.name_index["fetch"]
            .iter()
            .copied()
            .find(|&candidate| {
                index.definitions[candidate as usize]
                    .parent
                    .as_deref()
                    .is_some_and(|parent| parent.ends_with("WorkflowManagerBlock"))
            })
            .unwrap();
        index.csharp_semantics.symbol_id_for_definition(definition_index)
            .unwrap()
            .as_public_id()
    };

    let queries = [
        (
            "interface",
            json!({
                "method": ["Fetch"],
                "class": "IWorkflowManager",
                "direction": "up",
                "depth": 1,
                "productionOnly": true,
                "resolveInterfaces": true
            }),
        ),
        (
            "fully-qualified implementation",
            json!({
                "method": ["Fetch"],
                "class": "Demo.WorkflowManagerBlock",
                "direction": "up",
                "depth": 1,
                "productionOnly": true,
                "resolveInterfaces": true
            }),
        ),
        (
            "short implementation",
            json!({
                "method": ["Fetch"],
                "class": "WorkflowManagerBlock",
                "direction": "up",
                "depth": 1,
                "productionOnly": true,
                "resolveInterfaces": true
            }),
        ),
        (
            "implementation symbolId",
            json!({
                "targets": [{ "symbolId": symbol_id }],
                "direction": "up",
                "depth": 1,
                "productionOnly": true,
                "resolveInterfaces": true
            }),
        ),
    ];

    let mut missing = Vec::new();
    for (label, args) in queries {
        let result = dispatch_tool(&context, "xray_callers", &args);
        assert!(!result.is_error, "{label}: {}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let has_caller = output["callTree"].as_array().unwrap().iter().any(|node| {
            node["class"].as_str() == Some("WorkflowController")
                && node["method"].as_str() == Some("Handle")
        });
        if !has_caller {
            missing.push(format!("{label}: {output:#}"));
        }
    }

    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn test_d20_symbol_id_golden_vector() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);
    let symbol_id = d20_symbol_id(&context, "Route", "int value");

    assert_eq!(
        symbol_id,
        "cs:v1:542d9ed0fc8dac26cf66119daaabf146508c9506ef2e87350f2bc4bc3eac4e77"
    );
}

#[test]
fn test_d20_explicit_interface_implementations_have_distinct_symbol_ids() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(
        &root,
        "D20ExplicitInterfaces.cs",
        D20_EXPLICIT_INTERFACE_SOURCE,
    );

    let index = context.def_index.as_ref().unwrap().read().unwrap();
    let run_definitions: Vec<_> = index.name_index["run"].iter()
        .copied()
        .filter(|&candidate| {
            index.definitions[candidate as usize].parent.as_deref() == Some("ExplicitRunner")
        })
        .collect();
    assert_eq!(run_definitions.len(), 2);
    let symbol_ids: std::collections::HashSet<_> = run_definitions.iter()
        .map(|&candidate| index.csharp_semantics.symbol_id_for_definition(candidate).unwrap())
        .collect();
    assert_eq!(symbol_ids.len(), 2);
}

#[test]
fn test_d20_symbol_id_normalizes_generic_aliases_and_whitespace() {
    let first_temp = tempfile::tempdir().unwrap();
    let first_root = crate::canonicalize_test_root(first_temp.path());
    let first = d20_callers_context(
        &first_root,
        "FormatTarget.cs",
        D20_GENERIC_ALIAS_SOURCE,
    );
    let first_id = d20_symbol_id(&first, "Map", "List<int>");

    let second_temp = tempfile::tempdir().unwrap();
    let second_root = crate::canonicalize_test_root(second_temp.path());
    let second = d20_callers_context(
        &second_root,
        "FormatTarget.cs",
        D20_GENERIC_CANONICAL_SOURCE,
    );
    let second_id = d20_symbol_id(&second, "Map", "List< System.Int32 >");

    assert_eq!(first_id, second_id);
}

#[test]
fn test_d20_legacy_root_reports_ambiguity_without_traversal() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["Route"],
            "class": "Router",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["callTree"].as_array().unwrap().is_empty(), "{}", output);
    assert_eq!(output["rootResolution"]["status"], "ambiguous", "{}", output);
    assert_eq!(
        output["rootResolution"]["candidates"].as_array().unwrap().len(),
        2,
        "{}",
        output
    );
    assert_eq!(output["resultStatus"]["status"], "partial", "{}", output);
    assert!(output["resultStatus"]["reasons"].as_array().unwrap().iter()
        .any(|reason| reason.as_str() == Some("ambiguous_root")), "{}", output);
}

#[test]
fn test_d20_legacy_policy_preserves_unsafe_root_fan_out() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["Route"],
            "class": "Router",
            "direction": "down",
            "depth": 1,
            "ambiguityPolicy": "legacy"
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let methods: std::collections::HashSet<_> = output["callTree"].as_array().unwrap().iter()
        .filter_map(|node| node["method"].as_str())
        .collect();
    assert_eq!(methods, std::collections::HashSet::from(["IntTarget", "StringTarget"]), "{}", output);
    assert_eq!(output["resultStatus"]["safeForExactSemantics"], false, "{}", output);
    assert!(output["resultStatus"]["reasons"].as_array().unwrap().iter()
        .any(|reason| reason.as_str() == Some("legacy_ambiguous_fanout")), "{}", output);
}

#[test]
fn test_d20_exact_symbol_selects_empty_body_implementation() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Partial.cs", D20_PARTIAL_SOURCE);
    let symbol_id = d20_symbol_id(&context, "Run", "partial void Run");

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "targets": [{ "symbolId": symbol_id }],
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["rootResolution"]["line"].as_u64(), Some(4), "{}", output);
    assert!(output["callTree"].as_array().unwrap().is_empty(), "{}", output);
}


#[test]
fn test_d20_exact_symbol_down_traverses_selected_overload_body() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);
    let symbol_id = d20_symbol_id(&context, "Route", "int value");

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "targets": [{ "symbolId": symbol_id }],
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let methods: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter_map(|node| node["method"].as_str())
        .collect();
    assert_eq!(methods, vec!["IntTarget"], "{}", output);
    assert_eq!(output["rootResolution"]["status"], "exact", "{}", output);
    assert_eq!(output["rootResolution"]["symbolId"], symbol_id, "{}", output);
}

#[test]
fn test_d20_exact_symbol_up_excludes_other_and_ambiguous_callers() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);
    let symbol_id = d20_symbol_id(&context, "Route", "int value");

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "targets": [{ "symbolId": symbol_id }],
            "direction": "up",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let methods: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter_map(|node| node["method"].as_str())
        .collect();
    assert_eq!(methods, vec!["CallInt", "CallUnknown", "CallThroughThis"], "{}", output);
    assert_eq!(output["rootResolution"]["symbolId"], symbol_id, "{}", output);
}

#[test]
fn test_d20_exact_symbol_up_surfaces_ambiguous_reference() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);
    let symbol_id = d20_symbol_id(&context, "Route", "int value");

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "targets": [{ "symbolId": symbol_id }],
            "direction": "up",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let ambiguous = output["callTree"].as_array().unwrap().iter()
        .find(|node| node["method"].as_str() == Some("CallUnknown"))
        .unwrap_or_else(|| panic!("{}", output));
    assert_eq!(ambiguous["nodeKind"].as_str(), Some("ambiguousCaller"), "{}", output);
    assert_eq!(ambiguous["resolution"]["status"].as_str(), Some("ambiguous"), "{}", output);
    assert_eq!(output["resultStatus"]["status"].as_str(), Some("partial"), "{}", output);
    assert!(output["resultStatus"]["reasons"].as_array().unwrap().iter()
        .any(|reason| reason.as_str() == Some("ambiguous_overload")), "{}", output);
}

#[test]
fn test_d20_multiple_body_root_reports_invalid_ambiguity() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(
        &root,
        "D20MultipleBodies.cs",
        D20_MULTIPLE_BODIES_SOURCE,
    );

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["Run"],
            "class": "ConditionalTarget",
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["callTree"].as_array().unwrap().is_empty(), "{}", output);
    assert_eq!(
        output["rootResolution"]["reason"].as_str(),
        Some("invalid_multiple_bodies"),
        "{}",
        output
    );
    assert_eq!(output["resultStatus"]["status"].as_str(), Some("partial"), "{}", output);
}

#[test]
fn test_d20_exact_symbol_rejects_noncanonical_id() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(&root, "D20Overloads.cs", D20_OVERLOAD_SOURCE);

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "targets": [{ "symbolId": format!("cs:v1:{}", "A".repeat(64)) }]
        }),
    );
    assert!(result.is_error);
    assert!(result.content[0].text.contains("64 lowercase hex"));
}

#[test]
fn test_xray_callers_typescript_root_ambiguity_candidates_are_truncated() {
    // Create 15 classes each with a method named "OnInit" — exceeds MAX_LISTED (10)
    let num_classes = 15;
    let mut content_idx: HashMap<String, Vec<Posting>> = HashMap::new();
    let mut files: Vec<String> = Vec::new();
    let mut definitions: Vec<DefinitionEntry> = Vec::new();

    for i in 0..num_classes {
        let class_name = format!("Component{}", i);
        let file_name = format!("C:\\src\\{}.ts", class_name);
        files.push(file_name.clone());

        // Class definition
        definitions.push(DefinitionEntry {
            file_id: i as u32, name: class_name.clone(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 100,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        });
        // Method definition
        definitions.push(DefinitionEntry {
            file_id: i as u32, name: "OnInit".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some(class_name.clone()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        });

        content_idx.entry("oninit".to_string()).or_default().push(
            Posting { file_id: i as u32, lines: vec![10] }
        );
    }

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();

    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    for (i, f) in files.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(f)), i as u32);
    }

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files.clone(),
        index: content_idx, total_tokens: 500,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![50; num_classes],
        ..Default::default()
    };

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["ts".to_string()],
        files,
        definitions,
        name_index, kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index, path_to_id,
        method_calls: HashMap::new(), ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        server_ext: "ts".to_string(),
        ..Default::default()
    };

    let result = dispatch_tool(&ctx, "xray_callers", &json!({ "method": ["OnInit"] }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["callTree"].as_array().unwrap().is_empty(), "{output}");
    assert_eq!(output["rootResolution"]["status"], "ambiguous");
    assert_eq!(
        output["rootResolution"]["reason"],
        "ambiguous_typescript_root"
    );
    assert_eq!(output["rootResolution"]["totalCandidates"], 15);
    assert_eq!(output["rootResolution"]["candidatesTruncated"], true);
    assert_eq!(
        output["rootResolution"]["candidates"]
            .as_array()
            .unwrap()
            .len(),
        10
    );
    assert_eq!(output["resultStatus"]["status"], "partial");
}

#[test]
fn test_xray_callers_ambiguity_warning_truncated() {
    let num_classes = 15;
    let mut content_idx: HashMap<String, Vec<Posting>> = HashMap::new();
    let mut files: Vec<String> = Vec::new();
    let mut definitions: Vec<DefinitionEntry> = Vec::new();

    for i in 0..num_classes {
        let class_name = format!("Component{}", i);
        let file_name = format!("C:\\src\\{}.cs", class_name);
        files.push(file_name);

        definitions.push(DefinitionEntry {
            file_id: i as u32, name: class_name.clone(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 100,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        });
        definitions.push(DefinitionEntry {
            file_id: i as u32, name: "OnInit".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some(class_name), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        });

        content_idx.entry("oninit".to_string()).or_default().push(
            Posting { file_id: i as u32, lines: vec![10] }
        );
    }

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();

    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    for (i, file) in files.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(file)), i as u32);
    }

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files.clone(),
        index: content_idx, total_tokens: 500,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50; num_classes],
        ..Default::default()
    };

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files,
        definitions,
        name_index, kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index, path_to_id,
        method_calls: HashMap::new(), ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        server_ext: "cs".to_string(),
        ..Default::default()
    };

    let result = dispatch_tool(&ctx, "xray_callers", &json!({ "method": ["OnInit"] }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let warning = output["warning"].as_str().unwrap();
    assert!(warning.contains("15 classes"), "{warning}");
    assert!(warning.contains("showing first 10"), "{warning}");
    assert!(warning.len() < 500, "warning is too long: {}", warning.len());
}

#[test]
fn test_xray_callers_ambiguity_warning_few_classes() {
    // Create 3 classes each with a method named "Initialize" — within MAX_LISTED (10)
    // When called without `class` param, should get a warning listing ALL 3 classes.
    let num_classes = 3;
    let mut content_idx: HashMap<String, Vec<Posting>> = HashMap::new();
    let mut files: Vec<String> = Vec::new();
    let mut definitions: Vec<DefinitionEntry> = Vec::new();

    let class_names = ["AlphaService", "BetaService", "GammaService"];
    for (i, class_name) in class_names.iter().enumerate() {
        let file_name = format!("C:\\src\\{}.cs", class_name);
        files.push(file_name.clone());

        definitions.push(DefinitionEntry {
            file_id: i as u32, name: class_name.to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 100,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        });
        definitions.push(DefinitionEntry {
            file_id: i as u32, name: "Initialize".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some(class_name.to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        });

        content_idx.entry("initialize".to_string()).or_default().push(
            Posting { file_id: i as u32, lines: vec![10] }
        );
    }

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    for (i, f) in files.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(f)), i as u32);
    }

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files.clone(),
        index: content_idx, total_tokens: 300,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50; num_classes],
        ..Default::default()
    };

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files,
        definitions,
        name_index, kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index, path_to_id,
        method_calls: HashMap::new(), ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    // No `class` param → should produce a warning listing all 3 classes
    let result = dispatch_tool(&ctx, "xray_callers", &json!({ "method": ["Initialize"] }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let warning = output["warning"].as_str().expect("should have warning when method is in multiple classes");

    // Warning should mention total count (3)
    assert!(warning.contains("3 classes"), "Warning should mention 3 classes, got: {}", warning);
    // Warning should list all 3 class names (sorted alphabetically)
    assert!(warning.contains("AlphaService"), "Warning should list AlphaService, got: {}", warning);
    assert!(warning.contains("BetaService"), "Warning should list BetaService, got: {}", warning);
    assert!(warning.contains("GammaService"), "Warning should list GammaService, got: {}", warning);
    // Warning should NOT say "showing first" (since ≤10 classes)
    assert!(!warning.contains("showing first"), "Warning should NOT be truncated for ≤10 classes, got: {}", warning);
    // Warning should suggest using `class` parameter
    assert!(warning.contains("class"), "Warning should suggest using 'class' parameter, got: {}", warning);
}

#[test]
fn test_xray_callers_batch_ambiguity_warning() {
    // Batch callers (method=["Foo","Bar"]) should produce per-method ambiguity warnings
    // when method is defined in multiple classes and no class filter is set.
    use std::path::PathBuf;

    let mut content_idx: HashMap<String, Vec<Posting>> = HashMap::new();
    let files = vec![
        "C:\\src\\ServiceA.cs".to_string(),
        "C:\\src\\ServiceB.cs".to_string(),
    ];
    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "ServiceA".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 100,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "Foo".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("ServiceA".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "ServiceB".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 100,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "Foo".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("ServiceB".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    content_idx.entry("foo".to_string()).or_default().push(
        Posting { file_id: 0, lines: vec![10] }
    );
    content_idx.entry("foo".to_string()).or_default().push(
        Posting { file_id: 1, lines: vec![10] }
    );

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    for (i, f) in files.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(f)), i as u32);
    }

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files.clone(),
        index: content_idx, total_tokens: 200,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50; 2],
        ..Default::default()
    };

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files,
        definitions,
        name_index, kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index, path_to_id,
        method_calls: HashMap::new(), ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    // Batch call with "Foo,NonExistent" — Foo should get warning, NonExistent should get hint
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["Foo","NonExistent"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let results = output["results"].as_array().expect("should have results array");
    assert_eq!(results.len(), 2, "batch should have 2 per-method results");

    // First method (Foo) — should have warning about 2 classes
    let foo_result = &results[0];
    assert_eq!(foo_result["method"].as_str().unwrap(), "Foo");
    let warning = foo_result["warning"].as_str().expect("Foo should have ambiguity warning");
    assert!(warning.contains("2 classes"), "Warning should mention 2 classes, got: {}", warning);
    assert!(warning.contains("ServiceA"), "Warning should list ServiceA");
    assert!(warning.contains("ServiceB"), "Warning should list ServiceB");

    // Second method (NonExistent) — should have hint (nearest match) but no warning
    let ne_result = &results[1];
    assert_eq!(ne_result["method"].as_str().unwrap(), "NonExistent");
    assert!(ne_result.get("warning").is_none() || ne_result["warning"].is_null(),
        "NonExistent should not have ambiguity warning");
    // hint may or may not exist depending on nearest match — just verify no crash
}

#[test]
fn test_xray_callers_batch_truncated_flag() {
    // Batch callers with maxTotalNodes=1 should produce truncated=true per-method
    use std::path::PathBuf;

    let files = vec!["C:\\src\\Svc.cs".to_string()];
    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "Svc".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 100,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "DoWork".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("Svc".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut content_idx: HashMap<String, Vec<Posting>> = HashMap::new();
    content_idx.entry("dowork".to_string()).or_default().push(
        Posting { file_id: 0, lines: vec![10] }
    );

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from(&files[0])), 0);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files.clone(),
        index: content_idx, total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50],
        ..Default::default()
    };

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files,
        definitions,
        name_index, kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index, path_to_id,
        method_calls: HashMap::new(), ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    // Batch call with maxTotalNodes=1 to force truncation
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["DoWork","DoWork"],
        "maxTotalNodes": 1
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let results = output["results"].as_array().expect("should have results");

    // Each per-method result should have truncated field
    for r in results {
        assert!(r.get("truncated").is_some(), "per-method result should have truncated field");
    }

    // nodesVisited should be present (for up direction)
    for r in results {
        assert!(r.get("nodesVisited").is_some(), "per-method result should have nodesVisited field");
    }
}

#[test]
fn test_xray_callers_no_ambiguity_warning_with_class_param() {
    // Same setup as above (3 classes with "Initialize") but WITH `class` param → no warning.
    let mut content_idx: HashMap<String, Vec<Posting>> = HashMap::new();
    let mut files: Vec<String> = Vec::new();
    let mut definitions: Vec<DefinitionEntry> = Vec::new();

    let class_names = ["AlphaService", "BetaService", "GammaService"];
    for (i, class_name) in class_names.iter().enumerate() {
        let file_name = format!("C:\\src\\{}.cs", class_name);
        files.push(file_name.clone());

        definitions.push(DefinitionEntry {
            file_id: i as u32, name: class_name.to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 100,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        });
        definitions.push(DefinitionEntry {
            file_id: i as u32, name: "Initialize".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some(class_name.to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        });

        content_idx.entry("initialize".to_string()).or_default().push(
            Posting { file_id: i as u32, lines: vec![10] }
        );
        content_idx.entry(class_name.to_lowercase()).or_default().push(
            Posting { file_id: i as u32, lines: vec![1, 10] }
        );
    }

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    for (i, f) in files.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(f)), i as u32);
    }

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files.clone(),
        index: content_idx, total_tokens: 300,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50; 3],
        ..Default::default()
    };

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files,
        definitions,
        name_index, kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index, path_to_id,
        method_calls: HashMap::new(), ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    // WITH `class` param → should NOT produce a warning
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["Initialize"],
        "class": "AlphaService"
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output.get("warning").is_none(),
        "No warning should be emitted when 'class' parameter is provided. Got: {:?}",
        output.get("warning"));
}

#[test]
fn test_xray_callers_no_ambiguity_warning_single_class() {
    // Method exists in only 1 class → no warning even without `class` param.
    let ctx = make_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["QueryInternalAsync"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output.get("warning").is_none(),
        "No warning should be emitted when method exists in only 1 class. Got: {:?}",
        output.get("warning"));
}


#[test]
fn test_xray_callers_exclude_dir_and_file() {
    // Set up: MethodA is defined in ServiceA (dir: src\services)
    // MethodA is called from ControllerB (dir: src\controllers) and from TestC (dir: src\tests)
    let mut content_idx = HashMap::new();
    content_idx.insert("methoda".to_string(), vec![
        Posting { file_id: 0, lines: vec![10] },
        Posting { file_id: 1, lines: vec![25] },
        Posting { file_id: 2, lines: vec![15] },
    ]);
    content_idx.insert("servicea".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![5] },
        Posting { file_id: 2, lines: vec![3] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "C:\\src\\services\\ServiceA.cs".to_string(),
            "C:\\src\\controllers\\ControllerB.cs".to_string(),
            "C:\\src\\tests\\TestC.cs".to_string(),
        ],
        index: content_idx, total_tokens: 300,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![100, 100, 100],
        ..Default::default()
    };

    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "ServiceA".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "MethodA".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("ServiceA".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "ControllerB".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "HandleRequest".to_string(),
            kind: DefinitionKind::Method, line_start: 20, line_end: 35,
            parent: Some("ControllerB".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 2, name: "TestC".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 40,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 2, name: "TestMethodA".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 25,
            parent: Some("TestC".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\services\\ServiceA.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\controllers\\ControllerB.cs")), 1);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\tests\\TestC.cs")), 2);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![
            "C:\\src\\services\\ServiceA.cs".to_string(),
            "C:\\src\\controllers\\ControllerB.cs".to_string(),
            "C:\\src\\tests\\TestC.cs".to_string(),
        ],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls: HashMap::new(),
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    // Test excludeDir: exclude "tests" directory
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["MethodA"],
        "class": "ServiceA",
        "depth": 1,
        "excludeDir": ["tests"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();

    // Should NOT contain callers from the "tests" directory
    for node in tree {
        let file = node["file"].as_str().unwrap_or("");
        assert!(!file.to_lowercase().contains("test"),
            "excludeDir should filter out test files, but found: {}", file);
    }

    // Test excludeFile: exclude "TestC" file pattern
    let result2 = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["MethodA"],
        "class": "ServiceA",
        "depth": 1,
        "excludeFile": ["TestC"]
    }));
    assert!(!result2.is_error);
    let output2: Value = serde_json::from_str(&result2.content[0].text).unwrap();
    let tree2 = output2["callTree"].as_array().unwrap();

    for node in tree2 {
        let file = node["file"].as_str().unwrap_or("");
        assert!(!file.to_lowercase().contains("testc"),
            "excludeFile should filter out TestC, but found: {}", file);
    }
}

#[test]
fn test_xray_callers_cycle_detection_down() {
    // Set up: MethodA (in ClassA) calls MethodB (in ClassB),
    // and MethodB calls MethodA back — creating a cycle.
    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "ClassA".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "MethodA".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 30,
            parent: Some("ClassA".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "ClassB".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "MethodB".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 30,
            parent: Some("ClassB".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\ClassA.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\ClassB.cs")), 1);

    // MethodA (def index 1) calls MethodB; MethodB (def index 3) calls MethodA
    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(1, vec![CallSite {
        method_name: "MethodB".to_string(),
        receiver_type: Some("ClassB".to_string()),
        line: 20,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);
    method_calls.insert(3, vec![CallSite {
        method_name: "MethodA".to_string(),
        receiver_type: Some("ClassA".to_string()),
        line: 20,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec!["C:\\src\\ClassA.cs".to_string(), "C:\\src\\ClassB.cs".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls,
        ..Default::default()
    };

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec!["C:\\src\\ClassA.cs".to_string(), "C:\\src\\ClassB.cs".to_string()],
        index: HashMap::new(), total_tokens: 0,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50, 50],
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    // direction=down with depth=5 — cycle should be stopped by visited set
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["MethodA"],
        "class": "ClassA",
        "direction": "down",
        "depth": 5,
        "maxTotalNodes": 50
    }));
    assert!(!result.is_error, "Cycle in call graph should not cause error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Should complete and have some nodes (MethodA → MethodB, but MethodB → MethodA is blocked)
    let tree = output["callTree"].as_array().unwrap();
    let total_nodes = output["summary"]["totalNodes"].as_u64().unwrap();
    assert!(total_nodes > 0, "Should find at least one callee before cycle is detected");
    // The cycle means we can't recurse forever — total nodes should be bounded
    assert!(total_nodes <= 10, "Cycle detection should prevent runaway recursion, got {} nodes", total_nodes);

    // First level should find MethodB as a callee
    if !tree.is_empty() {
        let callee_names: Vec<&str> = tree.iter().filter_map(|n| n["method"].as_str()).collect();
        assert!(callee_names.contains(&"MethodB"),
            "MethodA should call MethodB. Got callees: {:?}", callee_names);
    }
}
#[test]
fn test_xray_callers_cycle_detection() {
    // Regression test: A recursive call graph (A calls B, B calls A) must NOT
    // cause infinite recursion in `xray_callers` direction="up".
    //
    // Setup:
    //   ServiceA.MethodA() calls ServiceB.MethodB()
    //   ServiceB.MethodB() calls ServiceA.MethodA()
    //
    // Searching callers of MethodA (up) should find MethodB as a caller,
    // then when recursing to find callers of MethodB it should find MethodA
    // but the visited set must stop the recursion.

    let mut content_idx = HashMap::new();
    // MethodA token appears in file 0 (definition) and file 1 (call site in MethodB)
    content_idx.insert("methoda".to_string(), vec![
        Posting { file_id: 0, lines: vec![10] },  // definition in ServiceA
        Posting { file_id: 1, lines: vec![20] },  // call site in ServiceB.MethodB
    ]);
    // MethodB token appears in file 1 (definition) and file 0 (call site in MethodA)
    content_idx.insert("methodb".to_string(), vec![
        Posting { file_id: 1, lines: vec![10] },  // definition in ServiceB
        Posting { file_id: 0, lines: vec![20] },  // call site in ServiceA.MethodA
    ]);
    // Class tokens for parent filtering
    content_idx.insert("servicea".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![20] },  // ServiceB references ServiceA
    ]);
    content_idx.insert("serviceb".to_string(), vec![
        Posting { file_id: 1, lines: vec![1] },
        Posting { file_id: 0, lines: vec![20] },  // ServiceA references ServiceB
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "C:\\src\\ServiceA.cs".to_string(),
            "C:\\src\\ServiceB.cs".to_string(),
        ],
        index: content_idx, total_tokens: 200,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![100, 100],
        ..Default::default()
    };

    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "ServiceA".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "MethodA".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 30,
            parent: Some("ServiceA".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "ServiceB".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "MethodB".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 30,
            parent: Some("ServiceB".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\ServiceA.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\ServiceB.cs")), 1);

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    // MethodB (di=3) calls MethodA at line 20
    method_calls.insert(3, vec![CallSite {
        method_name: "MethodA".to_string(),
        receiver_type: Some("ServiceA".to_string()),
        line: 20,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);
    // MethodA (di=1) calls MethodB at line 20
    method_calls.insert(1, vec![CallSite {
        method_name: "MethodB".to_string(),
        receiver_type: Some("ServiceB".to_string()),
        line: 20,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec!["C:\\src\\ServiceA.cs".to_string(), "C:\\src\\ServiceB.cs".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls,
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    // direction=up (default) with depth=5 — cycle should be stopped by visited set
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["MethodA"],
        "class": "ServiceA",
        "depth": 5,
        "maxTotalNodes": 50
    }));
    assert!(!result.is_error,
        "Cycle in call graph (up direction) should not cause error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Should complete and have some nodes (MethodB calls MethodA, but recursing
    // into callers of MethodB would find MethodA again — blocked by visited set)
    let tree = output["callTree"].as_array().unwrap();
    let total_nodes = output["summary"]["totalNodes"].as_u64().unwrap();
    assert!(total_nodes > 0,
        "Should find at least one caller before cycle is detected");
    // The cycle means we can't recurse forever — total nodes should be bounded
    assert!(total_nodes <= 10,
        "Cycle detection should prevent runaway recursion, got {} nodes", total_nodes);

    // First level should find MethodB as a caller of MethodA
    if !tree.is_empty() {
        let caller_names: Vec<&str> = tree.iter().filter_map(|n| n["method"].as_str()).collect();
        assert!(caller_names.contains(&"MethodB"),
            "MethodA should be called by MethodB. Got callers: {:?}", caller_names);
    }

    // Verify nodesVisited is reported (shows the visited set was used)
    assert!(output["summary"]["nodesVisited"].as_u64().is_some(),
        "Summary should include nodesVisited count");
}

#[test]
fn test_xray_callers_ext_filter_comma_split() {
    // Setup: DataService.cs defines ProcessData; callers exist in both .cs and .txt files.
    // The ext parameter should filter caller files by extension.
    let mut content_idx = HashMap::new();
    content_idx.insert("processdata".to_string(), vec![
        Posting { file_id: 0, lines: vec![20] },   // definition site
        Posting { file_id: 1, lines: vec![15] },   // caller in .cs file
        Posting { file_id: 2, lines: vec![10] },   // caller in .txt file
    ]);
    content_idx.insert("dataservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![5, 15] },
        Posting { file_id: 2, lines: vec![3, 10] },
    ]);
    content_idx.insert("cscontroller".to_string(), vec![
        Posting { file_id: 1, lines: vec![1] },
    ]);
    content_idx.insert("scriptrunner".to_string(), vec![
        Posting { file_id: 2, lines: vec![1] },
    ]);

    let trigram = build_trigram_index(&content_idx);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "C:\\src\\DataService.cs".to_string(),
            "C:\\src\\CsController.cs".to_string(),
            "C:\\src\\script.txt".to_string(),
        ],
        index: content_idx, total_tokens: 200,
        extensions: vec!["cs".to_string(), "txt".to_string()],
        file_token_counts: vec![80, 60, 60],
        trigram, ..Default::default()
    };

    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "DataService".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "ProcessData".to_string(),
            kind: DefinitionKind::Method, line_start: 18, line_end: 30,
            parent: Some("DataService".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "CsController".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 40,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "HandleRequest".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 25,
            parent: Some("CsController".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 2, name: "ScriptRunner".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 30,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 2, name: "RunScript".to_string(),
            kind: DefinitionKind::Method, line_start: 5, line_end: 20,
            parent: Some("ScriptRunner".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\DataService.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\CsController.cs")), 1);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\script.txt")), 2);

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    // HandleRequest (di=3) calls ProcessData at line 15
    method_calls.insert(3, vec![CallSite {
        method_name: "ProcessData".to_string(),
        receiver_type: Some("DataService".to_string()),
        line: 15,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);
    // RunScript (di=5) calls ProcessData at line 10
    method_calls.insert(5, vec![CallSite {
        method_name: "ProcessData".to_string(),
        receiver_type: Some("DataService".to_string()),
        line: 10,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string(), "txt".to_string()],
        files: vec![
            "C:\\src\\DataService.cs".to_string(),
            "C:\\src\\CsController.cs".to_string(),
            "C:\\src\\script.txt".to_string(),
        ],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls, ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        server_ext: "cs,txt".to_string(),
        ..Default::default()
    };

    // ── Case 1: ext="cs" → only .cs callers ──────────────────────────
    let result_cs = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["ProcessData"],
        "class": "DataService",
        "depth": 1,
        "ext": ["cs"]
    }));
    assert!(!result_cs.is_error, "xray_callers ext=cs should not error: {}", result_cs.content[0].text);
    let output_cs: Value = serde_json::from_str(&result_cs.content[0].text).unwrap();
    let tree_cs = output_cs["callTree"].as_array().unwrap();
    assert!(!tree_cs.is_empty(), "ext=cs should find at least one caller from .cs files");
    for node in tree_cs {
        let file = node["file"].as_str().unwrap();
        assert!(file.ends_with(".cs"),
            "ext=cs should only return .cs callers, got file: {}", file);
    }
    // Verify .txt caller is NOT present
    let has_txt = tree_cs.iter().any(|n| n["file"].as_str().unwrap().ends_with(".txt"));
    assert!(!has_txt, "ext=cs should NOT include .txt callers");

    // ── Case 2: ext="cs,txt" → callers from both extensions ─────────
    let result_both = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["ProcessData"],
        "class": "DataService",
        "depth": 1,
        "ext": ["cs,txt"]
    }));
    assert!(!result_both.is_error, "xray_callers ext=cs,txt should not error: {}", result_both.content[0].text);
    let output_both: Value = serde_json::from_str(&result_both.content[0].text).unwrap();
    let tree_both = output_both["callTree"].as_array().unwrap();

    let caller_files: Vec<&str> = tree_both.iter()
        .filter_map(|n| n["file"].as_str())
        .collect();
    let has_cs = caller_files.iter().any(|f| f.ends_with(".cs"));
    let has_txt_both = caller_files.iter().any(|f| f.ends_with(".txt"));
    assert!(has_cs, "ext=cs,txt should include .cs callers. Got: {:?}", caller_files);
    assert!(has_txt_both, "ext=cs,txt should include .txt callers. Got: {:?}", caller_files);
}

// ─── Overload dedup tests ────────────────────────────────────────────

#[test]
fn test_xray_callers_overloads_not_collapsed_up() {
    // Two overloads of Process (same class, different lines) both call Validate.
    // Both should appear as callers (direction=up) — they must NOT be collapsed.
    let mut content_idx = HashMap::new();
    content_idx.insert("validate".to_string(), vec![
        Posting { file_id: 0, lines: vec![10] },       // definition in Validator
        Posting { file_id: 1, lines: vec![25, 45] },    // calls in both Process overloads
    ]);
    content_idx.insert("validator".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![25, 45] },
    ]);
    content_idx.insert("processor".to_string(), vec![
        Posting { file_id: 1, lines: vec![1] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "C:\\src\\Validator.cs".to_string(),
            "C:\\src\\Processor.cs".to_string(),
        ],
        index: content_idx, total_tokens: 200,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50, 80],
        ..Default::default()
    };

    let definitions = vec![
        // file 0: Validator class with Validate method
        DefinitionEntry {
            file_id: 0, name: "Validator".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 30,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "Validate".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("Validator".to_string()), signature: Some("void Validate()".to_string()),
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // file 1: Processor class with two Process overloads
        DefinitionEntry {
            file_id: 1, name: "Processor".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 60,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "Process".to_string(),
            kind: DefinitionKind::Method, line_start: 20, line_end: 35,
            parent: Some("Processor".to_string()), signature: Some("void Process(int x)".to_string()),
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "Process".to_string(),
            kind: DefinitionKind::Method, line_start: 40, line_end: 55,
            parent: Some("Processor".to_string()), signature: Some("void Process(string s)".to_string()),
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\Validator.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\Processor.cs")), 1);

    // Process(int) at di=3 calls Validate at line 25; Process(string) at di=4 calls Validate at line 45
    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(3, vec![CallSite {
        method_name: "Validate".to_string(),
        receiver_type: Some("Validator".to_string()),
        line: 25,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);
    method_calls.insert(4, vec![CallSite {
        method_name: "Validate".to_string(),
        receiver_type: Some("Validator".to_string()),
        line: 45,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec!["C:\\src\\Validator.cs".to_string(), "C:\\src\\Processor.cs".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls,
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["Validate"],
        "class": "Validator",
        "depth": 1
    }));
    assert!(!result.is_error, "xray_callers should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();

    // Both Process overloads should appear as callers (not collapsed into one)
    let process_callers: Vec<&Value> = tree.iter()
        .filter(|n| n["method"].as_str() == Some("Process"))
        .collect();
    assert_eq!(process_callers.len(), 2,
        "Both Process overloads should appear as callers. Got {} Process callers: {}",
        process_callers.len(), serde_json::to_string_pretty(&tree).unwrap());

    // They should have different line numbers (line_start of each overload)
    let lines: Vec<u64> = process_callers.iter()
        .filter_map(|n| n["line"].as_u64())
        .collect();
    assert_eq!(lines.len(), 2, "Both callers should have line numbers");
    assert_ne!(lines[0], lines[1],
        "The two Process overloads should have different line numbers, got {:?}", lines);
}

#[test]
fn test_xray_callers_overloads_not_collapsed_down() {
    // A method (RunAll) calls two overloads of Execute in the same class.
    // Direction=down: both Execute overloads should appear as callees.
    let definitions = vec![
        // file 0: Orchestrator class with RunAll method
        DefinitionEntry {
            file_id: 0, name: "Orchestrator".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "RunAll".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 30,
            parent: Some("Orchestrator".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // file 1: Executor class with two Execute overloads
        DefinitionEntry {
            file_id: 1, name: "Executor".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 80,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "Execute".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 25,
            parent: Some("Executor".to_string()), signature: Some("void Execute(int id)".to_string()),
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "Execute".to_string(),
            kind: DefinitionKind::Method, line_start: 30, line_end: 45,
            parent: Some("Executor".to_string()), signature: Some("void Execute(string name)".to_string()),
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\Orchestrator.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\Executor.cs")), 1);

    // RunAll (di=1) calls both Execute overloads
    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(1, vec![
        CallSite {
            method_name: "Execute".to_string(),
            receiver_type: Some("Executor".to_string()),
            line: 15,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
        CallSite {
            method_name: "Execute".to_string(),
            receiver_type: Some("Executor".to_string()),
            line: 20,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec!["C:\\src\\Orchestrator.cs".to_string(), "C:\\src\\Executor.cs".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls,
        ..Default::default()
    };

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec!["C:\\src\\Orchestrator.cs".to_string(), "C:\\src\\Executor.cs".to_string()],
        index: HashMap::new(), total_tokens: 0,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50, 80],
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["RunAll"],
        "class": "Orchestrator",
        "direction": "down",
        "depth": 1
    }));
    assert!(!result.is_error, "xray_callers down should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();

    // Both Execute overloads should appear as callees (not collapsed into one)
    let execute_callees: Vec<&Value> = tree.iter()
        .filter(|n| n["method"].as_str() == Some("Execute"))
        .collect();
    assert_eq!(execute_callees.len(), 2,
        "Both Execute overloads should appear as callees. Got {} Execute callees: {}",
        execute_callees.len(), serde_json::to_string_pretty(&tree).unwrap());

    // They should have different line numbers (line_start of each overload)
    let lines: Vec<u64> = execute_callees.iter()
        .filter_map(|n| n["line"].as_u64())
        .collect();
    assert_eq!(lines.len(), 2, "Both callees should have line numbers");
    assert_ne!(lines[0], lines[1],
        "The two Execute overloads should have different line numbers, got {:?}", lines);
}

// ─── SAME_NAME_DIFFERENT_RECEIVER: interface resolution scoping ──────

#[test]
fn test_xray_callers_same_name_different_receiver_interface_resolution() {
    // Regression test: When two UNRELATED interfaces both define the same method
    // name (e.g. Execute()), searching for callers of ServiceA.Execute() should
    // NOT find callers that use IServiceB.Execute() — even though the interface
    // resolution block expands interface implementations.
    //
    // Setup:
    //   IServiceA (interface) has Execute()
    //   IServiceB (interface) has Execute()
    //   ServiceA (class, implements IServiceA) has Execute()
    //   ServiceB (class, implements IServiceB) has Execute()
    //   Consumer (class) has DoWork() which calls this._serviceB.Execute()
    //     where _serviceB has type IServiceB
    //
    // Expected:
    //   callers of ServiceA.Execute() → should NOT include Consumer.DoWork()
    //   callers of ServiceB.Execute() → SHOULD include Consumer.DoWork()

    let mut content_idx = HashMap::new();
    // "execute" token appears in all files
    content_idx.insert("execute".to_string(), vec![
        Posting { file_id: 0, lines: vec![10] },  // IServiceA.Execute definition
        Posting { file_id: 1, lines: vec![10] },  // IServiceB.Execute definition
        Posting { file_id: 2, lines: vec![10] },  // ServiceA.Execute definition
        Posting { file_id: 3, lines: vec![10] },  // ServiceB.Execute definition
        Posting { file_id: 4, lines: vec![20] },  // Consumer.DoWork calls Execute
    ]);
    // Class/interface name tokens for parent_file_ids pre-filter
    content_idx.insert("iservicea".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 2, lines: vec![1] },   // ServiceA implements IServiceA
    ]);
    content_idx.insert("iserviceb".to_string(), vec![
        Posting { file_id: 1, lines: vec![1] },
        Posting { file_id: 3, lines: vec![1] },   // ServiceB implements IServiceB
        Posting { file_id: 4, lines: vec![5, 20] }, // Consumer has _serviceB field of type IServiceB
    ]);
    content_idx.insert("servicea".to_string(), vec![
        Posting { file_id: 2, lines: vec![1] },
    ]);
    content_idx.insert("serviceb".to_string(), vec![
        Posting { file_id: 3, lines: vec![1] },
    ]);
    content_idx.insert("consumer".to_string(), vec![
        Posting { file_id: 4, lines: vec![1] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "C:\\src\\IServiceA.cs".to_string(),
            "C:\\src\\IServiceB.cs".to_string(),
            "C:\\src\\ServiceA.cs".to_string(),
            "C:\\src\\ServiceB.cs".to_string(),
            "C:\\src\\Consumer.cs".to_string(),
        ],
        index: content_idx, total_tokens: 500,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50, 50, 50, 50, 50],
        ..Default::default()
    };

    let definitions = vec![
        // 0: IServiceA interface
        DefinitionEntry {
            file_id: 0, name: "IServiceA".to_string(),
            kind: DefinitionKind::Interface, line_start: 1, line_end: 20,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 1: IServiceA.Execute method
        DefinitionEntry {
            file_id: 0, name: "Execute".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 12,
            parent: Some("IServiceA".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 2: IServiceB interface
        DefinitionEntry {
            file_id: 1, name: "IServiceB".to_string(),
            kind: DefinitionKind::Interface, line_start: 1, line_end: 20,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 3: IServiceB.Execute method
        DefinitionEntry {
            file_id: 1, name: "Execute".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 12,
            parent: Some("IServiceB".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 4: ServiceA class (implements IServiceA)
        DefinitionEntry {
            file_id: 2, name: "ServiceA".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 30,
            parent: None, signature: None, modifiers: vec![], attributes: vec![],
            base_types: vec!["IServiceA".to_string()],
        },
        // 5: ServiceA.Execute method
        DefinitionEntry {
            file_id: 2, name: "Execute".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("ServiceA".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 6: ServiceB class (implements IServiceB)
        DefinitionEntry {
            file_id: 3, name: "ServiceB".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 30,
            parent: None, signature: None, modifiers: vec![], attributes: vec![],
            base_types: vec!["IServiceB".to_string()],
        },
        // 7: ServiceB.Execute method
        DefinitionEntry {
            file_id: 3, name: "Execute".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("ServiceB".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 8: Consumer class
        DefinitionEntry {
            file_id: 4, name: "Consumer".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 40,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 9: Consumer.DoWork method
        DefinitionEntry {
            file_id: 4, name: "DoWork".to_string(),
            kind: DefinitionKind::Method, line_start: 15, line_end: 30,
            parent: Some("Consumer".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    let mut base_type_index: HashMap<String, Vec<u32>> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
        for bt in &def.base_types {
            base_type_index.entry(bt.to_lowercase()).or_default().push(idx);
        }
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\IServiceA.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\IServiceB.cs")), 1);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\ServiceA.cs")), 2);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\ServiceB.cs")), 3);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\src\\Consumer.cs")), 4);

    // Consumer.DoWork (di=9) calls Execute with receiver_type = IServiceB
    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(9, vec![CallSite {
        method_name: "Execute".to_string(),
        receiver_type: Some("IServiceB".to_string()),
        line: 20,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![
            "C:\\src\\IServiceA.cs".to_string(),
            "C:\\src\\IServiceB.cs".to_string(),
            "C:\\src\\ServiceA.cs".to_string(),
            "C:\\src\\ServiceB.cs".to_string(),
            "C:\\src\\Consumer.cs".to_string(),
        ],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index,
        file_index, path_to_id, method_calls,
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    // ── Test 1: callers of ServiceA.Execute() should NOT find Consumer.DoWork()
    let result_a = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["Execute"],
        "class": "ServiceA",
        "depth": 2
    }));
    assert!(!result_a.is_error, "xray_callers for ServiceA.Execute should not error: {}", result_a.content[0].text);
    let output_a: Value = serde_json::from_str(&result_a.content[0].text).unwrap();
    let tree_a = output_a["callTree"].as_array().unwrap();

    // Consumer.DoWork should NOT appear — it calls via IServiceB, not IServiceA
    let has_consumer_a = tree_a.iter().any(|n| {
        n["class"].as_str() == Some("Consumer") && n["method"].as_str() == Some("DoWork")
    });
    assert!(!has_consumer_a,
        "Callers of ServiceA.Execute() should NOT include Consumer.DoWork() (which calls via IServiceB). Got tree: {}",
        serde_json::to_string_pretty(&tree_a).unwrap());

    // ── Test 2: callers of ServiceB.Execute() SHOULD find Consumer.DoWork()
    let result_b = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["Execute"],
        "class": "ServiceB",
        "depth": 2
    }));
    assert!(!result_b.is_error, "xray_callers for ServiceB.Execute should not error: {}", result_b.content[0].text);
    let output_b: Value = serde_json::from_str(&result_b.content[0].text).unwrap();
    let tree_b = output_b["callTree"].as_array().unwrap();

    // Consumer.DoWork SHOULD appear — it calls via IServiceB which ServiceB implements
    let has_consumer_b = tree_b.iter().any(|n| {
        n["class"].as_str() == Some("Consumer") && n["method"].as_str() == Some("DoWork")
    });
    assert!(has_consumer_b,
        "Callers of ServiceB.Execute() SHOULD include Consumer.DoWork() (which calls via IServiceB). Got tree: {}",
        serde_json::to_string_pretty(&tree_b).unwrap());
}


// ─── includeBody tests (require real files on disk) ──────────────────

#[test]
fn test_xray_callers_include_body_default_false() {
    // Default (no includeBody) should NOT have body fields in nodes
    let ctx = make_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["ExecuteQueryAsync"],
        "depth": 1
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    for node in tree {
        assert!(node.get("body").is_none(),
            "Default (includeBody absent) should NOT include body. Got: {}",
            serde_json::to_string_pretty(node).unwrap());
        assert!(node.get("bodyStartLine").is_none(),
            "Default should NOT include bodyStartLine");
    }
}

#[test]
fn test_xray_callers_include_body_false_explicit() {
    // Explicit includeBody=false should NOT have body fields
    let ctx = make_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["ExecuteQueryAsync"],
        "depth": 1,
        "includeBody": false
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    for node in tree {
        assert!(node.get("body").is_none(),
            "includeBody=false should NOT include body");
    }
}

/// Helper: create a temp directory with real .cs files and set up indexes for includeBody tests.
/// Returns (HandlerContext, TempDir path).
fn make_callers_body_ctx() -> (HandlerContext, std::path::PathBuf) {
    let tmp = std::env::temp_dir().join(format!("xray_callers_body_{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("Failed to create temp dir for callers body test");

    // File 0: OrderService.cs — defines SubmitOrder method
    let file0 = tmp.join("OrderService.cs");
    std::fs::write(&file0, r#"namespace App {
    public class OrderService {
        private readonly IValidator _validator;

        public void SubmitOrder(string id) {
            var order = LoadOrder(id);
            _validator.Validate(order);
            SaveOrder(order);
        }

        private Order LoadOrder(string id) {
            return new Order(id);
        }
    }
}
"#).unwrap();

    // File 1: OrderController.cs — calls SubmitOrder
    let file1 = tmp.join("OrderController.cs");
    std::fs::write(&file1, r#"namespace App {
    public class OrderController {
        private readonly OrderService _orderService;

        public IActionResult ProcessOrder(string id) {
            try {
                _orderService.SubmitOrder(id);
                return Ok();
            } catch (Exception ex) {
                return BadRequest(ex.Message);
            }
        }
    }
}
"#).unwrap();

    let file0_str = file0.to_string_lossy().to_string();
    let file1_str = file1.to_string_lossy().to_string();

    let mut content_idx = HashMap::new();
    content_idx.insert("submitorder".to_string(), vec![
        Posting { file_id: 0, lines: vec![5] },
        Posting { file_id: 1, lines: vec![7] },
    ]);
    content_idx.insert("orderservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![2] },
        Posting { file_id: 1, lines: vec![3, 7] },
    ]);
    content_idx.insert("ordercontroller".to_string(), vec![
        Posting { file_id: 1, lines: vec![2] },
    ]);

    let content_index = ContentIndex {
        root: tmp.to_string_lossy().to_string(),
        files: vec![file0_str.clone(), file1_str.clone()],
        index: content_idx, total_tokens: 200,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![100, 100],
        ..Default::default()
    };

    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "OrderService".to_string(),
            kind: DefinitionKind::Class, line_start: 2, line_end: 14,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "SubmitOrder".to_string(),
            kind: DefinitionKind::Method, line_start: 5, line_end: 9,
            parent: Some("OrderService".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "OrderController".to_string(),
            kind: DefinitionKind::Class, line_start: 2, line_end: 14,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "ProcessOrder".to_string(),
            kind: DefinitionKind::Method, line_start: 5, line_end: 12,
            parent: Some("OrderController".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from(&file0_str)), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from(&file1_str)), 1);

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(3, vec![CallSite {
        method_name: "SubmitOrder".to_string(),
        receiver_type: Some("OrderService".to_string()),
        line: 7,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);

    let def_index = DefinitionIndex {
        root: tmp.to_string_lossy().to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![file0_str, file1_str],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls,
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(tmp.to_string_lossy().to_string()))),
        max_response_bytes: 0, // no truncation for tests
        ..Default::default()
    };

    (ctx, tmp)
}

fn cleanup_callers_body_ctx(tmp: &std::path::Path) {
    let _ = std::fs::remove_dir_all(tmp);
}

#[test]
fn test_xray_callers_include_body_up() {
    let (ctx, tmp) = make_callers_body_ctx();

    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["SubmitOrder"],
        "class": "OrderService",
        "depth": 1,
        "includeBody": true
    }));
    assert!(!result.is_error, "Error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty(), "Call tree should not be empty");

    let node = &tree[0];
    assert_eq!(node["method"].as_str(), Some("ProcessOrder"));
    assert_eq!(node["class"].as_str(), Some("OrderController"));

    // Should have body and bodyStartLine
    let body = node["body"].as_array().expect("includeBody=true should produce body array");
    assert!(!body.is_empty(), "body should not be empty");
    assert!(node["bodyStartLine"].as_u64().is_some(), "Should have bodyStartLine");

    // Body should contain the source code of ProcessOrder
    let body_text: String = body.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join("\n");
    assert!(body_text.contains("ProcessOrder"),
        "Body should contain method name. Got: {}", body_text);
    assert!(body_text.contains("SubmitOrder"),
        "Body should contain the call to SubmitOrder. Got: {}", body_text);

    cleanup_callers_body_ctx(&tmp);
}

#[test]
fn test_xray_callers_include_body_down() {
    let (ctx, tmp) = make_callers_body_ctx();

    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["ProcessOrder"],
        "class": "OrderController",
        "direction": "down",
        "depth": 1,
        "includeBody": true
    }));
    assert!(!result.is_error, "Error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty(), "Callee tree should not be empty");

    let node = &tree[0];
    assert_eq!(node["method"].as_str(), Some("SubmitOrder"));

    // Should have body
    let body = node["body"].as_array().expect("includeBody=true should produce body in direction=down");
    assert!(!body.is_empty(), "body should not be empty for callee");
    assert!(node["bodyStartLine"].as_u64().is_some(), "Should have bodyStartLine");

    cleanup_callers_body_ctx(&tmp);
}

#[test]
fn test_xray_callers_include_body_max_body_lines() {
    let (ctx, tmp) = make_callers_body_ctx();

    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["SubmitOrder"],
        "class": "OrderService",
        "depth": 1,
        "includeBody": true,
        "maxBodyLines": 2
    }));
    assert!(!result.is_error, "Error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty());

    let node = &tree[0];
    let body = node["body"].as_array().expect("Should have body");
    assert!(body.len() <= 2,
        "maxBodyLines=2 should cap body to at most 2 lines, got {}", body.len());
    // bodyTruncated should be set if original body was longer
    if body.len() == 2 {
        assert!(node.get("bodyTruncated").is_some(),
            "Body was capped, should have bodyTruncated marker");
    }

    cleanup_callers_body_ctx(&tmp);
}

#[test]
fn test_xray_callers_include_body_max_total_body_lines() {
    let (ctx, tmp) = make_callers_body_ctx();

    // Set maxTotalBodyLines=1 — after the first node's body, the budget should be exhausted
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["SubmitOrder"],
        "class": "OrderService",
        "depth": 1,
        "includeBody": true,
        "maxTotalBodyLines": 1
    }));
    assert!(!result.is_error, "Error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();

    // The caller node's body should be capped or have bodyOmitted
    if !tree.is_empty() {
        let node = &tree[0];
        // Either body exists and is small (≤1 line), or bodyOmitted is set
        if let Some(body) = node["body"].as_array() {
            assert!(body.len() <= 1,
                "maxTotalBodyLines=1 should limit total body lines to 1");
        }
        // If there was a second node, it should have bodyOmitted
    }

    cleanup_callers_body_ctx(&tmp);
}

#[test]
fn test_xray_callers_include_body_nonexistent_file() {
    // When file doesn't exist on disk, body should have bodyError
    let mut content_idx = HashMap::new();
    content_idx.insert("dowork".to_string(), vec![
        Posting { file_id: 0, lines: vec![10] },
        Posting { file_id: 1, lines: vec![15] },
    ]);
    content_idx.insert("worker".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![5, 15] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "C:\\nonexistent\\Worker.cs".to_string(),
            "C:\\nonexistent\\Caller.cs".to_string(),
        ],
        index: content_idx, total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50, 50],
        ..Default::default()
    };

    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "Worker".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 30,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "DoWork".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("Worker".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "Caller".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 30,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "CallDoWork".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("Caller".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\nonexistent\\Worker.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("C:\\nonexistent\\Caller.cs")), 1);

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(3, vec![CallSite {
        method_name: "DoWork".to_string(),
        receiver_type: Some("Worker".to_string()),
        line: 15,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec!["C:\\nonexistent\\Worker.cs".to_string(), "C:\\nonexistent\\Caller.cs".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls,
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        max_response_bytes: 0,
        ..Default::default()
    };

    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["DoWork"],
        "class": "Worker",
        "depth": 1,
        "includeBody": true
    }));
    assert!(!result.is_error, "includeBody with non-existent files should not error");
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();

    // Nodes should have bodyError instead of body (file doesn't exist)
    if !tree.is_empty() {
        let node = &tree[0];
        assert!(node.get("bodyError").is_some(),
            "Non-existent file should produce bodyError, got: {}",
            serde_json::to_string_pretty(node).unwrap());
    }
}

// ─── Response budget test ────────────────────────────────────────────

#[test]
fn test_include_body_response_budget_64kb() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let source = format!(r#"class Service {{
    public void Submit() {{ }}
    public void Process() {{
        Submit();
        // {}
        // END_OF_PROCESS
    }}
}}"#, "x".repeat(24 * 1024));
    let mut ctx = d20_callers_context(&root, "Service.cs", &source);
    ctx.max_response_bytes = 16 * 1024;

    // A single target avoids batch scaling; only the byte budget should apply.
    let mut args = json!({
        "method": ["Submit"], "class": "Service", "depth": 1,
        "maxBodyLines": 0, "maxTotalBodyLines": 0
    });
    let plain = dispatch_tool(&ctx, "xray_callers", &args);
    assert!(!plain.is_error, "{}", plain.content[0].text);
    let output: Value = serde_json::from_str(&plain.content[0].text).unwrap();
    assert_eq!(output["callTree"][0]["method"], "Process");
    assert!(output["callTree"][0].get("body").is_none());

    args["includeBody"] = json!(true);
    let result = dispatch_tool(&ctx, "xray_callers", &args);
    let text = &result.content[0].text;
    assert!(!result.is_error, "{text}");
    let bytes = text.len();
    assert!(bytes > 16 * 1024 && bytes < 64 * 1024, "response: {bytes} bytes");
    let output: Value = serde_json::from_str(text).unwrap();
    let caller = &output["callTree"][0];
    assert_eq!(caller["method"], "Process");
    let body = caller["body"].as_array().unwrap();
    assert!(body.iter().any(|line| line.as_str().unwrap().trim() == "// END_OF_PROCESS"));
}


#[test]
fn test_xray_callers_include_body_has_root_method() {
    // When includeBody=true, the response should include rootMethod with body of the searched method
    let (ctx, tmp) = make_callers_body_ctx();

    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["SubmitOrder"],
        "class": "OrderService",
        "depth": 1,
        "includeBody": true
    }));
    assert!(!result.is_error, "Error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    // rootMethod should be present
    let root = output.get("rootMethod").expect("includeBody=true should include rootMethod");
    assert_eq!(root["method"].as_str(), Some("SubmitOrder"));
    assert_eq!(root["class"].as_str(), Some("OrderService"));
    assert!(root["body"].as_array().is_some(), "rootMethod should have body");
    let body = root["body"].as_array().unwrap();
    assert!(!body.is_empty(), "rootMethod body should not be empty");
    let body_text: String = body.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join("\n");
    assert!(body_text.contains("SubmitOrder"),
        "rootMethod body should contain the method name. Got: {}", body_text);
    assert!(root["bodyStartLine"].as_u64().is_some(), "rootMethod should have bodyStartLine");

    // rootMethod should NOT appear when includeBody=false
    let result2 = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["SubmitOrder"],
        "class": "OrderService",
        "depth": 1
    }));
    let output2: Value = serde_json::from_str(&result2.content[0].text).unwrap();
    assert!(output2.get("rootMethod").is_none(),
        "rootMethod should NOT appear when includeBody is absent/false");

    cleanup_callers_body_ctx(&tmp);
}

#[test]
fn test_xray_callers_include_body_root_method_down() {
    // rootMethod should also work for direction=down
    let (ctx, tmp) = make_callers_body_ctx();

    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["ProcessOrder"],
        "class": "OrderController",
        "direction": "down",
        "depth": 1,
        "includeBody": true
    }));
    assert!(!result.is_error, "Error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();

    let root = output.get("rootMethod").expect("includeBody=true direction=down should include rootMethod");
    assert_eq!(root["method"].as_str(), Some("ProcessOrder"));
    assert_eq!(root["class"].as_str(), Some("OrderController"));
    assert!(root["body"].as_array().is_some(), "rootMethod should have body for direction=down");

    cleanup_callers_body_ctx(&tmp);
}

#[test]
fn test_xray_callers_root_method_body_line_range() {
    // bodyLineStart/bodyLineEnd should filter rootMethod body to the specified line range
    let (ctx, tmp) = make_callers_body_ctx();

    // First, get the full rootMethod body to know the line numbers
    let result_full = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["SubmitOrder"],
        "class": "OrderService",
        "depth": 1,
        "includeBody": true
    }));
    assert!(!result_full.is_error, "Error: {}", result_full.content[0].text);
    let output_full: Value = serde_json::from_str(&result_full.content[0].text).unwrap();
    let root_full = output_full.get("rootMethod").expect("Should have rootMethod");
    let full_start = root_full["bodyStartLine"].as_u64().unwrap();
    let full_body = root_full["body"].as_array().unwrap();
    let full_len = full_body.len();
    assert!(full_len >= 3, "SubmitOrder should have at least 3 body lines, got {}", full_len);

    // Now request only 2 lines from the middle of the body
    let target_start = full_start + 2; // skip first 2 lines
    let target_end = full_start + 3;   // take 2 lines
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["SubmitOrder"],
        "class": "OrderService",
        "depth": 1,
        "includeBody": true,
        "bodyLineStart": target_start,
        "bodyLineEnd": target_end
    }));
    assert!(!result.is_error, "Error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let root = output.get("rootMethod").expect("Should have rootMethod with bodyLineStart/End");
    let filtered_body = root["body"].as_array().unwrap();
    assert_eq!(filtered_body.len(), 2,
        "bodyLineStart/End should filter rootMethod to 2 lines, got {}", filtered_body.len());
    assert_eq!(root["bodyStartLine"].as_u64().unwrap(), target_start,
        "bodyStartLine should reflect the filtered range");

    cleanup_callers_body_ctx(&tmp);
}

const D20_CROSS_ARITY_FIELD_SOURCE: &str = r#"namespace Demo;
public sealed class Result {
    private readonly Result<int> typed;
    public void UseTyped() { typed.Describe(); }
    public void Describe() { NonGenericTarget(); }
    private void NonGenericTarget() { }
}
public sealed class Result<T> {
    private readonly Result plain;
    public void UsePlain() { plain.Describe(); }
    public void Describe() { GenericTarget(); }
    private void GenericTarget() { }
}
"#;

#[test]
fn test_d20_cross_arity_fields_keep_explicit_receiver_arity() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(
        &root,
        "D20CrossArityFields.cs",
        D20_CROSS_ARITY_FIELD_SOURCE,
    );

    for (root_method, expected, excluded, expected_receiver) in [
        (
            "UseTyped",
            "GenericTarget",
            "NonGenericTarget",
            "Result<System.Int32>",
        ),
        ("UsePlain", "NonGenericTarget", "GenericTarget", "Result"),
    ] {
        let result = dispatch_tool(
            &context,
            "xray_callers",
            &json!({
                "method": [root_method],
                "class": "Result",
                "direction": "down",
                "depth": 2
            }),
        );
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        fn tree_contains(nodes: &[Value], method_name: &str) -> bool {
            nodes.iter().any(|node| {
                (node["nodeKind"] == "callee" && node["method"] == method_name)
                    || node["callees"].as_array()
                        .is_some_and(|children| tree_contains(children, method_name))
            })
        }
        let tree = output["callTree"].as_array().unwrap();
        assert_eq!(output["resultStatus"]["complete"], true, "{}", output);
        assert!(tree.iter().any(|node| {
            node["method"] == "Describe" && node["receiverType"] == expected_receiver
        }), "{}", output);
        assert!(tree_contains(tree, expected), "{}", output);
        assert!(!tree_contains(tree, excluded), "{}", output);
    }
}

const D20_CONSTRUCTOR_COLLISION_SOURCE: &str = r#"namespace Demo;
public sealed class Caller {
    public object Create() { return new List<int>(); }
}
public sealed class List {
    public List() { SharedTarget(); }
    private void SharedTarget() { NonGenericTarget(); }
    private void NonGenericTarget() { }
}
[Description("generic list")]
// Keep the generic declaration after this line comment.
public sealed class List<T> {
    public List() {
        SharedTarget();
        this.SharedTarget();
    }
    private void SharedTarget() { GenericTarget(); }
    private void GenericTarget() { }
}
public static class TermFactory {
    public static object List<T>(params T[] items) { return items; }
}
"#;

#[test]
fn test_d20_object_creation_does_not_resolve_to_same_named_method() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(
        &root,
        "D20ConstructorCollision.cs",
        D20_CONSTRUCTOR_COLLISION_SOURCE,
    );

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["Create"],
            "class": "Caller",
            "direction": "down",
            "depth": 3
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let list_nodes: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .filter(|node| node["method"].as_str() == Some("List"))
        .collect();
    assert_eq!(list_nodes.len(), 1, "{}", output);
    assert_eq!(list_nodes[0]["class"].as_str(), Some("List"), "{}", output);

    fn tree_contains_callee(nodes: &[Value], method_name: &str) -> bool {
        nodes.iter().any(|node| {
            (node["nodeKind"] == "callee" && node["method"] == method_name)
                || node["callees"].as_array()
                    .is_some_and(|children| tree_contains_callee(children, method_name))
        })
    }
    let tree = output["callTree"].as_array().unwrap();
    assert_eq!(output["resultStatus"]["complete"], true, "{}", output);
    assert!(tree_contains_callee(tree, "SharedTarget"), "{}", output);
    assert!(tree_contains_callee(tree, "GenericTarget"), "{}", output);
    assert!(!tree_contains_callee(tree, "NonGenericTarget"), "{}", output);
}

const D20_PARTIAL_QUALIFIED_RECEIVER_SOURCE: &str = r#"namespace Demo.Contracts {
public interface IWorkflowManager {
    void Fetch();
}
public sealed class WorkflowManager : IWorkflowManager {
    public void Fetch() { Target(); }
    private void Target() { }
}
}
namespace Demo {
public sealed class WorkflowCaller {
    public void Run(Contracts.IWorkflowManager manager) { manager.Fetch(); }
}
}
"#;

#[test]
fn test_d20_partially_qualified_receiver_matches_full_owner() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let context = d20_callers_context(
        &root,
        "D20PartialQualifiedReceiver.cs",
        D20_PARTIAL_QUALIFIED_RECEIVER_SOURCE,
    );

    let result = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["Run"],
            "class": "WorkflowCaller",
            "direction": "down",
            "depth": 1,
            "resolveInterfaces": false
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert_eq!(output["resultStatus"]["complete"], true, "{}", output);
    assert!(tree.iter().any(|node| {
        node["class"] == "IWorkflowManager"
            && node["method"] == "Fetch"
            && node["nodeKind"] == "callee"
    }), "{}", output);
}
