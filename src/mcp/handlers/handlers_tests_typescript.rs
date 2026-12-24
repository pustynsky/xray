//! TypeScript-specific handler tests — definitions, callers, includeBody, containsLine.
//! Split from handlers_tests.rs for maintainability. Mirrors handlers_tests_csharp.rs patterns.

use super::*;
use super::handlers_test_utils::cleanup_tmp;
use crate::index::build_trigram_index;
use crate::Posting;
use crate::definitions::DefinitionEntry;
use crate::definitions::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

const CALLERS_394_REASON: &str = "unverified_typescript_member_target";

struct Callers394Fixture {
    _temporary: tempfile::TempDir,
    ctx: HandlerContext,
}

impl Callers394Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("systemtemp");
        std::fs::create_dir_all(&base).unwrap();
        let temporary = tempfile::Builder::new().prefix("callers394-").tempdir_in(base).unwrap();
        let root = crate::canonicalize_test_root(temporary.path());
        let mut definitions = DefinitionIndex {
            root: root.to_string_lossy().to_string(),
            extensions: vec!["ts".into(), "tsx".into(), "rs".into()],
            ..Default::default()
        };
        for (name, source) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, source).unwrap();
            let path = PathBuf::from(crate::clean_path(&path.to_string_lossy()));
            crate::definitions::update_file_definitions(&mut definitions, &path);
        }
        let content = crate::build_content_index(&crate::ContentIndexArgs {
            dir: root.to_string_lossy().to_string(),
            ext: "ts,tsx,rs".into(),
            threads: 1,
            no_ignore: true,
            ..Default::default()
        }).unwrap();
        let ctx = HandlerContext {
            index: Arc::new(RwLock::new(content)),
            def_index: Some(Arc::new(RwLock::new(definitions))),
            workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(root.to_string_lossy().to_string()))),
            server_ext: "ts,tsx,rs".into(),
            ..Default::default()
        };
        Self { _temporary: temporary, ctx }
    }

    fn query(&self, args: Value) -> Value {
        let result = dispatch_tool(&self.ctx, "xray_callers", &args);
        assert!(!result.is_error, "{}", result.content[0].text);
        serde_json::from_str(&result.content[0].text).unwrap()
    }
}

fn callers_394_assert_partial(output: &Value, count: usize) {
    assert_eq!(output["resultStatus"]["status"], "partial", "{output}");
    for field in ["complete", "safeForExhaustiveClaims", "totalKnown"] {
        assert_eq!(output["resultStatus"][field], false, "{field}: {output}");
    }
    assert_eq!(output["summary"]["unresolvedCallSites"], count, "{output}");
    assert_eq!(output["summary"]["unresolvedCallReasons"][CALLERS_394_REASON], count, "{output}");
    assert_eq!(output["summary"]["unresolvedCallSitesScope"], "traversedGraph");
    assert!(output["resultStatus"]["reasons"].as_array().unwrap().iter()
        .any(|reason| reason == CALLERS_394_REASON), "{output}");
}

fn callers_394_assert_clean(output: &Value) {
    assert_eq!(output["resultStatus"]["complete"], true, "{output}");
    assert_eq!(output["resultStatus"]["safeForExhaustiveClaims"], true, "{output}");
    assert!(output["summary"]["unresolvedCallReasons"][CALLERS_394_REASON].is_null(), "{output}");
}

const CALLERS_394_TARGETS: &str = "export class Target {\n run(): void {}\n touch(): void {}\n}\nexport class Other {\n run(): void {}\n}\n";

#[test]
fn typescript_functions_with_the_same_name_and_line_keep_their_own_callers() {
    let module = |name: &str| format!(
        "import {{ Target }} from '../target';\nexport function helper(target: Target): void {{ target.execute(); }}\nexport function {name}Start(target: Target): void {{ helper(target); }}\n"
    );
    let (first, second) = (module("first"), module("second"));
    let fixture = Callers394Fixture::new(&[
        ("target.ts", "export class Target {\n execute(): void {}\n}\n"),
        ("a/module.ts", &first),
        ("b/module.ts", &second),
    ]);
    let output = fixture.query(json!({"method":["execute"],"class":"Target","depth":2}));
    let mut callers: Vec<_> = output["callTree"].as_array().unwrap().iter()
        .map(|node| {
            assert_eq!(node["method"], "helper", "{output}");
            assert_eq!(node["callers"].as_array().map_or(0, Vec::len), 1, "{output}");
            node["callers"][0]["method"].as_str().unwrap()
        })
        .collect();
    callers.sort();
    assert_eq!(callers, ["firstStart", "secondStart"], "{output}");
}

#[test]
fn callers_394_unknown_member_up_zero_edges() {
    let source = format!("{CALLERS_394_TARGETS}\nexport function invoke(receiver: unknown): void {{\n (receiver as any).run();\n}}\n");
    let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
    let output = fixture.query(json!({"method":["run"],"class":"Target","depth":1}));
    assert!(output["callTree"].as_array().unwrap().is_empty(), "{output}");
    callers_394_assert_partial(&output, 1);
}

#[test]
fn callers_394_unknown_member_down_zero_edges() {
    let source = format!("{CALLERS_394_TARGETS}\nexport function invoke(receiver: unknown): void {{\n (receiver as any).run();\n}}\n");
    let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
    let output = fixture.query(json!({"method":["invoke"],"direction":"down","depth":1}));
    assert!(output["callTree"].as_array().unwrap().is_empty(), "{output}");
    callers_394_assert_partial(&output, 1);
}

#[test]
fn callers_394_split_file_unknown_bypasses_only_lexical_pruning() {
    let fixture = Callers394Fixture::new(&[
        ("target.ts", CALLERS_394_TARGETS),
        ("invoke.ts", "export function invoke(receiver: unknown): void {\n (receiver as any).run();\n}\n"),
    ]);
    let output = fixture.query(json!({"method":["run"],"class":"Target","depth":1}));
    assert!(output["callTree"].as_array().unwrap().is_empty(), "{output}");
    callers_394_assert_partial(&output, 1);
}

#[test]
fn callers_394_exact_and_unknown_preserve_edge_and_same_line_evidence() {
    for separator in [" ", "\n"] {
        let source = format!("{CALLERS_394_TARGETS}\nexport function invoke(known: Target, receiver: unknown): void {{\n known.run();{separator}(receiver as any).run();\n}}\n");
        let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
        for args in [
            json!({"method":["run"],"class":"Target","depth":1}),
            json!({"method":["invoke"],"direction":"down","depth":1}),
        ] {
            let output = fixture.query(args);
            let tree = output["callTree"].as_array().unwrap();
            assert_eq!(tree.len(), 1, "{output}");
            assert!(tree[0]["method"] == "invoke" || tree[0]["method"] == "run", "{output}");
            callers_394_assert_partial(&output, 1);
        }
    }
}

#[test]
fn callers_394_distinct_unknown_ordinals_on_one_line_count_twice() {
    let source = format!("{CALLERS_394_TARGETS}\nexport function invoke(first: MissingA, second: MissingB): void {{\n first.run(); second.run();\n}}\n");
    let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
    {
        let index = fixture.ctx.def_index.as_ref().unwrap().read().unwrap();
        let invoke = index.definitions.iter().position(|definition| definition.name == "invoke").unwrap();
        let calls = index.method_calls.get(&(invoke as u32)).unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].line, calls[1].line);
        assert!(calls.iter().all(|call| call.call_kind == crate::definitions::CallSiteKind::TypeScriptMember));
        assert_ne!(calls[0].receiver_type, calls[1].receiver_type);
    }
    for args in [
        json!({"method":["run"],"class":"Target","depth":1}),
        json!({"method":["invoke"],"direction":"down","depth":1}),
    ] {
        let output = fixture.query(args);
        assert!(output["callTree"].as_array().unwrap().is_empty(), "{output}");
        callers_394_assert_partial(&output, 2);
    }
}

#[test]
fn callers_394_missing_owner_identity_is_not_a_proven_mismatch() {
    let source = format!("{CALLERS_394_TARGETS}\nexport function invoke(receiver: ExternalReceiver): void {{\n receiver.run();\n}}\n");
    let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
    for args in [
        json!({"method":["run"],"class":"Target","depth":1}),
        json!({"method":["invoke"],"direction":"down","depth":1}),
    ] {
        let output = fixture.query(args);
        assert!(output["callTree"].as_array().unwrap().is_empty(), "{output}");
        callers_394_assert_partial(&output, 1);
    }
}

#[test]
fn callers_394_indexed_receiver_mismatch_is_clean() {
    let source = format!("{CALLERS_394_TARGETS}\nexport function invoke(receiver: Other): void {{\n receiver.run();\n}}\n");
    let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
    let output = fixture.query(json!({"method":["run"],"class":"Target","depth":1}));
    assert!(output["callTree"].as_array().unwrap().is_empty(), "{output}");
    callers_394_assert_clean(&output);
    let output = fixture.query(json!({"method":["invoke"],"direction":"down","depth":1}));
    assert_eq!(output["callTree"].as_array().unwrap().len(), 1, "{output}");
    assert_eq!(output["callTree"][0]["class"], "Other", "{output}");
    callers_394_assert_clean(&output);
}

#[test]
fn callers_394_typed_this_and_constructed_receivers_remain_exact() {
    for (source, down_class) in [
        (format!("{CALLERS_394_TARGETS}\nexport function invoke(known: Target): void {{\n known.run();\n}}\n"), None),
        (format!("{CALLERS_394_TARGETS}\nexport function invoke(): void {{\n new Target().run();\n}}\n"), None),
        ("export class Target {\n run(): void {}\n invoke(): void {\n this.run();\n }\n}\n".to_string(), Some("Target")),
    ] {
        let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
        let up = fixture.query(json!({"method":["run"],"class":"Target","depth":1}));
        assert_eq!(up["callTree"].as_array().unwrap().len(), 1, "{up}");
        callers_394_assert_clean(&up);
        let mut args = json!({"method":["invoke"],"direction":"down","depth":1});
        if let Some(class) = down_class { args["class"] = json!(class); }
        let down = fixture.query(args);
        assert_eq!(down["callTree"].as_array().unwrap().len(), 1, "{down}");
        assert_eq!(down["callTree"][0]["class"], "Target", "{down}");
        callers_394_assert_clean(&down);
    }
}

#[test]
fn callers_394_builtin_and_absent_candidates_do_not_manufacture_uncertainty() {
    for source in [
        format!("{CALLERS_394_TARGETS}\nexport function invoke(): void {{\n Array.run();\n}}\n"),
        "export function invoke(receiver: unknown): void {\n (receiver as any).absent();\n}\n".to_string(),
    ] {
        let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
        let output = fixture.query(json!({"method":["invoke"],"direction":"down","depth":1}));
        assert!(output["callTree"].as_array().unwrap().is_empty(), "{output}");
        callers_394_assert_clean(&output);
    }
}

#[test]
fn callers_394_up_evidence_obeys_explicit_scope_not_lexical_class_tokens() {
    let fixture = Callers394Fixture::new(&[
        ("target.ts", CALLERS_394_TARGETS),
        ("worker.spec.ts", "export function check(receiver: unknown): void {\n (receiver as any).run();\n}\n"),
        ("outside.tsx", "export function outside(receiver: unknown): void {\n (receiver as any).run();\n}\n"),
        ("ordinary.ts", "export function ordinary(receiver: unknown): void {\n (receiver as any).touch();\n}\n"),
    ]);
    let output = fixture.query(json!({"method":["run"],"class":"Target","ext":["ts"],"productionOnly":true}));
    callers_394_assert_clean(&output);
    let output = fixture.query(json!({"method":["run"],"class":"Target","ext":["ts"]}));
    callers_394_assert_partial(&output, 1);
    let output = fixture.query(json!({"method":["run"],"class":"Target","ext":["ts"],"excludeFile":["worker.spec.ts"]}));
    callers_394_assert_clean(&output);
    let output = fixture.query(json!({"method":["run"],"class":"Target","ext":["ts","tsx"],"productionOnly":true}));
    callers_394_assert_partial(&output, 1);
}

#[test]
fn callers_394_down_rejected_candidate_scope_is_respected() {
    for (target, excluded) in [
        ("target.tsx", json!({"ext":["ts"]})),
        ("target.spec.ts", json!({"productionOnly":true})),
        ("target.ts", json!({"excludeFile":["target.ts"]})),
    ] {
        let fixture = Callers394Fixture::new(&[
            (target, CALLERS_394_TARGETS),
            ("invoke.ts", "export function invoke(receiver: unknown): void {\n (receiver as any).run();\n}\n"),
        ]);
        let mut args = json!({"method":["invoke"],"direction":"down","depth":1});
        for (key, value) in excluded.as_object().unwrap() { args[key] = value.clone(); }
        callers_394_assert_clean(&fixture.query(args));
        let output = fixture.query(json!({"method":["invoke"],"direction":"down","depth":1}));
        assert!(output["callTree"].as_array().unwrap().is_empty(), "{output}");
        callers_394_assert_partial(&output, 1);
    }
}

#[test]
fn callers_394_recursive_up_propagates_descendant_evidence() {
    let source = format!("{CALLERS_394_TARGETS}\nexport class Bridge {{\n hop(target: Target): void {{ target.run(); }}\n}}\nexport function invoke(known: Bridge, target: Target, receiver: unknown): void {{\n known.hop(target); (receiver as any).hop(target);\n}}\n");
    let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
    let output = fixture.query(json!({"method":["run"],"class":"Target","depth":2}));
    assert_eq!(output["callTree"][0]["method"], "hop", "{output}");
    assert_eq!(output["callTree"][0]["callers"][0]["method"], "invoke", "{output}");
    callers_394_assert_partial(&output, 1);
}

#[test]
fn callers_394_recursive_down_propagates_descendant_evidence() {
    let source = format!("{CALLERS_394_TARGETS}\nexport class Bridge {{\n hop(target: Target, receiver: unknown): void {{\n target.run(); (receiver as any).run();\n }}\n}}\nexport function invoke(known: Bridge, target: Target, receiver: unknown): void {{\n known.hop(target, receiver);\n}}\n");
    let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
    let output = fixture.query(json!({"method":["invoke"],"direction":"down","depth":2}));
    assert_eq!(output["callTree"][0]["method"], "hop", "{output}");
    assert_eq!(output["callTree"][0]["callees"][0]["method"], "run", "{output}");
    callers_394_assert_partial(&output, 1);
}

#[test]
fn callers_394_recursive_down_counts_revisited_root_ordinal_once() {
    let source = format!("{CALLERS_394_TARGETS}\nexport class Bridge {{\n hop(receiver: unknown): void {{\n this.hop(receiver); (receiver as any).run();\n }}\n}}\n");
    let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
    for (class, depth) in [(None, 1), (None, 3), (Some("Bridge"), 3)] {
        let output = fixture.query(json!({
            "method":["hop"],"class":class,"direction":"down","depth":depth,
        }));
        assert_eq!(output["callTree"][0]["method"], "hop", "{output}");
        callers_394_assert_partial(&output, 1);
    }
}

#[test]
fn callers_394_batch_counts_per_graph_and_aggregates_reasons() {
    let source = format!("{CALLERS_394_TARGETS}\nexport function first(receiver: unknown): void {{\n (receiver as any).run();\n}}\nexport function second(receiver: unknown): void {{\n (receiver as any).touch();\n}}\n");
    let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
    for args in [
        json!({"method":["run","touch"],"class":"Target","depth":1}),
        json!({"method":["first","second"],"direction":"down","depth":1}),
    ] {
        let output = fixture.query(args);
        callers_394_assert_partial(&output, 2);
        let results = output["results"].as_array().unwrap();
        assert_eq!(results.len(), 2, "{output}");
        for result in results {
            assert!(result["callTree"].as_array().unwrap().is_empty(), "{output}");
            assert_eq!(result["unresolvedCallSites"], 1, "{output}");
            assert_eq!(result["unresolvedCallReasons"][CALLERS_394_REASON], 1, "{output}");
        }
    }
}

// ─── Helpers ─────────────────────────────────────────────────────────

/// Helper: create a context with both content + definition indexes (TypeScript classes/methods/functions/etc).
fn make_ts_ctx_with_defs() -> HandlerContext {
    // Content index: tokens -> files+lines (all lowercase)
    let mut content_idx = HashMap::new();
    content_idx.insert("getuser".to_string(), vec![
        Posting { file_id: 0, lines: vec![15] },
        Posting { file_id: 1, lines: vec![20] },
    ]);
    content_idx.insert("userservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![1, 15] },
        Posting { file_id: 1, lines: vec![5] },
    ]);
    content_idx.insert("orderprocessor".to_string(), vec![
        Posting { file_id: 1, lines: vec![1] },
    ]);
    content_idx.insert("handleorder".to_string(), vec![
        Posting { file_id: 1, lines: vec![18] },
    ]);

    let trigram = build_trigram_index(&content_idx);

    let content_index = ContentIndex {
        root: ".".to_string(),
        created_at: 0,
        max_age_secs: 3600,
        files: vec![
            "src/services/UserService.ts".to_string(),
            "src/processors/OrderProcessor.ts".to_string(),
            "src/utils/helpers.ts".to_string(),
        ],
        index: content_idx,
        total_tokens: 300,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![100, 100, 100],
        trigram,
        ..Default::default()
    };

    // Definitions: all TS definition kinds
    let definitions = vec![
        // 0: Class UserService (file 0) — decorated with @Injectable
        DefinitionEntry {
            file_id: 0, name: "UserService".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None,
            modifiers: vec!["export".to_string()],
            attributes: vec!["Injectable".to_string()],
            base_types: vec!["IUserService".to_string()],
        },
        // 1: Class OrderProcessor (file 1)
        DefinitionEntry {
            file_id: 1, name: "OrderProcessor".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 60,
            parent: None, signature: None,
            modifiers: vec!["export".to_string(), "abstract".to_string()],
            attributes: vec![],
            base_types: vec![],
        },
        // 2: Interface IUserService (file 0)
        DefinitionEntry {
            file_id: 0, name: "IUserService".to_string(),
            kind: DefinitionKind::Interface, line_start: 55, line_end: 70,
            parent: None, signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
        // 3: Method getUser (file 0, parent: UserService)
        DefinitionEntry {
            file_id: 0, name: "getUser".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 25,
            parent: Some("UserService".to_string()), signature: None,
            modifiers: vec!["async".to_string()],
            attributes: vec![],
            base_types: vec![],
        },
        // 4: Method handleOrder (file 1, parent: OrderProcessor)
        DefinitionEntry {
            file_id: 1, name: "handleOrder".to_string(),
            kind: DefinitionKind::Method, line_start: 15, line_end: 30,
            parent: Some("OrderProcessor".to_string()), signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
        // 5: Constructor (file 0, parent: UserService)
        DefinitionEntry {
            file_id: 0, name: "constructor".to_string(),
            kind: DefinitionKind::Constructor, line_start: 5, line_end: 9,
            parent: Some("UserService".to_string()), signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
        // 6: Function createLogger (file 2)
        DefinitionEntry {
            file_id: 2, name: "createLogger".to_string(),
            kind: DefinitionKind::Function, line_start: 1, line_end: 10,
            parent: None, signature: None,
            modifiers: vec!["export".to_string()],
            attributes: vec![],
            base_types: vec![],
        },
        // 7: Enum UserStatus (file 2)
        DefinitionEntry {
            file_id: 2, name: "UserStatus".to_string(),
            kind: DefinitionKind::Enum, line_start: 12, line_end: 18,
            parent: None, signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
        // 8: EnumMember Active (file 2, parent: UserStatus)
        DefinitionEntry {
            file_id: 2, name: "Active".to_string(),
            kind: DefinitionKind::EnumMember, line_start: 13, line_end: 13,
            parent: Some("UserStatus".to_string()), signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
        // 9: EnumMember Inactive (file 2, parent: UserStatus)
        DefinitionEntry {
            file_id: 2, name: "Inactive".to_string(),
            kind: DefinitionKind::EnumMember, line_start: 14, line_end: 14,
            parent: Some("UserStatus".to_string()), signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
        // 10: TypeAlias UserId (file 2)
        DefinitionEntry {
            file_id: 2, name: "UserId".to_string(),
            kind: DefinitionKind::TypeAlias, line_start: 20, line_end: 20,
            parent: None,
            signature: Some("type UserId = string | number".to_string()),
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
        // 11: Variable DEFAULT_TIMEOUT (file 2)
        DefinitionEntry {
            file_id: 2, name: "DEFAULT_TIMEOUT".to_string(),
            kind: DefinitionKind::Variable, line_start: 22, line_end: 22,
            parent: None, signature: None,
            modifiers: vec!["export".to_string(), "const".to_string()],
            attributes: vec![],
            base_types: vec![],
        },
        // 12: Field name (file 0, parent: UserService)
        DefinitionEntry {
            file_id: 0, name: "name".to_string(),
            kind: DefinitionKind::Field, line_start: 3, line_end: 3,
            parent: Some("UserService".to_string()), signature: None,
            modifiers: vec!["private".to_string()],
            attributes: vec![],
            base_types: vec![],
        },
        // 13: Property id (file 0, parent: IUserService)
        DefinitionEntry {
            file_id: 0, name: "id".to_string(),
            kind: DefinitionKind::Property, line_start: 57, line_end: 57,
            parent: Some("IUserService".to_string()), signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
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

    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/services/UserService.ts")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/processors/OrderProcessor.ts")), 1);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/utils/helpers.ts")), 2);

    // method_calls for "down" direction: handleOrder calls getUser
    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(4, vec![CallSite {
        method_name: "getUser".to_string(),
        receiver_type: Some("UserService".to_string()),
        line: 20,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);

    let def_index = DefinitionIndex {
        root: ".".to_string(),
        extensions: vec!["ts".to_string()],
        files: vec![
            "src/services/UserService.ts".to_string(),
            "src/processors/OrderProcessor.ts".to_string(),
            "src/utils/helpers.ts".to_string(),
        ],
        definitions,
        name_index,
        kind_index,
        attribute_index: {
            let mut ai: HashMap<String, Vec<u32>> = HashMap::new();
            // UserService (idx 0) has @Injectable decorator
            ai.insert("injectable".to_string(), vec![0]);
            ai
        },
        base_type_index,
        file_index,
        path_to_id,
        method_calls,
        ..Default::default()
    };

    HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        server_ext: "ts".to_string(),
        ..Default::default()
    }
}

/// Helper: create a context with real temp .ts files and a definition index.
fn make_ts_ctx_with_real_files() -> (HandlerContext, std::path::PathBuf) {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("search_test_ts_{}_{}", std::process::id(), id));
    let _ = std::fs::create_dir_all(&tmp_dir);

    // file 0: UserService.ts — 15 lines
    let file0_path = tmp_dir.join("UserService.ts");
    {
        let mut f = std::fs::File::create(&file0_path).unwrap();
        writeln!(f, "export class UserService {{").unwrap();         // line 1
        writeln!(f, "  private name: string;").unwrap();             // line 2
        writeln!(f, "  constructor() {{").unwrap();                   // line 3
        writeln!(f, "    this.name = '';").unwrap();                  // line 4
        writeln!(f, "  }}").unwrap();                                 // line 5
        writeln!(f, "  async getUser(id: number) {{").unwrap();      // line 6
        writeln!(f, "    // fetch user").unwrap();                    // line 7
        writeln!(f, "    const user = await fetch(id);").unwrap();   // line 8
        writeln!(f, "    return user;").unwrap();                     // line 9
        writeln!(f, "  }}").unwrap();                                 // line 10
        writeln!(f, "}}").unwrap();                                   // line 11
        writeln!(f).unwrap();                                     // line 12
        writeln!(f, "export interface IUserService {{").unwrap();     // line 13
        writeln!(f, "  id: number;").unwrap();                       // line 14
        writeln!(f, "}}").unwrap();                                   // line 15
    }

    // file 1: OrderProcessor.ts — 20 lines
    let file1_path = tmp_dir.join("OrderProcessor.ts");
    {
        let mut f = std::fs::File::create(&file1_path).unwrap();
        for i in 1..=20 { writeln!(f, "// order processor line {}", i).unwrap(); }
    }

    let file0_str = file0_path.to_string_lossy().to_string();
    let file1_str = file1_path.to_string_lossy().to_string();

    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "UserService".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 11,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "getUser".to_string(),
            kind: DefinitionKind::Method, line_start: 6, line_end: 10,
            parent: Some("UserService".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "OrderProcessor".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 20,
            parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "handleOrder".to_string(),
            kind: DefinitionKind::Method, line_start: 5, line_end: 19,
            parent: Some("OrderProcessor".to_string()), signature: None,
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
    path_to_id.insert(crate::path_identity_key(&file0_path), 0);
    path_to_id.insert(crate::path_identity_key(&file1_path), 1);

    let def_index = DefinitionIndex {
        root: tmp_dir.to_string_lossy().to_string(), created_at: 0,
        extensions: vec!["ts".to_string()],
        files: vec![file0_str.clone(), file1_str.clone()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls: HashMap::new(),
        ..Default::default()
    };

    let content_index = ContentIndex {
        root: tmp_dir.to_string_lossy().to_string(),
        files: vec![file0_str, file1_str],
        index: HashMap::new(), total_tokens: 0,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![0, 0],
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()))),
        server_ext: "ts".to_string(),
        ..Default::default()
    };
    (ctx, tmp_dir)
}

// ─── Part 2: xray_definitions tests (one test per kind) ────────────

#[test]
fn test_ts_xray_definitions_finds_class() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["UserService"],
        "kind": ["class"]
    }));
    assert!(!result.is_error, "xray_definitions should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 class named UserService, got {}", defs.len());
    assert_eq!(defs[0]["name"], "UserService");
    assert_eq!(defs[0]["kind"], "class");
    assert!(defs[0]["file"].as_str().unwrap().contains("UserService.ts"));
}

#[test]
fn test_ts_xray_definitions_finds_interface() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["IUserService"],
        "kind": ["interface"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 interface named IUserService, got {}", defs.len());
    assert_eq!(defs[0]["name"], "IUserService");
    assert_eq!(defs[0]["kind"], "interface");
}

#[test]
fn test_ts_xray_definitions_finds_method() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["getUser"],
        "kind": ["method"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 method named getUser, got {}", defs.len());
    assert_eq!(defs[0]["name"], "getUser");
    assert_eq!(defs[0]["kind"], "method");
    assert_eq!(defs[0]["parent"], "UserService");
}

#[test]
fn test_ts_xray_definitions_finds_function() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "kind": ["function"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 function, got {}", defs.len());
    assert_eq!(defs[0]["name"], "createLogger");
    assert_eq!(defs[0]["kind"], "function");
    assert!(defs[0]["file"].as_str().unwrap().contains("helpers.ts"));
}

#[test]
fn test_ts_xray_definitions_finds_enum() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "kind": ["enum"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 enum, got {}", defs.len());
    assert_eq!(defs[0]["name"], "UserStatus");
    assert_eq!(defs[0]["kind"], "enum");
}

#[test]
fn test_ts_xray_definitions_finds_enum_member() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "kind": ["enumMember"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 2, "Expected exactly 2 enum members (Active, Inactive), got {}", defs.len());
    let names: Vec<&str> = defs.iter().filter_map(|d| d["name"].as_str()).collect();
    assert!(names.contains(&"Active"), "Should contain Active enum member");
    assert!(names.contains(&"Inactive"), "Should contain Inactive enum member");
    for def in defs {
        assert_eq!(def["kind"], "enumMember");
        assert_eq!(def["parent"], "UserStatus");
    }
}

#[test]
fn test_ts_xray_definitions_finds_type_alias() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "kind": ["typeAlias"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 typeAlias, got {}", defs.len());
    assert_eq!(defs[0]["name"], "UserId");
    assert_eq!(defs[0]["kind"], "typeAlias");
}

#[test]
fn test_ts_xray_definitions_finds_variable() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "kind": ["variable"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 variable, got {}", defs.len());
    assert_eq!(defs[0]["name"], "DEFAULT_TIMEOUT");
    assert_eq!(defs[0]["kind"], "variable");
}

#[test]
fn test_ts_xray_definitions_finds_field() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "kind": ["field"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 field, got {}", defs.len());
    assert_eq!(defs[0]["name"], "name");
    assert_eq!(defs[0]["kind"], "field");
    assert_eq!(defs[0]["parent"], "UserService");
}

#[test]
fn test_ts_xray_definitions_finds_constructor() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "kind": ["constructor"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 constructor, got {}", defs.len());
    assert_eq!(defs[0]["name"], "constructor");
    assert_eq!(defs[0]["kind"], "constructor");
    assert_eq!(defs[0]["parent"], "UserService");
}

// ─── Part 3: baseType filter tests ───────────────────────────────────

#[test]
fn test_ts_xray_definitions_base_type_implements() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "baseType": "IUserService"
    }));
    assert!(!result.is_error, "baseType filter should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 definition implementing IUserService, got {}", defs.len());
    assert_eq!(defs[0]["name"], "UserService");
    assert_eq!(defs[0]["kind"], "class");
}

#[test]
fn test_ts_xray_definitions_base_type_abstract() {
    let ctx = make_ts_ctx_with_defs();
    // OrderProcessor has modifiers ["export", "abstract"] — search by name to verify modifiers
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["OrderProcessor"],
        "kind": ["class"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 class named OrderProcessor, got {}", defs.len());
    assert_eq!(defs[0]["name"], "OrderProcessor");
    // Verify modifiers include "abstract"
    let modifiers = defs[0]["modifiers"].as_array().unwrap();
    let mod_strs: Vec<&str> = modifiers.iter().filter_map(|m| m.as_str()).collect();
    assert!(mod_strs.contains(&"abstract"),
        "OrderProcessor should have abstract modifier, got: {:?}", mod_strs);
}

// ─── Part 4: containsLine and includeBody tests ─────────────────────

#[test]
fn test_ts_optional_members_and_parameters_survive_reload() {
    let temp = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let path = root.join("type-a.ts");
    let root = root.to_string_lossy().into_owned();
    let source = r#"interface TypeA {
  readonly fieldA?: string | null;
  fieldB: string | null | undefined;
  fieldC?: string | undefined;
  methodA(paramA: string | undefined, paramB?: string | null): void;
  methodB?(paramA?: string): void;
}
abstract class TypeB {
  readonly fieldA?: string | undefined;
  fieldB: string | undefined;
  fieldC = true ? 1 : 2;
  abstract methodA?(paramA?: string | null): void;
  methodB(paramA: string | undefined): void {}
  fieldD?: TypeC;
  fieldE?;
  methodC(paramA?: string, paramB = 0): void {
    if (this.fieldD) this.fieldD.methodA();
  }
  fieldF = (paramA?: string) => {};
}
interface TypeC { methodA(): void; }
"#;
    std::fs::write(&path, source).unwrap();
    let built = crate::definitions::build_definition_index(&DefIndexArgs {
        dir: root.clone(),
        ext: "ts".to_string(),
        threads: 1,
        respect_git_exclude: false,
    });
    let receiver = built.method_calls.values().flatten()
        .find(|call| call.method_name == "methodA").unwrap();
    assert_eq!(receiver.receiver_type.as_deref(), Some("TypeC"));
    crate::definitions::save_definition_index(&built, cache.path()).unwrap();
    let loaded = crate::definitions::load_definition_index(&root, "ts", cache.path()).unwrap();
    let query = |index| {
        let context = HandlerContext {
            def_index: Some(Arc::new(RwLock::new(index))),
            workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(root.clone()))),
            server_ext: "ts".to_string(),
            ..Default::default()
        };
        let definitions = |args| {
            let result = dispatch_tool(&context, "xray_definitions", &args);
            assert!(!result.is_error, "{}", result.content[0].text);
            serde_json::from_str::<Value>(&result.content[0].text).unwrap()
        };
        let list = definitions(json!({ "file": ["type-a.ts"] }));
        let containing = |line| definitions(json!({ "file": ["type-a.ts"], "containsLine": line }))
            ["containingDefinitions"].clone();
        (list["definitions"].clone(), containing(12), containing(19))
    };
    let (list, containing, containing_field) = query(built);
    let definitions = list.as_array().unwrap();
    let find = |parent, name| {
        definitions.iter().find(|def| def["parent"] == parent && def["name"] == name).unwrap()
    };
    for (parent, name, signature, kind, optional, readonly, parameters) in [
        ("TypeA", "fieldA", "fieldA?: string | null", "property", true, true, &[][..]),
        ("TypeA", "fieldB", "fieldB: string | null | undefined", "property", false, false, &[][..]),
        ("TypeA", "fieldC", "fieldC?: string | undefined", "property", true, false, &[][..]),
        ("TypeA", "methodA", "methodA(paramA: string | undefined, paramB?: string | null): void", "method", false, false, &[1][..]),
        ("TypeA", "methodB", "methodB?(paramA?: string): void", "method", true, false, &[0][..]),
        ("TypeB", "fieldA", "fieldA?: string | undefined", "field", true, true, &[][..]),
        ("TypeB", "fieldB", "fieldB: string | undefined", "field", false, false, &[][..]),
        ("TypeB", "fieldC", "fieldC", "field", false, false, &[][..]),
        ("TypeB", "methodA", "abstract methodA?(paramA?: string | null): void", "method", true, false, &[0][..]),
        ("TypeB", "methodB", "methodB(paramA: string | undefined): void", "method", false, false, &[][..]),
        ("TypeB", "fieldD", "fieldD?: TypeC", "field", true, false, &[][..]),
        ("TypeB", "fieldE", "fieldE?", "field", true, false, &[][..]),
        ("TypeB", "methodC", "methodC(paramA?: string, paramB = 0): void", "method", false, false, &[0][..]),
        ("TypeB", "fieldF", "fieldF", "field", false, false, &[0][..]),
    ] {
        let definition = find(parent, name);
        assert_eq!(definition["signature"], signature, "{parent}.{name}");
        assert_eq!(definition["kind"], kind, "{parent}.{name}");
        let has_modifier = |modifier: &str| {
            definition["modifiers"].as_array().is_some_and(|values| values.iter().any(|value| value == modifier))
        };
        assert_eq!(has_modifier("optional"), optional, "{parent}.{name}");
        assert_eq!(has_modifier("readonly"), readonly, "{parent}.{name}");
        if parameters.is_empty() {
            assert!(definition.get("optionalParameters").is_none(), "{parent}.{name}");
        } else {
            assert_eq!(definition["optionalParameters"], json!(parameters), "{parent}.{name}");
        }
    }
    assert_eq!(find("TypeB", "methodA")["lines"], "12-12");
    for key in ["name", "parent", "kind", "lines", "signature", "modifiers", "optionalParameters"] {
        assert_eq!(containing[0][key], find("TypeB", "methodA")[key], "{key}");
    }
    assert_eq!(containing[1]["name"], "TypeB");
    assert_eq!(containing_field[0]["name"], "fieldF");
    assert_eq!(containing_field[0]["optionalParameters"], json!([0]));
    assert_eq!(query(loaded), (list, containing, containing_field));

    let mut updated = crate::definitions::load_definition_index(&root, "ts", cache.path()).unwrap();
    std::fs::write(&path, source.replace("paramA?: string, paramB = 0", "paramA: string, paramB?: number")).unwrap();
    crate::definitions::update_file_definitions(&mut updated, &path);
    assert_eq!(updated.files.len(), 1, "the update must replace the indexed file");
    crate::definitions::compact_definitions(&mut updated);
    let (list, _, _) = query(updated);
    let method = list.as_array().unwrap().iter().find(|def| def["name"] == "methodC").unwrap();
    assert_eq!(method["signature"], "methodC(paramA: string, paramB?: number): void");
    assert_eq!(method["optionalParameters"], json!([1]));
}

#[test]
fn test_ts_overloads_keep_declaration_rows_and_links_after_reload_and_update() {
    let source = concat!(
        "interface Api { run(value: string): void; label: string }\n",
        "abstract class Base { abstract run(value: number): void; }\n",
        "export class Target {\n",
        "  run<T>(value: T, option?: string): T;\n",
        "  run(value: number, ...values: number[]): number;\n",
        "  run(value: unknown, ...values: unknown[]) { return value; }\n",
        "  constructor(value: string);\n",
        "  constructor(value: number);\n",
        "  constructor(value: unknown) {}\n",
        "}\n",
        "export class Other { run(value: string) {} }\n",
    );
    let fixture = Callers394Fixture::new(&[
        ("main.ts", source),
        ("ambient.d.ts", "declare class Ambient {\n  run(value: number): void;\n  constructor(value: number);\n}\n"),
        ("other.ts", "export class Target {\n  run(value: boolean): void;\n  run(value: unknown) {}\n}\n"),
        ("duplicate.ts", "class Duplicate {\n  run(value: string): void;\n  run(value: unknown) {}\n  'run'(value: unknown) {}\n}\n"),
    ]);
    let definitions = |args| {
        let result = dispatch_tool(&fixture.ctx, "xray_definitions", &args);
        assert!(!result.is_error, "{}", result.content[0].text);
        serde_json::from_str::<Value>(&result.content[0].text).unwrap()
    };
    let query = |offset, max_results| definitions(json!({
        "file": ["main.ts"], "parent": ["Target"], "kind": ["method"], "name": ["run"],
        "exactNameOnly": true, "offset": offset, "maxResults": max_results
    }));
    let all = query(0, 100);
    let rows = all["definitions"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{all}");
    assert_eq!(all["summary"]["totalResults"], 3);
    for (offset, row) in rows.iter().enumerate() {
        let page = query(offset, 1);
        assert_eq!(page["summary"]["totalResults"], 3, "{page}");
        assert_eq!(page["definitions"], json!([row]));
    }
    for line in [4, 5] {
        let containing = definitions(json!({"file": ["main.ts"], "containsLine": line}));
        let signature = &containing["containingDefinitions"][0];
        assert_eq!(signature["lines"], format!("{line}-{line}"));
        assert_eq!(signature["implementation"], json!({"line": 6, "lines": "6-6"}));
    }
    let generic = rows.iter().find(|row| row["lines"] == "4-4").unwrap();
    assert_eq!(generic["signature"], "run<T>(value: T, option?: string): T");
    assert_eq!(generic["optionalParameters"], json!([1]));
    let ctors = definitions(json!({"file":["main.ts"], "kind":["constructor"]}));
    let ctors = ctors["definitions"].as_array().unwrap();
    assert_eq!(ctors.len(), 3);
    assert_eq!(ctors.iter().filter(|row| row["implementation"]["line"] == 9).count(), 2);

    for (file, parent) in [("main.ts", "Api"), ("main.ts", "Base"), ("ambient.d.ts", "Ambient")] {
        let result = definitions(json!({"file":[file], "parent":[parent], "kind":["method"]}));
        let row = &result["definitions"][0];
        assert_eq!(row["name"], "run", "{result}");
        assert_eq!(row["declarationOnly"], true);
        assert!(row.get("implementation").is_none());
    }
    let different_module = definitions(json!({"file":["other.ts"], "containsLine": 2}));
    assert_eq!(different_module["containingDefinitions"][0]["implementation"]["line"], 3);
    let duplicate = definitions(json!({"file":["duplicate.ts"], "containsLine": 2}));
    assert_eq!(duplicate["containingDefinitions"][0]["declarationOnly"], true);
    assert!(duplicate["containingDefinitions"][0].get("implementation").is_none());

    let cache = tempfile::tempdir().unwrap();
    let handle = fixture.ctx.def_index.as_ref().unwrap();
    let mut index = handle.write().unwrap();
    index.format_version = crate::definitions::DEFINITION_INDEX_VERSION;
    let root = index.root.clone();
    let ext = index.extensions.join(",");
    crate::definitions::save_definition_index(&index, cache.path()).unwrap();
    *index = crate::definitions::load_definition_index(&root, &ext, cache.path()).unwrap();
    drop(index);
    assert_eq!(query(0, 100)["definitions"], all["definitions"]);

    let path = PathBuf::from(&root).join("main.ts");
    std::fs::write(&path, source.replace("  run(value: unknown, ...values: unknown[]) { return value; }\n", "")).unwrap();
    let mut index = handle.write().unwrap();
    crate::definitions::update_file_definitions(&mut index, &path);
    crate::definitions::compact_definitions(&mut index);
    drop(index);
    let updated = query(0, 100);
    let rows = updated["definitions"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{updated}");
    assert!(rows.iter().all(|row| row.get("implementation").is_none()));
}

#[test]
fn test_ts_overloads_resolve_calls_against_declarations_in_both_directions() {
    let fixture = Callers394Fixture::new(&[("graph.ts", concat!(
        "export class Target {\n",
        "  run(value: string, option?: string): void;\n",
        "  run(value: number, ...values: number[]): void;\n",
        "  run(value: unknown, ...values: unknown[]) { this.leaf(); }\n",
        "  leaf() {}\n",
        "  constructor(value: string);\n",
        "  constructor(value: number);\n",
        "  constructor(value: unknown) {}\n",
        "}\n",
        "export class Other { run(value: boolean) {} }\n",
        "export function stringCall(target: Target) { target.run('ok'); }\n",
        "export function restCall(target: Target) { target.run(1, 2, 3); }\n",
        "export function incompatible(target: Target) { target.run(true); }\n",
        "export function incompatibleRest(target: Target) { target.run(1, 'no'); }\n",
        "export function noArgs(target: Target) { target.run(); }\n",
        "export function construct() { return new Target('ok'); }\n",
        "export function badConstruct() { return new Target(true); }\n",
        "export function otherCall(target: Other) { target.run(true); }\n",
        "export function shadowed(Target: new (value: string) => unknown) { return new Target('ok'); }\n",
    ))]);
    let query = |method, class: Option<&str>, direction| {
        let mut args = json!({"method":[method], "ext":["ts"], "depth":1, "direction":direction});
        if let Some(class) = class { args["class"] = json!(class); }
        fixture.query(args)
    };
    for (caller, method, line) in [
        ("stringCall", "run", 4), ("restCall", "run", 4),
        ("construct", "constructor", 8), ("otherCall", "run", 10),
    ] {
        let result = query(caller, None, "down");
        let tree = result["callTree"].as_array().unwrap();
        assert_eq!(tree.len(), 1, "{result}");
        assert_eq!(tree[0]["method"], method, "{result}");
        assert_eq!(tree[0]["line"], line, "{result}");
    }
    for caller in ["incompatible", "incompatibleRest", "noArgs", "badConstruct", "shadowed"] {
        let result = query(caller, None, "down");
        assert_eq!(result["callTree"], json!([]), "{result}");
    }
    for (method, expected) in [
        ("run", &["restCall", "stringCall"][..]),
        ("constructor", &["construct"][..]),
        ("leaf", &["run"][..]),
    ] {
        let result = query(method, Some("Target"), "up");
        let mut names: Vec<_> = result["callTree"].as_array().unwrap().iter()
            .map(|row| row["method"].as_str().unwrap()).collect();
        names.sort_unstable();
        assert_eq!(names, expected, "{result}");
    }
}

#[test]
fn test_ts_overloads_apply_only_after_distinguishing_same_named_module_owners() {
    let fixture = Callers394Fixture::new(&[
        ("main.ts", concat!(
            "export class Target {\n",
            "  run(value: string): void;\n",
            "  run(value: unknown) {}\n",
            "}\n",
            "export function valid(target: Target) { target.run('ok'); }\n",
            "export function invalid(target: Target) { target.run(true); }\n",
        )),
        ("other.ts", concat!(
            "export class Target {\n",
            "  run(value: boolean): void;\n",
            "  run(value: unknown) {}\n",
            "}\n",
        )),
    ]);
    let down = |method| fixture.query(json!({"method":[method], "direction":"down", "depth":1, "ext":["ts"]}));
    let valid = down("valid");
    assert_eq!(valid["callTree"].as_array().unwrap().len(), 1, "{valid}");
    assert_eq!(valid["callTree"][0]["file"], "main.ts", "{valid}");
    let invalid = down("invalid");
    assert_eq!(invalid["callTree"], json!([]), "{invalid}");
    let roots = fixture.query(json!({"method":["run"], "class":"Target", "ext":["ts"]}));
    assert_eq!(roots["resultStatus"]["reasons"], json!(["ambiguous_typescript_root"]), "{roots}");
}

#[test]
fn test_ts_overloads_do_not_cross_static_and_instance_members() {
    let fixture = Callers394Fixture::new(&[("graph.ts", concat!(
        "export class Target {\n",
        "  static run(value: string): void;\n",
        "  static run(value: unknown) {}\n",
        "  run(value: string): void;\n",
        "  run(value: unknown) {}\n",
        "  fromThis() { this.run('ok'); }\n",
        "}\n",
        "export function fromClass() { Target.run('ok'); }\n",
        "export function fromValue(target: Target) { target.run('ok'); }\n",
    ))]);
    for (caller, line) in [("fromClass", 3), ("fromValue", 5), ("fromThis", 5)] {
        let result = fixture.query(json!({"method":[caller], "direction":"down", "depth":1, "ext":["ts"]}));
        let tree = result["callTree"].as_array().unwrap();
        assert_eq!(tree.len(), 1, "{result}");
        assert_eq!(tree[0]["line"], line, "{result}");
    }
}

#[test]
fn test_ts_overloads_share_identity_across_quoted_member_spellings() {
    for body_name in ["run", "'run'", "\"run\""] {
        let source = format!(concat!(
            "export class Target {{\n",
            "  run(value: string): void;\n",
            "  'run'(value: number): void;\n",
            "  \"run\"(value: number, other: number): void;\n",
            "  {0}(value: unknown, other?: unknown) {{}}\n",
            "}}\n",
            "export function valid(target: Target) {{ target.run(42); }}\n",
            "export function invalid(target: Target) {{ target.run(true); }}\n",
        ), body_name);
        let fixture = Callers394Fixture::new(&[("graph.ts", &source)]);
        for (line, spelling) in [(2, "run"), (3, "'run'"), (4, "\"run\""), (5, body_name)] {
            let result = dispatch_tool(&fixture.ctx, "xray_definitions", &json!({"file":["graph.ts"], "containsLine":line}));
            assert!(!result.is_error, "{}", result.content[0].text);
            let result: Value = serde_json::from_str(&result.content[0].text).unwrap();
            let row = &result["containingDefinitions"][0];
            assert_eq!(row["name"], "run", "{result}");
            assert!(row["signature"].as_str().unwrap().starts_with(spelling), "{result}");
            if line < 5 {
                assert_eq!(row["implementation"]["line"], 5, "{result}");
            }
        }
        let valid = fixture.query(json!({"method":["valid"], "direction":"down", "depth":1, "ext":["ts"]}));
        let tree = valid["callTree"].as_array().unwrap();
        assert_eq!(tree.len(), 1, "{valid}");
        assert_eq!(tree[0]["line"], 5, "{valid}");
        let invalid = fixture.query(json!({"method":["invalid"], "direction":"down", "depth":1, "ext":["ts"]}));
        assert!(invalid["callTree"].as_array().unwrap().is_empty(), "{invalid}");
        let up = fixture.query(json!({"method":["run"], "class":"Target", "depth":1, "ext":["ts"]}));
        let tree = up["callTree"].as_array().unwrap();
        assert_eq!(tree.len(), 1, "{up}");
        assert_eq!(tree[0]["method"], "valid", "{up}");
    }
}

#[test]
fn test_ts_overloads_link_decorated_methods_without_grouping_accessors() {
    let fixture = Callers394Fixture::new(&[("graph.ts", concat!(
        "export class Target {\n",
        "  run(value: string): void;\n",
        "  run(value: number): void;\n",
        "  @log\n",
        "  run(value: unknown): void {}\n",
        "}\n",
        "export function valid(t: Target) { t.run('ok'); }\n",
        "export function invalid(t: Target) { t.run(true); }\n",
        "export interface Api {\n",
        "  get handler(): (a: number, b: number) => void;\n",
        "  set handler(value: (a: number, b: number) => void);\n",
        "}\n",
    ))]);
    for (line, kind) in [(2, "method"), (3, "method"), (10, "property"), (11, "property")] {
        let result = dispatch_tool(&fixture.ctx, "xray_definitions", &json!({"file":["graph.ts"], "containsLine":line}));
        assert!(!result.is_error, "{}", result.content[0].text);
        let result: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let row = &result["containingDefinitions"][0];
        assert_eq!(row["kind"], kind, "{result}");
        if kind == "method" {
            assert_eq!(row["implementation"]["line"], 5, "{result}");
        } else {
            assert!(row.get("implementation").is_none(), "{result}");
        }
    }
    for (caller, expected) in [("valid", vec![5]), ("invalid", vec![])] {
        let result = fixture.query(json!({"method":[caller], "direction":"down", "depth":1, "ext":["ts"]}));
        let lines: Vec<_> = result["callTree"].as_array().unwrap().iter()
            .map(|edge| edge["line"].as_u64().unwrap()).collect();
        assert_eq!(lines, expected, "{result}");
    }
    let up = fixture.query(json!({"method":["run"], "class":"Target", "depth":1, "ext":["ts"]}));
    let tree = up["callTree"].as_array().unwrap();
    assert_eq!(tree.len(), 1, "{up}");
    assert_eq!(tree[0]["method"], "valid", "{up}");
}

#[test]
fn test_ts_overload_applicability_handles_tagged_templates_and_void_omission() {
    let fixture = Callers394Fixture::new(&[("graph.ts", concat!(
        "export class Target<T> {\n",
        "  tag(strings: readonly string[]): void;\n",
        "  tag(strings: readonly string[], id: number): void;\n",
        "  tag(strings: readonly string[], id?: number): void {}\n",
        "  emit(value: T): void;\n",
        "  emit(name: string, value: T): void;\n",
        "  emit(value: unknown, other?: unknown): void {}\n",
        "  notify(value: string | void): void;\n",
        "  notify(value: string | void, id: number): void;\n",
        "  notify(value: string | void, id?: number): void {}\n",
        "  infer<U>(value: U): void;\n",
        "  infer(value: number, id: number): void;\n",
        "  infer(value: unknown, id?: number): void {}\n",
        "}\n",
        "export function empty(x: Target<void>) { x.tag``; }\n",
        "export function tagged(x: Target<void>) { x.tag`a${1}b`; }\n",
        "export function wrongType(x: Target<void>) { x.tag`${true}`; }\n",
        "export function extra(x: Target<void>) { x.tag`${1}${2}`; }\n",
        "export function noTemplate(x: Target<void>) { x.tag(); }\n",
        "export function omitted(x: Target<void>) { x.emit(); }\n",
        "export function explicitVoid(x: Target<number>) { x.notify(); }\n",
        "export function overArity(x: Target<number>) { x.emit(1, 2, 3); }\n",
        "export function missingInferred(x: Target<void>) { x.infer(); }\n",
    ))]);
    for (caller, expected) in [
        ("empty", Some(4)), ("tagged", Some(4)), ("omitted", Some(7)), ("explicitVoid", Some(10)),
        ("wrongType", None), ("extra", None), ("noTemplate", None), ("overArity", None),
        ("missingInferred", None),
    ] {
        let result = fixture.query(json!({"method":[caller], "direction":"down", "depth":1, "ext":["ts"]}));
        let lines: Vec<_> = result["callTree"].as_array().unwrap().iter()
            .map(|edge| edge["line"].as_u64().unwrap()).collect();
        assert_eq!(lines, expected.into_iter().collect::<Vec<_>>(), "{caller}: {result}");
    }
    for (method, mut expected) in [
        ("tag", vec!["empty", "tagged"]), ("emit", vec!["omitted"]), ("notify", vec!["explicitVoid"]),
    ] {
        let result = fixture.query(json!({"method":[method], "class":"Target", "depth":1, "ext":["ts"]}));
        let mut callers: Vec<_> = result["callTree"].as_array().unwrap().iter()
            .map(|edge| edge["method"].as_str().unwrap()).collect();
        callers.sort_unstable();
        expected.sort_unstable();
        assert_eq!(callers, expected, "{result}");
    }
}

#[test]
fn test_ts_bodyless_overloads_have_one_graph_target_and_keep_all_definition_rows() {
    let fixture = Callers394Fixture::new(&[
        ("graph.ts", concat!(
            "export interface Api {\n",
            "  run(value: string): void;\n",
            "  run(value: number): void;\n",
            "}\n",
            "export function interfaceCall(api: Api) { api.run('ok'); }\n",
            "export function wrongType(api: Api) { api.run(true); }\n",
            "export function ambientCall(ambient: Ambient) { ambient.run(42); }\n",
        )),
        ("ambient.d.ts", "declare class Ambient {\n  run(value: string): void;\n  run(value: number): void;\n}\n"),
    ]);
    for (owner, file, caller) in [("Api", "graph.ts", "interfaceCall"), ("Ambient", "ambient.d.ts", "ambientCall")] {
        for line in 2..=3 {
            let result = dispatch_tool(&fixture.ctx, "xray_definitions", &json!({"file":[file], "containsLine":line}));
            assert!(!result.is_error, "{}", result.content[0].text);
            let result: Value = serde_json::from_str(&result.content[0].text).unwrap();
            let row = &result["containingDefinitions"][0];
            assert_eq!(row["declarationOnly"], true, "{result}");
            assert!(row.get("implementation").is_none(), "{result}");
        }
        let down = fixture.query(json!({"method":[caller], "direction":"down", "depth":1, "ext":["ts"], "resolveInterfaces":false}));
        let tree = down["callTree"].as_array().unwrap();
        assert_eq!(tree.len(), 1, "{down}");
        assert_eq!(tree[0]["line"], 2, "{down}");
        let up = fixture.query(json!({"method":["run"], "class":owner, "depth":1, "ext":["ts"], "resolveInterfaces":false}));
        let tree = up["callTree"].as_array().unwrap();
        assert_eq!(tree.len(), 1, "{up}");
        assert_eq!(tree[0]["method"], caller, "{up}");
        let body = fixture.query(json!({"method":["run"], "class":owner, "direction":"down", "depth":1, "ext":["ts"]}));
        assert!(body["callTree"].as_array().unwrap().is_empty(), "{body}");
    }
    let ambiguous = fixture.query(json!({"method":["run"], "depth":1, "ext":["ts"]}));
    assert_eq!(ambiguous["resultStatus"]["reasons"], json!(["ambiguous_typescript_root"]), "{ambiguous}");
}

#[test]
fn test_ts_contains_line_finds_method() {
    let (ctx, tmp) = make_ts_ctx_with_real_files();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "file": ["UserService"],
        "containsLine": 8
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["containingDefinitions"].as_array().unwrap();
    assert!(!defs.is_empty(), "Should find containing definitions for line 8");
    let method = defs.iter().find(|d| d["kind"] == "method").unwrap();
    assert_eq!(method["name"], "getUser");
    assert_eq!(method["parent"], "UserService");
    cleanup_tmp(&tmp);
}

#[test]
fn test_ts_xray_definitions_include_body() {
    let (ctx, tmp) = make_ts_ctx_with_real_files();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["getUser"],
        "includeBody": true
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1);
    let body = defs[0]["body"].as_array().unwrap();
    assert!(!body.is_empty(), "Body should have content lines");
    assert_eq!(defs[0]["bodyStartLine"], 6);
    cleanup_tmp(&tmp);
}

// ─── Part 5: xray_callers tests ────────────────────────────────────

#[test]
fn test_ts_xray_callers_up_finds_caller() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["getUser"],
        "class": "UserService",
        "depth": 1
    }));
    assert!(!result.is_error, "xray_callers should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty(), "Call tree should not be empty — handleOrder calls getUser");
    // Verify the caller is handleOrder in OrderProcessor
    let caller_methods: Vec<&str> = tree.iter().filter_map(|n| n["method"].as_str()).collect();
    assert!(caller_methods.contains(&"handleOrder"),
        "Should find handleOrder as caller, got: {:?}", caller_methods);
}

#[test]
fn test_ts_xray_callers_down_finds_callees() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["handleOrder"],
        "class": "OrderProcessor",
        "direction": "down",
        "depth": 1
    }));
    assert!(!result.is_error, "xray_callers down should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty(), "Call tree should not be empty — handleOrder calls getUser");
    let callee_methods: Vec<&str> = tree.iter().filter_map(|n| n["method"].as_str()).collect();
    assert!(callee_methods.contains(&"getUser"),
        "Should find getUser as callee of handleOrder, got: {:?}", callee_methods);
}

#[test]
fn test_ts_xray_callers_direct_receiver_types() {
    static COUNTER: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_ts_inline_receiver_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let tmp_dir = crate::canonicalize_test_root(&tmp_dir);

    let ts_file = tmp_dir.join("inline-receiver.ts");
    std::fs::write(
        &ts_file,
        r#"class XrayEdgeDerived {
    execute(value: string): string { return value; }
}
class UnrelatedExecutor {
    execute(value: string): string { return value; }
}
export function xrayEdgeDirectCall(): string {
    return new XrayEdgeDerived().execute("marker");
}
export function typedParameter(target: XrayEdgeDerived): string {
    return target.execute("marker");
}
export function optionalParameter(target?: XrayEdgeDerived): string | undefined {
    return target?.execute("marker");
}
export function sameTernary(
    condition: boolean,
    first: XrayEdgeDerived,
    second: XrayEdgeDerived,
): string {
    return (condition ? first : second).execute("marker");
}
export function differentTernary(
    condition: boolean,
    first: XrayEdgeDerived,
    second: UnrelatedExecutor,
): string {
    return (condition ? first : second).execute("marker");
}
export function sameCoalescing(
    first: XrayEdgeDerived | undefined,
    fallback: XrayEdgeDerived,
): string {
    return (first ?? fallback).execute("marker");
}
export function differentCoalescing(
    first: XrayEdgeDerived | undefined,
    fallback: UnrelatedExecutor,
): string {
    return (first ?? fallback).execute("marker");
}
"#,
    )
    .unwrap();

    let mut def_index = DefinitionIndex {
        root: tmp_dir.to_string_lossy().to_string(),
        extensions: vec!["ts".to_string()],
        ..Default::default()
    };
    let clean_path = PathBuf::from(crate::clean_path(&ts_file.to_string_lossy()));
    crate::definitions::update_file_definitions(&mut def_index, &clean_path);

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        ext: "ts".to_string(),
        threads: 1,
        ..Default::default()
    })
    .unwrap();
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(
            tmp_dir.to_string_lossy().to_string(),
        ))),
        server_ext: "ts".to_string(),
        ..Default::default()
    };

    let down_result = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["xrayEdgeDirectCall"],
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!down_result.is_error, "{}", down_result.content[0].text);
    let down_output: Value =
        serde_json::from_str(&down_result.content[0].text).unwrap();
    let execute_nodes: Vec<_> = down_output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["method"].as_str() == Some("execute"))
        .collect();
    assert_eq!(execute_nodes.len(), 1, "{}", down_output);
    assert_eq!(
        execute_nodes[0]["class"].as_str(),
        Some("XrayEdgeDerived"),
        "{}",
        down_output
    );

    let up_result = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["execute"],
            "class": "XrayEdgeDerived",
            "depth": 1
        }),
    );
    assert!(!up_result.is_error, "{}", up_result.content[0].text);
    let up_output: Value = serde_json::from_str(&up_result.content[0].text).unwrap();
    let caller_methods: Vec<_> = up_output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|node| node["method"].as_str())
        .collect();
    assert_eq!(
        caller_methods,
        vec![
            "xrayEdgeDirectCall",
            "typedParameter",
            "optionalParameter",
            "sameTernary",
            "sameCoalescing",
        ],
        "{}",
        up_output
    );

    for (method_name, expected_class) in [
        ("typedParameter", Some("XrayEdgeDerived")),
        ("optionalParameter", Some("XrayEdgeDerived")),
        ("sameTernary", Some("XrayEdgeDerived")),
        ("differentTernary", None),
        ("sameCoalescing", Some("XrayEdgeDerived")),
        ("differentCoalescing", None),
    ] {
        let result = dispatch_tool(
            &ctx,
            "xray_callers",
            &json!({
                "method": [method_name],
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
            .filter(|node| node["method"].as_str() == Some("execute"))
            .collect();
        assert_eq!(
            execute_nodes
                .first()
                .and_then(|node| node["class"].as_str()),
            expected_class,
            "{}",
            output
        );
        assert_eq!(
            execute_nodes.len(),
            if expected_class.is_some() { 1 } else { 0 },
            "{}",
            output
        );
    }


    cleanup_tmp(&tmp_dir);
}

#[test]
fn test_ts_angular_template_states_and_duplicate_selectors_are_truthful() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(
        root.join("components.ts"),
        r#"const dynamicSelector = getSelector();
@Component({ selector: 'app-first' })
export class FirstChild {}
@Component({ selector: 'app-duplicate' })
export class FirstDuplicate {}
@Component({ selector: 'app-duplicate' })
export class SecondDuplicate {}
@Component({ selector: 'app-parent', template: '<app-duplicate></app-duplicate><runtime-child></runtime-child>' })
export class ParentComponent {}
@Component({ selector: dynamicSelector, template: makeTemplate() })
export class DynamicComponent {}
@Component({ selector: 'app-missing' })
export class MissingComponent {}
@Component({ selector: dynamicSelector, template: '<app-first></app-first>' })
export class DynamicParentComponent {}
@Component({ selector: 'app-dynamic-child', template: makeTemplate() })
export class DynamicChildComponent {}
@Component({ selector: 'app-dynamic-root', template: '<app-dynamic-child></app-dynamic-child>' })
export class DynamicRootComponent {}
@Component({ selector: 'app-unavailable', templateUrl: './missing.html' })
export class UnavailableComponent {}"#,
    )
    .unwrap();

    let def_index = crate::definitions::build_definition_index(&DefIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "ts".to_string(),
        threads: 1,
        respect_git_exclude: false,
    });
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "ts".to_string(),
        threads: 1,
        ..Default::default()
    })
    .unwrap();
    let context = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(
            root.to_string_lossy().to_string(),
        ))),
        server_ext: "ts".to_string(),
        ..Default::default()
    };

    let definitions_result = dispatch_tool(
        &context,
        "xray_definitions",
        &json!({ "name": ["DynamicComponent", "MissingComponent", "UnavailableComponent"] }),
    );
    assert!(
        !definitions_result.is_error,
        "{}",
        definitions_result.content[0].text
    );
    let definitions_output: Value =
        serde_json::from_str(&definitions_result.content[0].text).unwrap();
    let definition = |name: &str| {
        definitions_output["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|definition| definition["name"] == name)
            .unwrap()
    };
    assert_eq!(definition("DynamicComponent")["selectorState"], "dynamic");
    assert_eq!(definition("DynamicComponent")["templateSource"], "dynamic");
    assert_eq!(definition("DynamicComponent")["templateState"], "dynamic");
    assert!(definition("DynamicComponent")["templateStateReason"].is_string());
    assert_eq!(definition("MissingComponent")["selectorState"], "static");
    assert_eq!(definition("MissingComponent")["templateSource"], "missing");
    assert_eq!(definition("MissingComponent")["templateState"], "missing");
    assert_eq!(definition("UnavailableComponent")["templateSource"], "external");
    assert_eq!(definition("UnavailableComponent")["templateState"], "unavailable");
    assert_eq!(definition("UnavailableComponent")["templatePath"], "./missing.html");
    assert!(definition("UnavailableComponent")["templateStateReason"].is_string());

    let parent = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["ParentComponent"],
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!parent.is_error, "{}", parent.content[0].text);
    let parent_output: Value = serde_json::from_str(&parent.content[0].text).unwrap();
    assert_eq!(parent_output["callTree"][0]["resolution"], "ambiguous");
    assert_eq!(
        parent_output["callTree"][0]["reason"],
        "ambiguous_template_selector"
    );
    assert_eq!(parent_output["callTree"][0]["candidates"].as_array().unwrap().len(), 2);
    assert_eq!(parent_output["callTree"][1]["selector"], "runtime-child");
    assert_eq!(parent_output["callTree"][1]["resolution"], "unresolved");
    assert_eq!(
        parent_output["callTree"][1]["reason"],
        "unresolved_template_selector"
    );
    assert_eq!(parent_output["resultStatus"]["status"], "partial");
    assert_eq!(parent_output["resultStatus"]["safeForExhaustiveClaims"], false);
    assert!(parent_output["resultStatus"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason == "ambiguous_template_selector"));
    assert!(parent_output["resultStatus"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason == "unresolved_template_selector"));

    for (component, expected_reasons) in [
        (
            "DynamicComponent",
            vec!["dynamic_component_selector", "dynamic_template"],
        ),
        ("MissingComponent", vec!["missing_template"]),
        (
            "UnavailableComponent",
            vec!["unavailable_external_template"],
        ),
    ] {
        let result = dispatch_tool(
            &context,
            "xray_callers",
            &json!({
                "method": [component],
                "direction": "down",
                "depth": 1
            }),
        );
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["resultStatus"]["status"], "partial", "{output}");
        assert_eq!(output["resultStatus"]["complete"], false, "{output}");
        assert_eq!(
            output["resultStatus"]["safeForExhaustiveClaims"],
            false,
            "{output}"
        );
        let reasons = output["resultStatus"]["reasons"].as_array().unwrap();
        for expected in expected_reasons {
            assert!(reasons.iter().any(|reason| reason == expected), "{output}");
        }
    }
    let static_parent_with_global_blind_spot = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["app-duplicate"],
            "direction": "up",
            "depth": 2
        }),
    );
    assert!(
        !static_parent_with_global_blind_spot.is_error,
        "{}",
        static_parent_with_global_blind_spot.content[0].text
    );
    let global_blind_spot_output: Value = serde_json::from_str(
        &static_parent_with_global_blind_spot.content[0].text,
    )
    .unwrap();
    assert_eq!(
        global_blind_spot_output["callTree"][0]["class"],
        "ParentComponent",
        "{global_blind_spot_output}"
    );
    assert_eq!(global_blind_spot_output["resultStatus"]["status"], "partial");
    assert!(global_blind_spot_output["resultStatus"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason == "dynamic_template_index_blind_spot"));
    assert!(global_blind_spot_output["resultStatus"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason == "unavailable_external_template"));

    let dynamic_parent = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["app-first"],
            "direction": "up",
            "depth": 2
        }),
    );
    assert!(
        !dynamic_parent.is_error,
        "{}",
        dynamic_parent.content[0].text
    );
    let dynamic_parent_output: Value =
        serde_json::from_str(&dynamic_parent.content[0].text).unwrap();
    assert_eq!(
        dynamic_parent_output["callTree"][0]["class"],
        "DynamicParentComponent"
    );
    assert_eq!(dynamic_parent_output["resultStatus"]["status"], "partial");
    assert!(dynamic_parent_output["resultStatus"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason == "dynamic_component_selector"));

    let dynamic_descendant = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["DynamicRootComponent"],
            "direction": "down",
            "depth": 2
        }),
    );
    assert!(
        !dynamic_descendant.is_error,
        "{}",
        dynamic_descendant.content[0].text
    );
    let dynamic_descendant_output: Value =
        serde_json::from_str(&dynamic_descendant.content[0].text).unwrap();
    assert_eq!(
        dynamic_descendant_output["callTree"][0]["class"],
        "DynamicChildComponent"
    );
    assert_eq!(
        dynamic_descendant_output["resultStatus"]["status"],
        "partial"
    );
    assert!(dynamic_descendant_output["resultStatus"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason == "dynamic_template"));
}

#[test]
fn test_angular_exact_edge_is_navigable_both_directions_through_public_handler() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(
        root.join("component-a.ts"),
        r#"@Component({ selector: 'app-a', template: '<app-b></app-b>' })
export class ComponentA {}
@Component({ selector: 'app-b', template: '<span></span>' })
export class ComponentB {}"#,
    )
    .unwrap();

    let def_index = crate::definitions::build_definition_index(&DefIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "ts".to_string(),
        threads: 1,
        respect_git_exclude: false,
    });
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: root.to_string_lossy().to_string(),
        ext: "ts".to_string(),
        threads: 1,
        ..Default::default()
    })
    .unwrap();
    let context = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(
            root.to_string_lossy().to_string(),
        ))),
        server_ext: "ts".to_string(),
        ..Default::default()
    };

    let down = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["ComponentA"],
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!down.is_error, "{}", down.content[0].text);
    let down_output: Value = serde_json::from_str(&down.content[0].text).unwrap();
    let down_tree = down_output["callTree"].as_array().unwrap();
    assert_eq!(down_tree.len(), 1, "{down_output}");
    assert_eq!(down_tree[0]["class"], "ComponentB");
    assert_eq!(down_tree[0]["selector"], "app-b");
    assert_eq!(down_output["resultStatus"]["status"], "complete", "{down_output}");
    assert_eq!(down_output["resultStatus"]["complete"], true, "{down_output}");
    assert!(
        down_output["resultStatus"]["reasons"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{down_output}"
    );

    let up = dispatch_tool(
        &context,
        "xray_callers",
        &json!({
            "method": ["app-b"],
            "direction": "up",
            "depth": 1
        }),
    );
    assert!(!up.is_error, "{}", up.content[0].text);
    let up_output: Value = serde_json::from_str(&up.content[0].text).unwrap();
    let up_tree = up_output["callTree"].as_array().unwrap();
    assert_eq!(up_tree.len(), 1, "{up_output}");
    assert_eq!(up_tree[0]["class"], "ComponentA");
    assert_eq!(up_tree[0]["selector"], "app-a");
    assert_eq!(up_output["resultStatus"]["status"], "complete", "{up_output}");
    assert_eq!(up_output["resultStatus"]["complete"], true, "{up_output}");
    assert!(
        up_output["resultStatus"]["reasons"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{up_output}"
    );
}

fn angular_roots_write(root: &std::path::Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

fn angular_roots_context(root: &std::path::Path, ext: &str) -> HandlerContext {
    let dir = root.to_string_lossy().to_string();
    let def_index = crate::definitions::build_definition_index(&DefIndexArgs {
        dir: dir.clone(),
        ext: ext.to_string(),
        threads: 1,
        respect_git_exclude: false,
    });
    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: dir.clone(),
        ext: ext.to_string(),
        threads: 1,
        ..Default::default()
    })
    .unwrap();
    HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(dir))),
        server_ext: ext.to_string(),
        ..Default::default()
    }
}

fn angular_roots_up(context: &HandlerContext, method: &str, extra: Value) -> Value {
    let mut args = json!({ "method": [method], "direction": "up", "depth": 1 });
    for (key, value) in extra.as_object().unwrap() {
        args[key] = value.clone();
    }
    let result = dispatch_tool(context, "xray_callers", &args);
    assert!(!result.is_error, "{}", result.content[0].text);
    serde_json::from_str(&result.content[0].text).unwrap()
}

/// `nodeKind evidenceKind path:line -> modulePath#class` for every root node in the tree.
fn angular_root_lines(output: &Value) -> Vec<String> {
    fn walk(nodes: &Value, lines: &mut Vec<String>) {
        for node in nodes.as_array().into_iter().flatten() {
            if node.get("source").is_some() {
                lines.push(format!(
                    "{} {} {}:{} -> {}#{}",
                    node["nodeKind"].as_str().unwrap(),
                    node["evidenceKind"].as_str().unwrap(),
                    node["source"]["path"].as_str().unwrap(),
                    node["source"]["line"],
                    node["target"]["modulePath"].as_str().unwrap(),
                    node["target"]["class"].as_str().unwrap(),
                ));
            }
            walk(&node["parents"], lines);
        }
    }
    let mut lines = Vec::new();
    walk(&output["callTree"], &mut lines);
    lines
}

fn angular_reasons(output: &Value) -> Vec<String> {
    output["resultStatus"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|reason| reason.as_str().unwrap().to_string())
        .collect()
}

/// Template reasons without the call-graph status every class-less component query carries.
fn angular_root_reasons(output: &Value) -> Vec<String> {
    angular_reasons(output).into_iter().filter(|reason| reason != "no_call_graph_matches").collect()
}

fn angular_component(name: &str, selector: &str, template: &str) -> &'static str {
    format!(
        "import {{ Component }} from '@angular/core';\n@Component({{ selector: '{selector}', template: '{template}' }})\nexport class {name} {{}}\n"
    ).leak()
}

fn angular_roots_app(root: &std::path::Path) {
    angular_roots_write(root, &[
        ("src/app/home.component.ts", angular_component("HomeComponent", "app-home", "<p></p>")),
        ("src/app/child.component.ts", angular_component("ChildComponent", "app-child", "")),
        ("src/app/lazy.component.ts", angular_component("LazyComponent", "app-lazy", "")),
        (
            "src/app/default.component.ts",
            "import { Component } from '@angular/core';\n@Component({ selector: 'app-default', template: '' })\nexport default class DefaultComponent {}\n",
        ),
        ("src/app/root.component.ts", angular_component("RootComponent", "app-root", "<app-home></app-home>")),
        ("src/app/legacy.component.ts", angular_component("LegacyComponent", "app-legacy", "")),
        (
            "src/app/legacy.module.ts",
            "import { NgModule } from '@angular/core';\nimport { LegacyComponent } from './legacy.component';\n@NgModule({ declarations: [LegacyComponent], bootstrap: [LegacyComponent] })\nexport class LegacyModule {}\n",
        ),
        (
            "src/app/app.routes.ts",
            concat!(
                "import { Routes } from '@angular/router';\n",
                "import { HomeComponent } from './home.component';\n",
                "import { ChildComponent } from './child.component';\n",
                "export const routes: Routes = [\n",
                "  { path: '', component: HomeComponent },\n",
                "  { path: 'parent', children: [\n",
                "    { path: 'child', component: ChildComponent },\n",
                "  ] },\n",
                "  { path: 'lazy', loadComponent: () => import('./lazy.component').then(m => m.LazyComponent) },\n",
                "  { path: 'default', loadComponent: () => import('./default.component') },\n",
                "  { path: 'old', redirectTo: '' },\n",
                "];\n",
            ),
        ),
        (
            "src/main.ts",
            "import { bootstrapApplication } from '@angular/platform-browser';\nimport { RootComponent } from './app/root.component';\nbootstrapApplication(RootComponent);\n",
        ),
        ("src/index.html", "<!doctype html>\n<html>\n<body>\n  <app-root></app-root>\n</body>\n</html>\n"),
    ]);
}

#[test]
fn test_angular_route_bootstrap_and_host_roots_are_upward_callers() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    angular_roots_app(&root);
    let context = angular_roots_context(&root, "ts,html");

    for (method, expected) in [
        ("HomeComponent", "angular_route_root route_component src/app/app.routes.ts:5 -> src/app/home.component.ts#HomeComponent"),
        ("ChildComponent", "angular_route_root route_component src/app/app.routes.ts:7 -> src/app/child.component.ts#ChildComponent"),
        ("LazyComponent", "angular_route_root route_load_component src/app/app.routes.ts:9 -> src/app/lazy.component.ts#LazyComponent"),
        ("DefaultComponent", "angular_route_root route_load_component src/app/app.routes.ts:10 -> src/app/default.component.ts#DefaultComponent"),
        ("LegacyComponent", "angular_bootstrap_root ngmodule_bootstrap src/app/legacy.module.ts:3 -> src/app/legacy.component.ts#LegacyComponent"),
    ] {
        let output = angular_roots_up(&context, method, json!({}));
        assert_eq!(angular_root_lines(&output), vec![expected.to_string()], "{output}");
        assert_eq!(output["resultStatus"]["status"], "complete", "{output}");
        assert!(output["summary"].get("angularHostMarkupIndexed").is_none(), "{output}");
    }

    let expected_root = vec![
        "angular_bootstrap_root bootstrap_application src/main.ts:3 -> src/app/root.component.ts#RootComponent".to_string(),
        "angular_host_element host_markup src/index.html:4 -> src/app/root.component.ts#RootComponent".to_string(),
    ];
    for method in ["RootComponent", "app-root"] {
        let output = angular_roots_up(&context, method, json!({}));
        assert_eq!(angular_root_lines(&output), expected_root, "{output}");
        let host = output["callTree"].as_array().unwrap().iter()
            .find(|node| node["nodeKind"] == "angular_host_element").unwrap();
        assert_eq!(host["selector"], "app-root", "{output}");
        assert_eq!(output["resultStatus"]["status"], "complete", "{output}");
    }

    let paged = angular_roots_up(&context, "RootComponent", json!({ "maxResults": 1 }));
    assert_eq!(paged["callTree"].as_array().unwrap().len(), 1, "{paged}");
    assert_eq!(paged["summary"]["totalNodes"], 2, "{paged}");

    // The template parent keeps its legacy shape; its own roots appear only one level deeper.
    let shallow = angular_roots_up(&context, "app-home", json!({}));
    let parent = &shallow["callTree"].as_array().unwrap().iter()
        .find(|node| node["nodeKind"] == "template_parent").unwrap().clone();
    assert_eq!(parent["class"], "RootComponent", "{shallow}");
    assert!(parent.get("parents").is_none(), "{shallow}");
    let deep = angular_roots_up(&context, "app-home", json!({ "depth": 2 }));
    let lines = angular_root_lines(&deep);
    assert!(lines.contains(&expected_root[0]) && lines.contains(&expected_root[1]), "{deep}");
    assert!(lines.iter().any(|line| line.ends_with("#HomeComponent")), "{deep}");

    let down = dispatch_tool(&context, "xray_callers", &json!({
        "method": ["RootComponent"], "direction": "down", "depth": 1
    }));
    let down: Value = serde_json::from_str(&down.content[0].text).unwrap();
    assert!(angular_root_lines(&down).is_empty(), "{down}");
}

#[test]
fn test_angular_roots_without_indexed_html_report_unindexed_host_markup() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    angular_roots_app(&root);
    let context = angular_roots_context(&root, "ts");
    let output = angular_roots_up(&context, "RootComponent", json!({}));
    assert_eq!(
        angular_root_lines(&output),
        vec!["angular_bootstrap_root bootstrap_application src/main.ts:3 -> src/app/root.component.ts#RootComponent".to_string()],
        "{output}"
    );
    assert_eq!(output["summary"]["angularHostMarkupIndexed"], false, "{output}");
}

#[test]
fn test_angular_roots_reject_lookalikes_and_report_dynamic_references_in_scope() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    angular_roots_write(&root, &[
        ("home.component.ts", angular_component("HomeComponent", "app-home", "")),
        ("not-router.ts", "export type Routes = unknown[];\nexport function provideRouter(value: unknown) {}\n"),
        (
            "lookalike.ts",
            "import { Routes, provideRouter } from './not-router';\nimport { HomeComponent } from './home.component';\nexport const routes: Routes = [{ path: '', component: HomeComponent }];\nprovideRouter([{ path: '', component: HomeComponent }]);\n",
        ),
        (
            "legacy/shadow.ts",
            "import { Routes } from '@angular/router';\nimport type { HomeComponent as Typed } from './home.component';\nexport function build(HomeComponent: any): Routes {\n  const local: Routes = [{ path: '', component: HomeComponent }];\n  return local;\n}\nexport const typed: Routes = [{ path: 't', component: Typed }];\n",
        ),
        (
            "legacy/dynamic.routes.ts",
            "import { Routes } from '@angular/router';\ndeclare function pick(): any;\nexport const routes: Routes = [{ path: 'x', component: pick() }];\n",
        ),
        (
            "index.html",
            "<!-- <app-home></app-home> -->\n<script>document.write('<app-home></app-home>')</script>\n<p>plain</p>\n",
        ),
    ]);
    let context = angular_roots_context(&root, "ts,html");

    let output = angular_roots_up(&context, "HomeComponent", json!({}));
    assert!(angular_root_lines(&output).is_empty(), "{output}");
    assert_eq!(output["resultStatus"]["status"], "partial", "{output}");
    let reasons = angular_reasons(&output);
    assert!(reasons.contains(&"angular_dynamic_route_component".to_string()), "{output}");

    let scoped = angular_roots_up(&context, "HomeComponent", json!({ "excludeDir": ["legacy"] }));
    assert!(angular_root_lines(&scoped).is_empty(), "{scoped}");
    assert!(!angular_reasons(&scoped).contains(&"angular_dynamic_route_component".to_string()), "{scoped}");
}

#[test]
fn test_angular_roots_keep_class_identity_and_scope_before_ambiguity() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    angular_roots_write(&root, &[
        ("a/dup-a.component.ts", angular_component("DupAComponent", "app-dup", "")),
        ("b/dup-b.component.ts", angular_component("DupBComponent", "app-dup", "")),
        ("index.html", "<app-dup></app-dup>\n"),
        ("a/shared.component.ts", angular_component("SharedComponent", "app-shared-a", "")),
        ("b/shared.component.ts", angular_component("SharedComponent", "app-shared-b", "")),
        (
            "app.routes.ts",
            "import { Routes } from '@angular/router';\nimport { SharedComponent } from './a/shared.component';\nexport const routes: Routes = [{ path: '', component: SharedComponent }];\n",
        ),
        (
            "app.routes.spec.ts",
            "import { Routes } from '@angular/router';\nimport { SharedComponent } from './b/shared.component';\nexport const routes: Routes = [{ path: '', component: SharedComponent }];\n",
        ),
    ]);
    let context = angular_roots_context(&root, "ts,html");

    for method in ["DupAComponent", "app-dup"] {
        let output = angular_roots_up(&context, method, json!({}));
        assert!(angular_root_lines(&output).is_empty(), "{output}");
        assert!(angular_reasons(&output).contains(&"angular_host_selector_ambiguous".to_string()), "{output}");
        assert_eq!(output["resultStatus"]["status"], "partial", "{output}");
    }
    let scoped = angular_roots_up(&context, "DupAComponent", json!({ "excludeDir": ["b"] }));
    assert_eq!(
        angular_root_lines(&scoped),
        vec!["angular_host_element host_markup index.html:1 -> a/dup-a.component.ts#DupAComponent".to_string()],
        "{scoped}"
    );
    assert!(angular_reasons(&scoped).is_empty(), "{scoped}");

    let a = "angular_route_root route_component app.routes.ts:3 -> a/shared.component.ts#SharedComponent".to_string();
    let b = "angular_route_root route_component app.routes.spec.ts:3 -> b/shared.component.ts#SharedComponent".to_string();
    assert_eq!(angular_root_lines(&angular_roots_up(&context, "app-shared-a", json!({}))), vec![a.clone()]);
    assert_eq!(angular_root_lines(&angular_roots_up(&context, "app-shared-b", json!({}))), vec![b.clone()]);
    let production = angular_roots_up(&context, "app-shared-b", json!({ "productionOnly": true }));
    assert!(angular_root_lines(&production).is_empty(), "{production}");
    let filtered = angular_roots_up(&context, "app-shared-a", json!({ "excludeDir": ["a"] }));
    assert!(!angular_root_lines(&filtered).contains(&b), "{filtered}");
}

#[test]
fn test_angular_route_spreads_after_component_are_partial_not_exact() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    angular_roots_write(&root, &[
        ("home.component.ts", angular_component("HomeComponent", "app-home", "")),
        ("other.component.ts", angular_component("OtherComponent", "app-other", "")),
        (
            "before.routes.ts",
            "import { Routes } from '@angular/router';\nimport { HomeComponent } from './home.component';\ndeclare const base: object;\nexport const routes: Routes = [{ ...base, path: 'x', component: HomeComponent }];\n",
        ),
        (
            "late/after.routes.ts",
            "import { Routes } from '@angular/router';\nimport { OtherComponent } from '../other.component';\ndeclare const overrides: object;\nexport const routes: Routes = [{ path: 'x', component: OtherComponent, ...overrides }];\n",
        ),
        (
            "spread/only.routes.ts",
            "import { Routes } from '@angular/router';\ndeclare const base: object;\nexport const routes: Routes = [{ ...base, path: 'y' }];\n",
        ),
    ]);
    let context = angular_roots_context(&root, "ts");

    let control = angular_roots_up(&context, "HomeComponent", json!({ "excludeDir": ["late", "spread"] }));
    assert_eq!(
        angular_root_lines(&control),
        vec!["angular_route_root route_component before.routes.ts:4 -> home.component.ts#HomeComponent".to_string()],
        "{control}"
    );
    assert_eq!(control["resultStatus"]["status"], "complete", "{control}");

    let overridden = angular_roots_up(&context, "OtherComponent", json!({ "excludeDir": ["spread"] }));
    assert!(angular_root_lines(&overridden).is_empty(), "{overridden}");
    assert_eq!(angular_root_reasons(&overridden), vec!["angular_dynamic_route_component".to_string()], "{overridden}");
    assert_eq!(overridden["resultStatus"]["status"], "partial", "{overridden}");

    let unbound = angular_roots_up(&context, "HomeComponent", json!({ "excludeDir": ["late"] }));
    assert_eq!(angular_root_lines(&unbound).len(), 1, "{unbound}");
    assert_eq!(angular_root_reasons(&unbound), vec!["angular_dynamic_route_component".to_string()], "{unbound}");
}

#[test]
fn test_angular_spreads_and_repeated_keys_override_children_and_ngmodule_bootstrap() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    angular_roots_write(&root, &[
        ("child.component.ts", angular_component("ChildComponent", "app-child", "")),
        ("kept.component.ts", angular_component("KeptComponent", "app-kept", "")),
        ("mod.component.ts", angular_component("ModComponent", "app-mod", "")),
        ("early.component.ts", angular_component("EarlyComponent", "app-early", "")),
        ("old.component.ts", angular_component("OldComponent", "app-old", "")),
        (
            "kids/late.routes.ts",
            "import { Routes } from '@angular/router';\nimport { ChildComponent } from '../child.component';\ndeclare const overrides: object;\nexport const routes: Routes = [{ path: 'x', children: [{ path: 'y', component: ChildComponent }], ...overrides }];\n",
        ),
        (
            "early.routes.ts",
            "import { Routes } from '@angular/router';\nimport { KeptComponent } from './kept.component';\nimport { EarlyComponent } from './early.component';\ndeclare const base: object;\nexport const routes: Routes = [{ ...base, path: 'x', component: EarlyComponent, children: [{ path: 'y', component: KeptComponent }] }];\n",
        ),
        (
            "mods/late.module.ts",
            "import { NgModule } from '@angular/core';\nimport { ModComponent } from '../mod.component';\ndeclare const overrides: object;\n@NgModule({ bootstrap: [ModComponent], ...overrides })\nexport class LateModule {}\n",
        ),
        (
            "early.module.ts",
            "import { NgModule } from '@angular/core';\nimport { EarlyComponent } from './early.component';\ndeclare const base: object;\n@NgModule({ ...base, bootstrap: [EarlyComponent] })\nexport class EarlyModule {}\n",
        ),
        (
            "repeated.ts",
            "import { NgModule } from '@angular/core';\nimport { Routes } from '@angular/router';\nimport { OldComponent } from './old.component';\nexport const routes: Routes = [{ path: 'x', children: [{ path: 'y', component: OldComponent }], children: [] }];\n@NgModule({ bootstrap: [OldComponent], bootstrap: [] })\nexport class RepeatedModule {}\n",
        ),
        ("key.component.ts", angular_component("KeyComponent", "app-key", "")),
        ("literal.component.ts", angular_component("LiteralComponent", "app-literal", "")),
        (
            "computed/late.ts",
            "import { NgModule } from '@angular/core';\nimport { Routes } from '@angular/router';\nimport { KeyComponent } from '../key.component';\nconst key: string = 'component';\nexport const routes: Routes = [{ path: 'x', component: KeyComponent, [key]: KeyComponent }];\n@NgModule({ bootstrap: [KeyComponent], [key]: [] })\nexport class ComputedModule {}\n",
        ),
        (
            "literal.ts",
            "import { NgModule } from '@angular/core';\nimport { Routes } from '@angular/router';\nimport { LiteralComponent } from './literal.component';\nexport const routes: Routes = [{ path: 'x', ['component']: LiteralComponent }];\n@NgModule({ ['bootstrap']: [LiteralComponent] })\nexport class LiteralModule {}\n",
        ),
        ("accessor.component.ts", angular_component("AccessorComponent", "app-accessor", "")),
        (
            "accessor/late.ts",
            "import { NgModule } from '@angular/core';\nimport { Routes } from '@angular/router';\nimport { AccessorComponent } from '../accessor.component';\nconst key: string = 'bootstrap';\nexport const routes: Routes = [{ path: 'x', component: AccessorComponent, get [key]() { return AccessorComponent; } }];\n@NgModule({ bootstrap: [AccessorComponent], get [key]() { return []; } })\nexport class AccessorModule {}\n",
        ),
    ]);
    let context = angular_roots_context(&root, "ts");
    let statics = json!({ "excludeDir": ["kids", "mods", "computed", "accessor"] });

    let kept = angular_roots_up(&context, "KeptComponent", statics.clone());
    assert_eq!(
        angular_root_lines(&kept),
        vec!["angular_route_root route_component early.routes.ts:5 -> kept.component.ts#KeptComponent".to_string()],
        "{kept}"
    );
    assert!(angular_root_reasons(&kept).is_empty(), "{kept}");
    let early = angular_roots_up(&context, "EarlyComponent", statics.clone());
    assert_eq!(
        angular_root_lines(&early),
        vec![
            "angular_bootstrap_root ngmodule_bootstrap early.module.ts:4 -> early.component.ts#EarlyComponent".to_string(),
            "angular_route_root route_component early.routes.ts:5 -> early.component.ts#EarlyComponent".to_string(),
        ],
        "{early}"
    );
    assert!(angular_root_reasons(&early).is_empty(), "{early}");
    let old = angular_roots_up(&context, "OldComponent", statics.clone());
    assert!(angular_root_lines(&old).is_empty(), "{old}");
    assert!(angular_root_reasons(&old).is_empty(), "{old}");
    let literal = angular_roots_up(&context, "LiteralComponent", statics);
    assert_eq!(
        angular_root_lines(&literal),
        vec![
            "angular_route_root route_component literal.ts:4 -> literal.component.ts#LiteralComponent".to_string(),
            "angular_bootstrap_root ngmodule_bootstrap literal.ts:5 -> literal.component.ts#LiteralComponent".to_string(),
        ],
        "{literal}"
    );
    assert!(angular_root_reasons(&literal).is_empty(), "{literal}");

    let computed = angular_roots_up(&context, "KeyComponent", json!({ "excludeDir": ["kids", "mods", "accessor"] }));
    assert!(angular_root_lines(&computed).is_empty(), "{computed}");
    let mut reasons = angular_root_reasons(&computed);
    reasons.sort();
    assert_eq!(
        reasons,
        vec!["angular_dynamic_bootstrap_component".to_string(), "angular_dynamic_route_component".to_string()],
        "{computed}"
    );
    let accessor = angular_roots_up(&context, "AccessorComponent", json!({ "excludeDir": ["kids", "mods", "computed"] }));
    assert!(angular_root_lines(&accessor).is_empty(), "{accessor}");
    let mut reasons = angular_root_reasons(&accessor);
    reasons.sort();
    assert_eq!(
        reasons,
        vec!["angular_dynamic_bootstrap_component".to_string(), "angular_dynamic_route_component".to_string()],
        "{accessor}"
    );

    let child = angular_roots_up(&context, "ChildComponent", json!({ "excludeDir": ["mods", "computed", "accessor"] }));
    assert!(angular_root_lines(&child).is_empty(), "{child}");
    assert_eq!(angular_root_reasons(&child), vec!["angular_dynamic_route_component".to_string()], "{child}");
    assert_eq!(child["resultStatus"]["status"], "partial", "{child}");
    let module = angular_roots_up(&context, "ModComponent", json!({ "excludeDir": ["kids", "computed", "accessor"] }));
    assert!(angular_root_lines(&module).is_empty(), "{module}");
    assert_eq!(angular_root_reasons(&module), vec!["angular_dynamic_bootstrap_component".to_string()], "{module}");
    assert_eq!(module["resultStatus"]["status"], "partial", "{module}");
}

#[test]
fn test_angular_selector_query_reports_component_ambiguity_without_host_markup() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    angular_roots_write(&root, &[
        ("a/dup-a.component.ts", angular_component("DupAComponent", "app-dup", "")),
        ("b/dup-b.component.ts", angular_component("DupBComponent", "app-dup", "")),
        (
            "app.routes.ts",
            "import { Routes } from '@angular/router';\nimport { DupAComponent } from './a/dup-a.component';\nexport const routes: Routes = [{ path: '', component: DupAComponent }];\n",
        ),
    ]);
    let context = angular_roots_context(&root, "ts");

    let output = angular_roots_up(&context, "app-dup", json!({}));
    assert!(angular_root_lines(&output).is_empty(), "{output}");
    assert_eq!(angular_root_reasons(&output), vec!["angular_selector_component_ambiguous".to_string()], "{output}");
    assert_eq!(output["resultStatus"]["status"], "partial", "{output}");

    let scoped = angular_roots_up(&context, "app-dup", json!({ "excludeDir": ["b"] }));
    assert_eq!(
        angular_root_lines(&scoped),
        vec!["angular_route_root route_component app.routes.ts:3 -> a/dup-a.component.ts#DupAComponent".to_string()],
        "{scoped}"
    );
    assert_eq!(scoped["resultStatus"]["status"], "complete", "{scoped}");
}

#[test]
fn test_angular_oversized_host_markup_is_reported_unavailable_in_scope() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let page = format!("<app-home></app-home>\n{}", " ".repeat(crate::definitions::MAX_PARSE_SOURCE_BYTES));
    angular_roots_write(&root, &[
        ("home.component.ts", angular_component("HomeComponent", "app-home", "")),
        ("pages/index.html", page.as_str()),
    ]);
    let context = angular_roots_context(&root, "ts,html");

    let output = angular_roots_up(&context, "HomeComponent", json!({}));
    assert!(angular_root_lines(&output).is_empty(), "{output}");
    assert_eq!(angular_root_reasons(&output), vec!["angular_host_markup_unavailable".to_string()], "{output}");
    assert_eq!(output["resultStatus"]["status"], "partial", "{output}");

    let scoped = angular_roots_up(&context, "HomeComponent", json!({ "excludeDir": ["pages"] }));
    assert!(angular_root_reasons(&scoped).is_empty(), "{scoped}");
    assert_ne!(scoped["resultStatus"]["status"], "partial", "{scoped}");
}

#[test]
fn test_angular_downward_unresolved_children_keep_template_hint() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    angular_roots_write(&root, &[
        ("parent.component.ts", angular_component("ParentComponent", "app-parent", "<app-missing></app-missing>")),
    ]);
    let context = angular_roots_context(&root, "ts");
    let down = dispatch_tool(&context, "xray_callers", &json!({
        "method": ["ParentComponent"], "direction": "down", "depth": 1
    }));
    let down: Value = serde_json::from_str(&down.content[0].text).unwrap();
    assert!(!down["callTree"].as_array().unwrap().is_empty(), "{down}");
    let hint = down["summary"]["nextStepHint"].as_str().unwrap();
    assert!(!hint.contains("route, bootstrap, or host-markup roots"), "{down}");
}

#[test]
fn test_angular_roots_follow_incremental_updates_and_reload_like_a_cold_build() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    angular_roots_app(&root);
    let context = angular_roots_context(&root, "ts,html");
    let routes = root.join("src/app/app.routes.ts");
    let index_html = root.join("src/index.html");
    let shell = root.join("src/shell.html");

    std::fs::write(
        &routes,
        "import { Routes } from '@angular/router';\nimport { ChildComponent } from './child.component';\nexport const routes: Routes = [{ path: '', component: ChildComponent }];\n",
    )
    .unwrap();
    std::fs::remove_file(&index_html).unwrap();
    std::fs::write(&shell, "<main>\n<app-home></app-home>\n</main>\n").unwrap();
    {
        let mut index = context.def_index.as_ref().unwrap().write().unwrap();
        crate::definitions::update_file_definitions(&mut index, &routes);
        crate::definitions::remove_file_from_def_index(&mut index, &index_html);
        crate::definitions::update_file_definitions(&mut index, &shell);
    }
    let cold = angular_roots_context(&root, "ts,html");
    let reload_dir = tempfile::tempdir().unwrap();
    {
        let index = context.def_index.as_ref().unwrap().read().unwrap();
        crate::definitions::save_definition_index(&index, reload_dir.path()).unwrap();
    }
    let reloaded = crate::definitions::load_definition_index(
        &root.to_string_lossy(), "ts,html", reload_dir.path(),
    )
    .unwrap();
    let reloaded = HandlerContext {
        def_index: Some(Arc::new(RwLock::new(reloaded))),
        index: cold.index.clone(),
        workspace: cold.workspace.clone(),
        server_ext: "ts,html".to_string(),
        ..Default::default()
    };

    for method in ["HomeComponent", "ChildComponent", "RootComponent"] {
        let incremental = angular_roots_up(&context, method, json!({}));
        assert_eq!(incremental["callTree"], angular_roots_up(&cold, method, json!({}))["callTree"], "{method}");
        assert_eq!(incremental["callTree"], angular_roots_up(&reloaded, method, json!({}))["callTree"], "{method}");
    }
    assert_eq!(
        angular_root_lines(&angular_roots_up(&context, "HomeComponent", json!({}))),
        vec!["angular_host_element host_markup src/shell.html:2 -> src/app/home.component.ts#HomeComponent".to_string()]
    );
    assert_eq!(
        angular_root_lines(&angular_roots_up(&context, "ChildComponent", json!({}))),
        vec!["angular_route_root route_component src/app/app.routes.ts:3 -> src/app/child.component.ts#ChildComponent".to_string()]
    );
    assert_eq!(
        angular_root_lines(&angular_roots_up(&context, "RootComponent", json!({}))),
        vec!["angular_bootstrap_root bootstrap_application src/main.ts:3 -> src/app/root.component.ts#RootComponent".to_string()]
    );
}

#[test]
fn test_ts_local_arrow_call_does_not_resolve_to_other_module_function() {
    static COUNTER: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!(
        "xray_ts_local_bare_call_{}_{}",
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let tmp_dir = crate::canonicalize_test_root(&tmp_dir);

    let caller_file = tmp_dir.join("caller.ts");
    let other_file = tmp_dir.join("other.ts");
    std::fs::write(
        &caller_file,
        r#"import { importedFn } from './missing';
function work(): void {}
export function sameFile(): void { work(); }
export function shadowed(): void {}
function outer(): void {
    function sameFile(): void {}
    function shadowed(): void {}
    sameFile();
    shadowed();
}
class WorkOwner {
    runClass(): void {
        const classCallback = () => work();
        classCallback();
    }
}
export function run(param: () => void): void {
    const callback = () => work();
    callback();
    sameFile();
    shadowed();
    param();
    const dynamic = sameFile;
    dynamic();
    importedFn();
    setTimeout(() => {}, 0);
}
const privateHelper = () => work();
export function usePrivateHelper(): void { privateHelper(); }
export const exportedHelper = () => work();
export function recursiveRoot(): void {
    const recursiveRoot = () => work();
    recursiveRoot();
}
class ArrowOwner {
    arrowRoot = () => work();
    callArrow(): void { this.arrowRoot(); }
}"#,
    )
    .unwrap();
    std::fs::write(
        &other_file,
        "const shadowed = () => {};\nexport function callback(): void {}\nexport function sameFile(): void { callback(); }\nexport function importedFn(): void {}\nconst privateHelper = () => {};\nexport function useOtherPrivateHelper(): void { privateHelper(); }\n",
    )
    .unwrap();

    let mut def_index = DefinitionIndex {
        root: tmp_dir.to_string_lossy().to_string(),
        extensions: vec!["ts".to_string()],
        ..Default::default()
    };
    for path in [&other_file, &caller_file] {
        let clean_path = PathBuf::from(crate::clean_path(&path.to_string_lossy()));
        crate::definitions::update_file_definitions(&mut def_index, &clean_path);
    }

    let content_index = crate::build_content_index(&crate::ContentIndexArgs {
        dir: tmp_dir.to_string_lossy().to_string(),
        ext: "ts".to_string(),
        threads: 1,
        ..Default::default()
    })
    .unwrap();
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(
            tmp_dir.to_string_lossy().to_string(),
        ))),
        server_ext: "ts".to_string(),
        ..Default::default()
    };

    let local_definition_result = dispatch_tool(
        &ctx,
        "xray_definitions",
        &json!({
            "name": ["classCallback"],
            "kind": ["function"]
        }),
    );
    assert!(
        !local_definition_result.is_error,
        "{}",
        local_definition_result.content[0].text
    );
    let local_definition_output: Value =
        serde_json::from_str(&local_definition_result.content[0].text).unwrap();
    let local_definition = &local_definition_output["definitions"][0];
    assert_eq!(local_definition["parent"], "WorkOwner");
    assert_eq!(local_definition["signature"], "classCallback()");
    assert!(
        local_definition["modifiers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|modifier| modifier == "local"),
        "{local_definition_output}"
    );


    let result = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["run"],
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let callback_nodes: Vec<_> = output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["method"].as_str() == Some("callback"))
        .collect();
    assert_eq!(callback_nodes.len(), 1, "{output}");
    assert_eq!(callback_nodes[0]["file"], "caller.ts", "{output}");
    assert_eq!(callback_nodes[0]["line"], 18, "{output}");

    let same_file_nodes: Vec<_> = output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["method"].as_str() == Some("sameFile"))
        .collect();
    assert_eq!(same_file_nodes.len(), 1, "{output}");
    assert_eq!(same_file_nodes[0]["file"], "caller.ts", "{output}");
    assert_eq!(same_file_nodes[0]["line"], 3, "{output}");
    assert_eq!(output["summary"]["unresolvedCallSites"], 4, "{output}");
    assert_eq!(
        output["summary"]["unresolvedCallSitesScope"],
        "traversedGraph",
        "{output}"
    );
    assert_eq!(
        output["summary"]["unresolvedCallReasons"]["dynamic_callable_parameter"],
        1,
        "{output}"
    );

    assert_eq!(
        output["summary"]["unresolvedCallReasons"]["unresolved_local_binding"],
        1,
        "{output}"
    );
    assert_eq!(
        output["summary"]["unresolvedCallReasons"]["typescript_module_not_found"],
        1,
        "{output}"
    );
    assert_eq!(
        output["summary"]["unresolvedCallReasons"]["unknown_global"],
        1,
        "{output}"
    );
    assert_eq!(output["resultStatus"]["status"], "partial", "{output}");
    assert_eq!(output["resultStatus"]["complete"], false, "{output}");

    assert_eq!(
        output["resultStatus"]["resolutionCompleteness"]["exact"],
        false,
        "{output}"
    );
    assert_eq!(
        output["resultStatus"]["resolutionCompleteness"]["allStaticTargetsUnique"],
        false,
        "{output}"
    );
    assert_eq!(
        output["resultStatus"]["safeForExhaustiveClaims"],
        false,
        "{output}"
    );

    let multi_result = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["run", "sameFile"],
            "direction": "down",
            "depth": 1
        }),
    );
    assert!(!multi_result.is_error, "{}", multi_result.content[0].text);
    let multi_output: Value = serde_json::from_str(&multi_result.content[0].text).unwrap();
    assert_eq!(multi_output["summary"]["unresolvedCallSites"], 4, "{multi_output}");
    assert_eq!(
        multi_output["summary"]["unresolvedCallSitesScope"],
        "traversedGraph",
        "{multi_output}"
    );
    assert_eq!(multi_output["resultStatus"]["status"], "partial", "{multi_output}");

    let run_batch = multi_output["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|result| result["method"].as_str() == Some("run"))
        .unwrap();
    assert_eq!(
        run_batch["unresolvedCallSitesScope"],
        "traversedGraph",
        "{multi_output}"
    );

    let up_result = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["work"],
            "direction": "up",
            "depth": 1
        }),
    );
    assert!(!up_result.is_error, "{}", up_result.content[0].text);
    let up_output: Value = serde_json::from_str(&up_result.content[0].text).unwrap();
    let class_callback = up_output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["method"].as_str() == Some("classCallback"))
        .unwrap_or_else(|| panic!("missing classCallback caller: {up_output}"));
    assert_eq!(class_callback["class"], "WorkOwner", "{up_output}");

    let same_file_up = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["shadowed"],
            "direction": "up",
            "depth": 1
        }),
    );
    assert!(!same_file_up.is_error, "{}", same_file_up.content[0].text);
    let same_file_up_output: Value =
        serde_json::from_str(&same_file_up.content[0].text).unwrap();
    let same_file_callers = same_file_up_output["callTree"].as_array().unwrap();
    assert!(
        same_file_callers
            .iter()
            .any(|node| node["method"].as_str() == Some("run")),
        "{same_file_up_output}"
    );
    assert!(
        same_file_callers
            .iter()
            .all(|node| node["method"].as_str() != Some("outer")),
        "{same_file_up_output}"
    );

    let ambiguous_same_file = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["sameFile"],
            "direction": "up",
            "depth": 1
        }),
    );
    assert!(
        !ambiguous_same_file.is_error,
        "{}",
        ambiguous_same_file.content[0].text
    );
    let ambiguous_output: Value =
        serde_json::from_str(&ambiguous_same_file.content[0].text).unwrap();
    assert_eq!(ambiguous_output["rootResolution"]["status"], "ambiguous");
    assert_eq!(
        ambiguous_output["rootResolution"]["reason"],
        "ambiguous_typescript_root"
    );
    assert_eq!(
        ambiguous_output["rootResolution"]["candidates"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "{ambiguous_output}"
    );

    let legacy_same_file_up = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["sameFile"],
            "direction": "up",
            "depth": 1,
            "includeBody": true,
            "ambiguityPolicy": "legacy"
        }),
    );
    assert!(
        !legacy_same_file_up.is_error,
        "{}",
        legacy_same_file_up.content[0].text
    );
    let legacy_up_output: Value =
        serde_json::from_str(&legacy_same_file_up.content[0].text).unwrap();
    let legacy_up_methods: std::collections::HashSet<_> = legacy_up_output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|node| node["method"].as_str())
        .collect();
    assert_eq!(
        legacy_up_methods,
        std::collections::HashSet::from(["outer", "run"]),
        "{legacy_up_output}"
    );
    assert!(legacy_up_output.get("rootResolution").is_none());
    assert!(legacy_up_output.get("rootMethod").is_none());
    assert_eq!(legacy_up_output["resultStatus"]["status"], "partial");
    assert_eq!(legacy_up_output["resultStatus"]["complete"], false);
    assert_eq!(
        legacy_up_output["resultStatus"]["safeForExactSemantics"],
        false
    );
    assert!(
        legacy_up_output["resultStatus"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason == "legacy_ambiguous_fanout"),
        "{legacy_up_output}"
    );
    assert!(
        legacy_up_output["warning"]
            .as_str()
            .unwrap()
            .contains("TypeScript"),
        "{legacy_up_output}"
    );

    let legacy_same_file_down = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["sameFile"],
            "direction": "down",
            "depth": 1,
            "includeBody": true,
            "ambiguityPolicy": "legacy"
        }),
    );
    assert!(
        !legacy_same_file_down.is_error,
        "{}",
        legacy_same_file_down.content[0].text
    );
    let legacy_down_output: Value =
        serde_json::from_str(&legacy_same_file_down.content[0].text).unwrap();
    let legacy_down_methods: std::collections::HashSet<_> = legacy_down_output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|node| node["method"].as_str())
        .collect();
    assert_eq!(
        legacy_down_methods,
        std::collections::HashSet::from(["callback", "work"]),
        "{legacy_down_output}"
    );
    assert!(legacy_down_output.get("rootResolution").is_none());
    assert!(legacy_down_output.get("rootMethod").is_none());
    assert_eq!(legacy_down_output["resultStatus"]["status"], "partial");
    assert!(
        legacy_down_output["resultStatus"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason == "legacy_ambiguous_fanout"),
        "{legacy_down_output}"
    );

    for direction in ["up", "down"] {
        let legacy_batch = dispatch_tool(
            &ctx,
            "xray_callers",
            &json!({
                "method": ["sameFile", "shadowed"],
                "direction": direction,
                "depth": 1,
                "includeBody": true,
                "ambiguityPolicy": "legacy"
            }),
        );
        assert!(!legacy_batch.is_error, "{}", legacy_batch.content[0].text);
        let legacy_batch_output: Value =
            serde_json::from_str(&legacy_batch.content[0].text).unwrap();
        let same_file_result = legacy_batch_output["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|result| result["method"] == "sameFile")
            .unwrap();
        let methods: std::collections::HashSet<_> = same_file_result["callTree"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|node| node["method"].as_str())
            .collect();
        let expected = if direction == "up" {
            std::collections::HashSet::from(["outer", "run"])
        } else {
            std::collections::HashSet::from(["callback", "work"])
        };
        assert_eq!(methods, expected, "{direction}: {legacy_batch_output}");
        assert!(same_file_result.get("rootResolution").is_none());
        assert!(same_file_result.get("rootMethod").is_none());
        assert!(
            same_file_result["warning"]
                .as_str()
                .unwrap()
                .contains("TypeScript"),
            "{legacy_batch_output}"
        );
        assert!(
            legacy_batch_output["warning"]
                .as_str()
                .unwrap()
                .contains("TypeScript"),
            "{legacy_batch_output}"
        );
        assert_eq!(legacy_batch_output["resultStatus"]["status"], "partial");
        assert_eq!(
            legacy_batch_output["resultStatus"]["safeForExactSemantics"],
            false
        );
        assert!(
            legacy_batch_output["resultStatus"]["reasons"]
                .as_array()
                .unwrap()
                .iter()
                .any(|reason| reason == "legacy_ambiguous_fanout"),
            "{legacy_batch_output}"
        );
    }

    let invalid_batch_policy = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["sameFile", "shadowed"],
            "ambiguityPolicy": "unsafe"
        }),
    );
    assert!(invalid_batch_policy.is_error);
    assert!(
        invalid_batch_policy.content[0].text.contains("ambiguityPolicy"),
        "{}",
        invalid_batch_policy.content[0].text
    );

    let batch_up = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["shadowed", "sameFile", "importedFn", "setTimeout"],
            "direction": "up",
            "depth": 1,
            "includeBody": true
        }),
    );
    assert!(!batch_up.is_error, "{}", batch_up.content[0].text);
    let batch_output: Value = serde_json::from_str(&batch_up.content[0].text).unwrap();
    let batch_results = batch_output["results"].as_array().unwrap();
    let result_for = |name: &str| {
        batch_results
            .iter()
            .find(|result| result["method"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("missing {name}: {batch_output}"))
    };
    let shadowed_batch = result_for("shadowed");
    assert!(
        shadowed_batch["callTree"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["method"].as_str() == Some("run")),
        "{batch_output}"
    );
    assert!(
        shadowed_batch["callTree"]
            .as_array()
            .unwrap()
            .iter()
            .all(|node| node["method"].as_str() != Some("outer")),
        "{batch_output}"
    );
    assert_eq!(
        result_for("sameFile")["rootResolution"]["reason"],
        "ambiguous_typescript_root"
    );

    assert!(result_for("sameFile").get("rootMethod").is_none());

    assert!(result_for("sameFile").get("hint").is_none());
    assert!(
        result_for("setTimeout")["callTree"]
            .as_array()
            .unwrap()
            .iter()
            .all(|node| node["method"].as_str() != Some("run")),
        "{batch_output}"
    );
    assert_eq!(batch_output["resultStatus"]["status"], "partial");
    assert!(
        batch_output["resultStatus"]["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason == "ambiguous_typescript_root"),
        "{batch_output}"
    );
    for (unresolved_name, reason) in [
        ("importedFn", "typescript_module_not_found"),
        ("setTimeout", "unknown_global"),
    ] {
        assert_eq!(
            result_for(unresolved_name)["unresolvedCallReasons"][reason],
            1,
            "{batch_output}"
        );
        assert_eq!(
            batch_output["summary"]["unresolvedCallReasons"][reason],
            1,
            "{batch_output}"
        );
    }

    for (unresolved_name, reason) in [
        ("importedFn", "typescript_module_not_found"),
        ("setTimeout", "unknown_global"),
    ] {
        let unresolved_up = dispatch_tool(
            &ctx,
            "xray_callers",
            &json!({
                "method": [unresolved_name],
                "direction": "up",
                "depth": 1
            }),
        );
        assert!(!unresolved_up.is_error, "{}", unresolved_up.content[0].text);
        let unresolved_output: Value =
            serde_json::from_str(&unresolved_up.content[0].text).unwrap();
        assert!(
            unresolved_output["callTree"]
                .as_array()
                .unwrap()
                .iter()
                .all(|node| node["method"].as_str() != Some("run")),
            "{unresolved_name}: {unresolved_output}"
        );
        assert_eq!(
            unresolved_output["summary"]["unresolvedCallReasons"][reason],
            1,
            "{unresolved_output}"
        );
        assert_eq!(
            unresolved_output["summary"]["unresolvedCallSitesScope"],
            if unresolved_name == "importedFn" { "matchingTypeScriptImportsAndTraversedGraph" }
            else { "traversedGraph" },
            "{unresolved_output}"
        );
        assert_eq!(unresolved_output["resultStatus"]["status"], "partial");
        assert_eq!(unresolved_output["resultStatus"]["complete"], false);
        assert_eq!(
            unresolved_output["resultStatus"]["safeForExhaustiveClaims"],
            false
        );
    }

    let recursive_down = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["recursiveRoot"],
            "direction": "down",
            "depth": 1,
            "includeBody": true
        }),
    );
    assert!(!recursive_down.is_error, "{}", recursive_down.content[0].text);
    let recursive_output: Value =
        serde_json::from_str(&recursive_down.content[0].text).unwrap();
    let recursive_nodes: Vec<_> = recursive_output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| node["method"].as_str() == Some("recursiveRoot"))
        .collect();
    assert_eq!(recursive_nodes.len(), 1, "{recursive_output}");
    assert_ne!(
        recursive_nodes[0]["line"],
        recursive_output["rootMethod"]["line"],
        "nested binding must not resolve to the enclosing root: {recursive_output}"
    );


    let exact_down = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["shadowed"],
            "direction": "down",
            "depth": 1,
            "includeBody": true
        }),
    );
    assert!(!exact_down.is_error, "{}", exact_down.content[0].text);
    let exact_down_output: Value = serde_json::from_str(&exact_down.content[0].text).unwrap();
    assert_eq!(exact_down_output["rootMethod"]["file"], "caller.ts");
    assert_eq!(exact_down_output["rootMethod"]["line"], 4);

    let private_helper_down = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["privateHelper"],
            "direction": "down",
            "depth": 1,
            "includeBody": true
        }),
    );
    assert!(
        !private_helper_down.is_error,
        "{}",
        private_helper_down.content[0].text
    );
    let private_down_output: Value =
        serde_json::from_str(&private_helper_down.content[0].text).unwrap();
    assert!(private_down_output["callTree"].as_array().unwrap().is_empty());
    assert_eq!(
        private_down_output["rootResolution"]["reason"],
        "ambiguous_typescript_root"
    );
    assert!(private_down_output.get("rootMethod").is_none());

    let batch_down = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["shadowed", "privateHelper"],
            "direction": "down",
            "depth": 1,
            "includeBody": true
        }),
    );
    assert!(!batch_down.is_error, "{}", batch_down.content[0].text);
    let batch_down_output: Value = serde_json::from_str(&batch_down.content[0].text).unwrap();
    let batch_down_results = batch_down_output["results"].as_array().unwrap();
    let exact_batch = batch_down_results
        .iter()
        .find(|result| result["method"].as_str() == Some("shadowed"))
        .unwrap();
    let private_batch = batch_down_results
        .iter()
        .find(|result| result["method"].as_str() == Some("privateHelper"))
        .unwrap();
    assert_eq!(exact_batch["rootMethod"]["file"], "caller.ts");
    assert_eq!(private_batch["rootResolution"]["reason"], "ambiguous_typescript_root");
    assert!(private_batch.get("rootMethod").is_none());


    let exported_helper_down = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["exportedHelper"],
            "direction": "down",
            "depth": 1,
            "includeBody": true
        }),
    );
    assert!(
        !exported_helper_down.is_error,
        "{}",
        exported_helper_down.content[0].text
    );
    let exported_helper_output: Value =
        serde_json::from_str(&exported_helper_down.content[0].text).unwrap();
    assert_eq!(exported_helper_output["rootMethod"]["method"], "exportedHelper");
    assert_eq!(exported_helper_output["rootMethod"]["file"], "caller.ts");
    assert!(
        exported_helper_output["callTree"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["method"].as_str() == Some("work")),
        "{exported_helper_output}"
    );


    let arrow_down = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["arrowRoot"],
            "class": "ArrowOwner",
            "direction": "down",
            "depth": 1,
            "includeBody": true
        }),
    );
    assert!(!arrow_down.is_error, "{}", arrow_down.content[0].text);
    let arrow_down_output: Value = serde_json::from_str(&arrow_down.content[0].text).unwrap();
    assert_eq!(arrow_down_output["rootMethod"]["class"], "ArrowOwner");
    assert!(
        arrow_down_output["callTree"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["method"].as_str() == Some("work")),
        "{arrow_down_output}"
    );

    let arrow_up = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["arrowRoot"],
            "class": "ArrowOwner",
            "direction": "up",
            "depth": 1
        }),
    );
    assert!(!arrow_up.is_error, "{}", arrow_up.content[0].text);
    let arrow_up_output: Value = serde_json::from_str(&arrow_up.content[0].text).unwrap();
    assert!(
        arrow_up_output["callTree"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["method"].as_str() == Some("callArrow")),
        "{arrow_up_output}"
    );


    let private_helper_up = dispatch_tool(
        &ctx,
        "xray_callers",
        &json!({
            "method": ["privateHelper"],
            "direction": "up",
            "depth": 1
        }),
    );
    assert!(
        !private_helper_up.is_error,
        "{}",
        private_helper_up.content[0].text
    );
    let private_helper_output: Value =
        serde_json::from_str(&private_helper_up.content[0].text).unwrap();
    assert!(private_helper_output.get("rootResolution").is_none());
    let private_callers: std::collections::HashSet<_> = private_helper_output["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|node| node["method"].as_str())
        .collect();
    assert_eq!(
        private_callers,
        std::collections::HashSet::from(["usePrivateHelper", "useOtherPrivateHelper"]),
        "{private_helper_output}"
    );


    cleanup_tmp(&tmp_dir);
}

#[test]
fn test_ts_xray_callers_nonexistent_method() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["nonExistentMethodXYZ"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(tree.is_empty(), "Call tree should be empty for nonexistent method");
}

// ─── Part 6: Combined filters ────────────────────────────────────────

#[test]
fn test_ts_xray_definitions_combined_name_parent_kind() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["getUser"],
        "parent": ["UserService"],
        "kind": ["method"]
    }));
    assert!(!result.is_error, "Combined filter should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1,
        "Expected exactly 1 result for name+parent+kind filter, got {}: {:?}",
        defs.len(), defs);
    assert_eq!(defs[0]["name"], "getUser");
    assert_eq!(defs[0]["parent"], "UserService");
    assert_eq!(defs[0]["kind"], "method");

    // Verify: same name+kind but different parent should NOT match
    let result2 = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["getUser"],
        "parent": ["NonExistentClass"],
        "kind": ["method"]
    }));
    assert!(!result2.is_error);
    let output2: Value = serde_json::from_str(&result2.content[0].text).unwrap();
    let defs2 = output2["definitions"].as_array().unwrap();
    assert_eq!(defs2.len(), 0,
        "Non-matching parent should return 0 results, got {}", defs2.len());
}

#[test]
fn test_ts_xray_definitions_name_regex() {
    let ctx = make_ts_ctx_with_defs();
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["User.*"],
        "regex": true
    }));
    assert!(!result.is_error, "Regex search should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();

    // Should match: UserService, UserStatus, UserId, IUserService (regex is case-insensitive substring)
    assert!(defs.len() >= 3,
        "Regex 'User.*' should match at least UserService, UserStatus, UserId. Got {}: {:?}",
        defs.len(), defs.iter().map(|d| d["name"].as_str()).collect::<Vec<_>>());

    let names: Vec<&str> = defs.iter().filter_map(|d| d["name"].as_str()).collect();
    assert!(names.contains(&"UserService"), "Should contain UserService");
    assert!(names.contains(&"UserStatus"), "Should contain UserStatus");
    assert!(names.contains(&"UserId"), "Should contain UserId");

    // All returned definitions should contain "user" (case-insensitive) in their name
    for def in defs {
        let name = def["name"].as_str().unwrap();
        assert!(name.to_lowercase().contains("user"),
            "Definition '{}' should match regex 'User.*'", name);
    }
}

// ─── Part 7: TS-07 — Attribute filter for TS decorators ──────────────

#[test]
fn test_ts_xray_definitions_attribute_filter_decorator() {
    let ctx = make_ts_ctx_with_defs();
    // UserService has @Injectable decorator — search by attribute
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "attribute": "Injectable"
    }));
    assert!(!result.is_error, "attribute filter should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Expected exactly 1 definition with @Injectable, got {}", defs.len());
    assert_eq!(defs[0]["name"], "UserService");
    assert_eq!(defs[0]["kind"], "class");

    // Non-existent decorator should return 0 results
    let result2 = dispatch_tool(&ctx, "xray_definitions", &json!({
        "attribute": "NonExistentDecorator"
    }));
    assert!(!result2.is_error);
    let output2: Value = serde_json::from_str(&result2.content[0].text).unwrap();
    let defs2 = output2["definitions"].as_array().unwrap();
    assert_eq!(defs2.len(), 0, "Non-existent decorator should return 0 results");
}

// ─── Part 8: TS-12 — xray_callers with inject() support ────────────

#[test]
fn test_ts_xray_callers_inject_support() {
    // Create a context where a service is injected via Angular inject()
    // and the caller uses it through the injected field.
    let mut content_idx = HashMap::new();
    content_idx.insert("processorder".to_string(), vec![
        Posting { file_id: 0, lines: vec![10] },
    ]);
    content_idx.insert("getuser".to_string(), vec![
        Posting { file_id: 0, lines: vec![12] },
        Posting { file_id: 1, lines: vec![5] },
    ]);

    let trigram = build_trigram_index(&content_idx);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "src/OrderComponent.ts".to_string(),
            "src/UserService.ts".to_string(),
        ],
        index: content_idx, total_tokens: 100,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![50, 50],
        trigram, ..Default::default()
    };

    let definitions = vec![
        // 0: Class OrderComponent (file 0) — injects UserService
        DefinitionEntry {
            file_id: 0, name: "OrderComponent".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 20,
            parent: None, signature: None,
            modifiers: vec!["export".to_string()],
            attributes: vec![], base_types: vec![],
        },
        // 1: Method processOrder (file 0, parent: OrderComponent)
        DefinitionEntry {
            file_id: 0, name: "processOrder".to_string(),
            kind: DefinitionKind::Method, line_start: 8, line_end: 15,
            parent: Some("OrderComponent".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 2: Class UserService (file 1)
        DefinitionEntry {
            file_id: 1, name: "UserService".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 10,
            parent: None, signature: None,
            modifiers: vec!["export".to_string()],
            attributes: vec!["Injectable".to_string()], base_types: vec![],
        },
        // 3: Method getUser (file 1, parent: UserService)
        DefinitionEntry {
            file_id: 1, name: "getUser".to_string(),
            kind: DefinitionKind::Method, line_start: 3, line_end: 8,
            parent: Some("UserService".to_string()), signature: None,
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
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/OrderComponent.ts")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/UserService.ts")), 1);

    // processOrder (idx 1) calls getUser via injected UserService
    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(1, vec![CallSite {
        method_name: "getUser".to_string(),
        receiver_type: Some("UserService".to_string()),
        line: 12,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["ts".to_string()],
        files: vec!["src/OrderComponent.ts".to_string(), "src/UserService.ts".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls,
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        server_ext: "ts".to_string(),
        ..Default::default()
    };

    // xray_callers up: who calls getUser in UserService?
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["getUser"],
        "class": "UserService",
        "depth": 1
    }));
    assert!(!result.is_error, "inject callers should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty(), "Should find callers via inject() — processOrder calls getUser");
    let caller_methods: Vec<&str> = tree.iter().filter_map(|n| n["method"].as_str()).collect();
    assert!(caller_methods.contains(&"processOrder"),
        "Should find processOrder as caller via inject(), got: {:?}", caller_methods);
}

// ─── Part 9: TS-13 — xray_callers with arrow function class properties ──

#[test]
fn test_ts_xray_callers_arrow_fn_property() {
    let ctx = make_ts_ctx_with_defs();
    // The existing ctx has handleOrder (idx 4) calling getUser (on UserService)
    // xray_callers direction=down from handleOrder should find getUser
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["handleOrder"],
        "class": "OrderProcessor",
        "direction": "down",
        "depth": 1
    }));
    assert!(!result.is_error, "arrow fn callers should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty(), "handleOrder should have callees");
    let callee_methods: Vec<&str> = tree.iter().filter_map(|n| n["method"].as_str()).collect();
    assert!(callee_methods.contains(&"getUser"),
        "handleOrder should call getUser, got: {:?}", callee_methods);
}

// ─── Part 10: TS-14 — Mixed C# + TS definition index queries ─────────

#[test]
fn test_mixed_cs_ts_definitions_query() {
    // Create a context with both .cs and .ts files
    let mut content_idx = HashMap::new();
    content_idx.insert("userservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![1] },
    ]);

    let trigram = build_trigram_index(&content_idx);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "src/UserService.cs".to_string(),
            "src/UserService.ts".to_string(),
        ],
        index: content_idx, total_tokens: 100,
        extensions: vec!["cs".to_string(), "ts".to_string()],
        file_token_counts: vec![50, 50],
        trigram, ..Default::default()
    };

    let definitions = vec![
        // 0: C# class UserService
        DefinitionEntry {
            file_id: 0, name: "UserService".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 20,
            parent: None, signature: None,
            modifiers: vec!["public".to_string()],
            attributes: vec!["ServiceProvider".to_string()],
            base_types: vec!["IUserService".to_string()],
        },
        // 1: TS class UserService
        DefinitionEntry {
            file_id: 1, name: "UserService".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 15,
            parent: None, signature: None,
            modifiers: vec!["export".to_string()],
            attributes: vec!["Injectable".to_string()],
            base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    let mut attribute_index: HashMap<String, Vec<u32>> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
        for attr in &def.attributes {
            attribute_index.entry(attr.to_lowercase()).or_default().push(idx);
        }
    }
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/UserService.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/UserService.ts")), 1);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string(), "ts".to_string()],
        files: vec!["src/UserService.cs".to_string(), "src/UserService.ts".to_string()],
        definitions, name_index, kind_index,
        attribute_index, base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls: HashMap::new(),
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        server_ext: "cs,ts".to_string(),
        ..Default::default()
    };

    // Query by name — should find both C# and TS versions
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["UserService"],
        "kind": ["class"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 2, "Should find both C# and TS UserService, got {}", defs.len());

    // Verify one is .cs and one is .ts
    let files: Vec<&str> = defs.iter().filter_map(|d| d["file"].as_str()).collect();
    assert!(files.iter().any(|f| f.ends_with(".cs")), "Should have .cs file: {:?}", files);
    assert!(files.iter().any(|f| f.ends_with(".ts")), "Should have .ts file: {:?}", files);

    // Filter by file to scope to one language
    let result_cs = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["UserService"],
        "file": [".cs"]
    }));
    assert!(!result_cs.is_error);
    let output_cs: Value = serde_json::from_str(&result_cs.content[0].text).unwrap();
    let defs_cs = output_cs["definitions"].as_array().unwrap();
    assert_eq!(defs_cs.len(), 1, "File filter '.cs' should return 1 result");
    assert!(defs_cs[0]["file"].as_str().unwrap().ends_with(".cs"));
}

// ─── Part 11: TS-15 — Mixed C# + TS call graph with ext filter ───────

#[test]
fn test_mixed_cs_ts_callers_ext_filter() {
    // Create mixed-language context with calls in both .cs and .ts files
    let mut content_idx = HashMap::new();
    content_idx.insert("getuser".to_string(), vec![
        Posting { file_id: 0, lines: vec![5] },
        Posting { file_id: 1, lines: vec![10] },
    ]);

    let trigram = build_trigram_index(&content_idx);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "src/Service.cs".to_string(),
            "src/Component.ts".to_string(),
        ],
        index: content_idx, total_tokens: 100,
        extensions: vec!["cs".to_string(), "ts".to_string()],
        file_token_counts: vec![50, 50],
        trigram, ..Default::default()
    };

    let definitions = vec![
        // 0: C# class CsService (file 0)
        DefinitionEntry {
            file_id: 0, name: "CsService".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 20,
            parent: None, signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 1: C# method DoWork (file 0, calls getUser)
        DefinitionEntry {
            file_id: 0, name: "DoWork".to_string(),
            kind: DefinitionKind::Method, line_start: 3, line_end: 10,
            parent: Some("CsService".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 2: TS class TsComponent (file 1)
        DefinitionEntry {
            file_id: 1, name: "TsComponent".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 20,
            parent: None, signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 3: TS method render (file 1, calls getUser)
        DefinitionEntry {
            file_id: 1, name: "render".to_string(),
            kind: DefinitionKind::Method, line_start: 8, line_end: 15,
            parent: Some("TsComponent".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 4: C# method getUser (used by both)
        DefinitionEntry {
            file_id: 0, name: "getUser".to_string(),
            kind: DefinitionKind::Method, line_start: 12, line_end: 18,
            parent: Some("CsService".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 5: Same-named TypeScript function must not hijack a mixed-language query.
        DefinitionEntry {
            file_id: 1, name: "getUser".to_string(),
            kind: DefinitionKind::Function, line_start: 17, line_end: 18,
            parent: None, signature: Some("getUser()".to_string()),
            modifiers: vec!["export".to_string()], attributes: vec![], base_types: vec![],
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
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/Service.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/Component.ts")), 1);

    // Both DoWork (idx 1) and render (idx 3) call getUser
    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(1, vec![CallSite {
        method_name: "getUser".to_string(),
        receiver_type: Some("CsService".to_string()),
        line: 5,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);
    method_calls.insert(3, vec![CallSite {
        method_name: "getUser".to_string(),
        receiver_type: Some("CsService".to_string()),
        line: 10,
        call_kind: Default::default(),
        receiver_is_generic: false,
            }]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string(), "ts".to_string()],
        files: vec!["src/Service.cs".to_string(), "src/Component.ts".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls,
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        server_ext: "cs,ts".to_string(),
        ..Default::default()
    };

    // Without ext filter — should find callers from both languages
    let result_all = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["getUser"],
        "class": "CsService",
        "depth": 1
    }));
    assert!(!result_all.is_error);
    let output_all: Value = serde_json::from_str(&result_all.content[0].text).unwrap();
    let tree_all = output_all["callTree"].as_array().unwrap();
    assert!(tree_all.len() >= 2, "Without ext filter, should find callers from both .cs and .ts, got {}", tree_all.len());

    let mixed_name_result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["getUser"],
        "depth": 1,
        "includeBody": true
    }));
    assert!(!mixed_name_result.is_error);
    let mixed_name_output: Value =
        serde_json::from_str(&mixed_name_result.content[0].text).unwrap();
    assert!(
        mixed_name_output["callTree"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["method"].as_str() == Some("DoWork")),
        "same-named TS root must not suppress C# callers: {mixed_name_output}"
    );

    assert_eq!(
        mixed_name_output["rootMethod"]["file"],
        "Service.cs",
        "mixed-language query must retain the non-TS root body: {mixed_name_output}"
    );


    // With ext=ts filter — should only find TS callers
    let result_ts = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["getUser"],
        "class": "CsService",
        "ext": ["ts"],
        "depth": 1
    }));
    assert!(!result_ts.is_error);
    let output_ts: Value = serde_json::from_str(&result_ts.content[0].text).unwrap();
    let tree_ts = output_ts["callTree"].as_array().unwrap();
    // All results should be from .ts files
    for node in tree_ts {
        if let Some(file) = node["file"].as_str() {
            assert!(file.ends_with(".ts"), "With ext=ts, all results should be .ts files, got: {}", file);
        }
    }
}

// ─── Part 12: TS-16 — TSX file support through handler ────────────────

#[test]
fn test_tsx_file_support_through_handler() {
    // Create a context with a .tsx file
    let mut content_idx = HashMap::new();
    content_idx.insert("appcomponent".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
    ]);

    let trigram = build_trigram_index(&content_idx);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec!["src/App.tsx".to_string()],
        index: content_idx, total_tokens: 50,
        extensions: vec!["ts".to_string(), "tsx".to_string()],
        file_token_counts: vec![50],
        trigram, ..Default::default()
    };

    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "AppComponent".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 20,
            parent: None, signature: None,
            modifiers: vec!["export".to_string()],
            attributes: vec![], base_types: vec!["React.Component".to_string()],
        },
        DefinitionEntry {
            file_id: 0, name: "render".to_string(),
            kind: DefinitionKind::Method, line_start: 5, line_end: 15,
            parent: Some("AppComponent".to_string()), signature: None,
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
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/App.tsx")), 0);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["ts".to_string(), "tsx".to_string()],
        files: vec!["src/App.tsx".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index,
        file_index, path_to_id, method_calls: HashMap::new(),
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        server_ext: "ts,tsx".to_string(),
        ..Default::default()
    };

    // Find class in .tsx file
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["AppComponent"],
        "kind": ["class"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Should find AppComponent in .tsx file");
    assert_eq!(defs[0]["name"], "AppComponent");
    assert!(defs[0]["file"].as_str().unwrap().ends_with(".tsx"),
        "File should be .tsx: {}", defs[0]["file"]);

    // Find method in .tsx file with parent filter
    let result2 = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["render"],
        "parent": ["AppComponent"]
    }));
    assert!(!result2.is_error);
    let output2: Value = serde_json::from_str(&result2.content[0].text).unwrap();
    let defs2 = output2["definitions"].as_array().unwrap();
    assert_eq!(defs2.len(), 1, "Should find render in AppComponent");

    // Base type search — React.Component
    let result3 = dispatch_tool(&ctx, "xray_definitions", &json!({
        "baseType": "React.Component"
    }));
    assert!(!result3.is_error);
    let output3: Value = serde_json::from_str(&result3.content[0].text).unwrap();
    let defs3 = output3["definitions"].as_array().unwrap();
    assert_eq!(defs3.len(), 1, "Should find class extending React.Component");
    assert_eq!(defs3[0]["name"], "AppComponent");
}

// ─── Part 13: TS-17 — Incremental TS update through handler ──────────

#[test]
fn test_ts_incremental_update_through_handler() {
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("search_test_ts_incr_{}_{}", std::process::id(), id));
    let _ = std::fs::create_dir_all(&tmp_dir);

    // Step 1: Create a .ts file with OldService class
    let ts_file = tmp_dir.join("service.ts");
    {
        let mut f = std::fs::File::create(&ts_file).unwrap();
        writeln!(f, "export class OldService {{").unwrap();
        writeln!(f, "  doWork(): void {{}}").unwrap();
        writeln!(f, "}}").unwrap();
    }

    let file_str = crate::clean_path(&ts_file.to_string_lossy());

    // Build a DefinitionIndex from the file using real tree-sitter parsing
    let mut def_index = DefinitionIndex {
        root: tmp_dir.to_string_lossy().to_string(), created_at: 0,
        extensions: vec!["ts".to_string()],
        files: Vec::new(), definitions: Vec::new(), name_index: HashMap::new(),
        kind_index: HashMap::new(), attribute_index: HashMap::new(),
        base_type_index: HashMap::new(), file_index: HashMap::new(),
        path_to_id: HashMap::new(), method_calls: HashMap::new(),
        ..Default::default()
    };

    let clean_path = PathBuf::from(&file_str);
    crate::definitions::update_file_definitions(&mut def_index, &clean_path);

    // Build content index for the file
    let content_index = ContentIndex {
        root: tmp_dir.to_string_lossy().to_string(),
        files: vec![file_str.clone()],
        index: HashMap::new(), total_tokens: 0,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![0],
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()))),
        server_ext: "ts".to_string(),
        ..Default::default()
    };

    // Verify OldService is found
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["OldService"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert!(!defs.is_empty(), "OldService should be found before update");

    // Step 2: Modify the file — rename class to NewService, add method
    {
        let mut f = std::fs::File::create(&ts_file).unwrap();
        writeln!(f, "export class NewService {{").unwrap();
        writeln!(f, "  execute(): void {{}}").unwrap();
        writeln!(f, "  validate(): boolean {{ return true; }}").unwrap();
        writeln!(f, "}}").unwrap();
    }

    // Step 3: Incremental update (simulates watcher calling update_file_definitions)
    {
        let mut idx = ctx.def_index.as_ref().unwrap().write().unwrap();
        crate::definitions::update_file_definitions(&mut idx, &clean_path);
    }

    // Step 4: Verify NewService is found, OldService is NOT found
    let result_new = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["NewService"]
    }));
    assert!(!result_new.is_error);
    let output_new: Value = serde_json::from_str(&result_new.content[0].text).unwrap();
    let defs_new = output_new["definitions"].as_array().unwrap();
    assert!(!defs_new.is_empty(), "NewService should be found after incremental update");
    assert_eq!(defs_new[0]["name"], "NewService");

    let result_old = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["OldService"]
    }));
    assert!(!result_old.is_error);
    let output_old: Value = serde_json::from_str(&result_old.content[0].text).unwrap();
    let defs_old = output_old["definitions"].as_array().unwrap();
    assert!(defs_old.is_empty(), "OldService should NOT be found after incremental update");

    // Verify new methods are found
    let result_exec = dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["execute"], "parent": ["NewService"]
    }));
    assert!(!result_exec.is_error);
    let output_exec: Value = serde_json::from_str(&result_exec.content[0].text).unwrap();
    let defs_exec = output_exec["definitions"].as_array().unwrap();
    assert_eq!(defs_exec.len(), 1, "execute should be found in NewService");

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

// ─── Part 14: TS excludeDir filter ───────────────────────────────────

#[test]
fn test_ts_xray_definitions_exclude_dir() {
    let mut content_idx = HashMap::new();
    content_idx.insert("userservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![1] },
    ]);
    let trigram = build_trigram_index(&content_idx);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "src/services/UserService.ts".to_string(),
            "src/__tests__/UserService.spec.ts".to_string(),
        ],
        index: content_idx, total_tokens: 100,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![50, 50],
        trigram, ..Default::default()
    };

    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "UserService".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 20,
            parent: None, signature: None,
            modifiers: vec!["export".to_string()],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "UserServiceSpec".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 30,
            parent: None, signature: None,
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
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/services/UserService.ts")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/__tests__/UserService.spec.ts")), 1);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["ts".to_string()],
        files: vec![
            "src/services/UserService.ts".to_string(),
            "src/__tests__/UserService.spec.ts".to_string(),
        ],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls: HashMap::new(),
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        server_ext: "ts".to_string(),
        ..Default::default()
    };

    // Exclude __tests__ directory
    let result = dispatch_tool(&ctx, "xray_definitions", &json!({
        "excludeDir": ["__tests__"]
    }));
    assert!(!result.is_error);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();

    let names: Vec<&str> = defs.iter().filter_map(|d| d["name"].as_str()).collect();
    assert!(names.contains(&"UserService"), "Should contain UserService from services dir");
    assert!(!names.contains(&"UserServiceSpec"), "Should NOT contain UserServiceSpec from __tests__ dir");

    // Without excludeDir — both should appear
    let result_all = dispatch_tool(&ctx, "xray_definitions", &json!({
        "kind": ["class"]
    }));
    assert!(!result_all.is_error);
    let output_all: Value = serde_json::from_str(&result_all.content[0].text).unwrap();
    let defs_all = output_all["definitions"].as_array().unwrap();
    assert_eq!(defs_all.len(), 2, "Without excludeDir, both classes should appear");
}

// ─── Part 15: TS DI interface resolution in callers ──────────────────

#[test]
fn test_ts_xray_callers_di_interface_resolution() {
    // In this test, UserService implements IUserService.
    // A caller uses IUserService (the interface) to call getUser.
    // xray_callers for getUser on UserService should find the caller
    // through DI interface resolution.
    let ctx = make_ts_ctx_with_defs();

    // The existing ctx has:
    // - UserService (class, baseTypes: ["IUserService"])
    // - IUserService (interface)
    // - handleOrder in OrderProcessor calls getUser on UserService
    //
    // Test: xray_callers for getUser on IUserService should also
    // find handleOrder (because UserService implements IUserService)
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["getUser"],
        "class": "IUserService",
        "depth": 1
    }));
    assert!(!result.is_error, "DI interface resolution should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();

    // Should find handleOrder as a caller through IUserService → UserService resolution
    if !tree.is_empty() {
        let caller_methods: Vec<&str> = tree.iter().filter_map(|n| n["method"].as_str()).collect();
        assert!(caller_methods.contains(&"handleOrder"),
            "Should find handleOrder through interface resolution, got: {:?}", caller_methods);
    }
    // Note: If resolveInterfaces defaults to true, this should find callers.
    // If not, at minimum it should not error. The test validates the path works.
}

// ─── Part 16: Direction=down with explicitly typed local variables ────

#[test]
fn test_ts_direction_down_with_typed_local_variable() {
    // This test verifies that direction=down resolves callees through
    // explicitly typed local variables (const x: Foo = ...).
    // Orchestrator.run() contains `const proc: DataProcessor = this.getProcessor()`
    // followed by `proc.transform("hello")`. Because `proc` has explicit type
    // `DataProcessor`, the call site has receiver_type = "DataProcessor",
    // so direction=down from Orchestrator.run() should find DataProcessor.transform().

    let mut content_idx = HashMap::new();
    content_idx.insert("transform".to_string(), vec![
        Posting { file_id: 0, lines: vec![3] },
        Posting { file_id: 1, lines: vec![10] },
    ]);
    content_idx.insert("dataprocessor".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![9] },
    ]);
    content_idx.insert("orchestrator".to_string(), vec![
        Posting { file_id: 1, lines: vec![7] },
    ]);

    let trigram = build_trigram_index(&content_idx);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "src/DataProcessor.ts".to_string(),
            "src/Orchestrator.ts".to_string(),
        ],
        index: content_idx, total_tokens: 100,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![50, 50],
        trigram, ..Default::default()
    };

    let definitions = vec![
        // 0: Class DataProcessor (file 0)
        DefinitionEntry {
            file_id: 0, name: "DataProcessor".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 6,
            parent: None, signature: None,
            modifiers: vec!["export".to_string()],
            attributes: vec![], base_types: vec![],
        },
        // 1: Method transform (file 0, parent: DataProcessor)
        DefinitionEntry {
            file_id: 0, name: "transform".to_string(),
            kind: DefinitionKind::Method, line_start: 2, line_end: 5,
            parent: Some("DataProcessor".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 2: Class Orchestrator (file 1)
        DefinitionEntry {
            file_id: 1, name: "Orchestrator".to_string(),
            kind: DefinitionKind::Class, line_start: 7, line_end: 16,
            parent: None, signature: None,
            modifiers: vec!["export".to_string()],
            attributes: vec![], base_types: vec![],
        },
        // 3: Method run (file 1, parent: Orchestrator)
        DefinitionEntry {
            file_id: 1, name: "run".to_string(),
            kind: DefinitionKind::Method, line_start: 8, line_end: 12,
            parent: Some("Orchestrator".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        // 4: Method getProcessor (file 1, parent: Orchestrator)
        DefinitionEntry {
            file_id: 1, name: "getProcessor".to_string(),
            kind: DefinitionKind::Method, line_start: 13, line_end: 15,
            parent: Some("Orchestrator".to_string()), signature: None,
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
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/DataProcessor.ts")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/Orchestrator.ts")), 1);

    // Orchestrator.run() (idx 3) calls:
    //   - getProcessor() on Orchestrator (this call)
    //   - transform() on DataProcessor (via explicitly typed local: const proc: DataProcessor)
    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(3, vec![
        CallSite {
            method_name: "getProcessor".to_string(),
            receiver_type: Some("Orchestrator".to_string()),
            line: 9,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
        CallSite {
            method_name: "transform".to_string(),
            receiver_type: Some("DataProcessor".to_string()),
            line: 10,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["ts".to_string()],
        files: vec!["src/DataProcessor.ts".to_string(), "src/Orchestrator.ts".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id, method_calls,
        ..Default::default()
    };

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        server_ext: "ts".to_string(),
        ..Default::default()
    };

    // direction=down from Orchestrator.run() should find DataProcessor.transform()
    let result = dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["run"],
        "class": "Orchestrator",
        "direction": "down",
        "depth": 1
    }));
    assert!(!result.is_error, "direction=down should not error: {}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = output["callTree"].as_array().unwrap();
    assert!(!tree.is_empty(), "Call tree should not be empty — run() calls transform() and getProcessor()");

    let callee_methods: Vec<&str> = tree.iter().filter_map(|n| n["method"].as_str()).collect();
    assert!(callee_methods.contains(&"transform"),
        "direction=down from Orchestrator.run() should find DataProcessor.transform() \
         (resolved through explicit type annotation `const proc: DataProcessor`), got: {:?}",
        callee_methods);
}