use super::*;
use crate::definitions::{
    CallSite, CallSiteKind, DefinitionEntry, DefinitionIndex, DefinitionKind,
};
use std::collections::HashMap;

#[test]
fn test_reserve_graph_node_exact_fit_and_overflow_boundary() {
    for (start, cap) in [(0, 0), (0, 2), (usize::MAX - 1, usize::MAX)] {
        let count = AtomicUsize::new(start);
        let mut limit_hit = false;
        for expected in start..cap {
            assert!(try_reserve_graph_node(&count, cap, &mut limit_hit));
            assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), expected + 1);
            assert!(!limit_hit);
        }
        assert!(!try_reserve_graph_node(&count, cap, &mut limit_hit));
        assert!(limit_hit);
        assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), cap);
    }
}

#[test]
fn test_reserve_graph_node_concurrent_budget() {
    let count = AtomicUsize::new(0);
    let cap = 100;
    let reserved = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8).map(|_| {
            scope.spawn(|| {
                let mut successes = 0;
                let mut limit_hit = false;
                while try_reserve_graph_node(&count, cap, &mut limit_hit) {
                    successes += 1;
                    assert!(!limit_hit);
                }
                assert!(limit_hit);
                successes
            })
        }).collect();
        handles.into_iter().map(|handle| handle.join().unwrap()).sum::<usize>()
    });
    assert_eq!(reserved, cap);
    assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), cap);
}

#[test]
fn test_unresolved_status_preserves_existing_resolution_uncertainty() {
    let mut output = json!({ "summary": {} });
    let mut result_status = json!({
        "status": "partial",
        "complete": false,
        "safeForExhaustiveClaims": false,
        "totalKnown": false,
        "reasons": ["ambiguous_overload"],
        "resolutionCompleteness": {
            "exact": false,
            "allCallsResolved": false,
            "allStaticTargetsUnique": false,
        }
    });
    let unresolved = std::collections::BTreeMap::from([(
        "unknown_global".to_string(),
        2,
    )]);

    attach_unresolved_call_status(&mut output, &mut result_status, &unresolved);

    assert_eq!(output["summary"]["unresolvedCallSites"], 2);
    assert_eq!(output["summary"]["unresolvedCallSitesScope"], "traversedGraph");
    assert_eq!(result_status["resolutionCompleteness"]["exact"], false);
    assert_eq!(
        result_status["resolutionCompleteness"]["allStaticTargetsUnique"],
        false
    );
    assert_eq!(
        result_status["resolutionCompleteness"]["allCallsResolved"],
        false
    );
}


/// Helper: build a minimal DefinitionIndex with given definitions and method_calls.
fn make_def_index(
    definitions: Vec<DefinitionEntry>,
    method_calls: HashMap<u32, Vec<CallSite>>,
) -> DefinitionIndex {
    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();

    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }

    DefinitionIndex {
        root: ".".to_string(),
        created_at: 0,
        extensions: vec!["ts".to_string()],
        files: vec!["src/OrderController.ts".to_string(), "src/OrderValidator.ts".to_string()],
        definitions,
        name_index,
        kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index,
        path_to_id: HashMap::new(),
        method_calls,
        ..Default::default()
    }
}

/// Helper: create a DefinitionEntry for a class.
fn class_def(file_id: u32, name: &str, base_types: Vec<&str>) -> DefinitionEntry {
    DefinitionEntry {
        file_id,
        name: name.to_string(),
        kind: DefinitionKind::Class,
        line_start: 1,
        line_end: 100,
        parent: None,
        signature: None,
        modifiers: vec![],
        attributes: vec![],
        base_types: base_types.into_iter().map(|s| s.to_string()).collect(),
    }
}

fn angular_class_def(file_id: u32, name: &str, selector: &str) -> DefinitionEntry {
    let mut def = class_def(file_id, name, vec![]);
    def.attributes = vec![format!("Component({{selector: '{}', template: '<div></div>'}})", selector)];
    def
}

/// Helper: create a DefinitionEntry for a method inside a class.
fn method_def(file_id: u32, name: &str, parent: &str, line_start: u32, line_end: u32) -> DefinitionEntry {
    DefinitionEntry {
        file_id,
        name: name.to_string(),
        kind: DefinitionKind::Method,
        line_start,
        line_end,
        parent: Some(parent.to_string()),
        signature: None,
        modifiers: vec![],
        attributes: vec![],
        base_types: vec![],
    }
}

// ─── Test 1: Direct receiver match ──────────────────────────────

#[test]
fn test_verify_call_site_target_direct_match() {
    // OrderController.processOrder() calls validator.validate() at line 25
    // receiver_type = "OrderValidator"
    let definitions = vec![
        class_def(0, "OrderController", vec![]),              // idx 0
        method_def(0, "processOrder", "OrderController", 20, 40), // idx 1
        class_def(1, "OrderValidator", vec![]),                // idx 2
        method_def(1, "validate", "OrderValidator", 10, 30),  // idx 3
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "validate".to_string(),
            receiver_type: Some("OrderValidator".to_string()),
            line: 25,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // caller_di=1 (processOrder), call_line=25, method="validate", target="OrderValidator"
    assert!(verify_call_site_target(&def_idx, 1, 25, "validate", Some("OrderValidator"), None));
}

// ─── Test 2: Different receiver → should reject ─────────────────

#[test]
fn test_verify_call_site_target_different_receiver() {
    // OrderController.processOrder() calls path.resolve() at line 25
    // receiver_type = "Path" — target is "DependencyTask", should NOT match
    let definitions = vec![
        class_def(0, "OrderController", vec![]),              // idx 0
        method_def(0, "processOrder", "OrderController", 20, 40), // idx 1
        class_def(1, "DependencyTask", vec![]),               // idx 2
        method_def(1, "resolve", "DependencyTask", 10, 30),  // idx 3
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "resolve".to_string(),
            receiver_type: Some("Path".to_string()),
            line: 25,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // receiver is "Path" but target class is "DependencyTask" — should return false
    assert!(!verify_call_site_target(&def_idx, 1, 25, "resolve", Some("DependencyTask"), None));
}

// ─── Test 3: No receiver, same class (implicit this) ────────────

#[test]
fn test_verify_call_site_target_no_receiver_same_class() {
    // OrderValidator.check() calls this.validate() at line 55
    // receiver_type = None (implicit this), caller is in OrderValidator
    let definitions = vec![
        class_def(1, "OrderValidator", vec![]),                // idx 0
        method_def(1, "check", "OrderValidator", 50, 70),     // idx 1
        method_def(1, "validate", "OrderValidator", 10, 30),  // idx 2
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "validate".to_string(),
            receiver_type: None,
            line: 55,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // caller is in OrderValidator, target is OrderValidator, no receiver → true
    assert!(verify_call_site_target(&def_idx, 1, 55, "validate", Some("OrderValidator"), None));
}

// ─── Test 4: No receiver, different class ───────────────────────

#[test]
fn test_verify_call_site_target_no_receiver_different_class() {
    // OrderController.processOrder() calls validate() at line 25
    // receiver_type = None, caller is in OrderController, target is OrderValidator
    let definitions = vec![
        class_def(0, "OrderController", vec![]),              // idx 0
        method_def(0, "processOrder", "OrderController", 20, 40), // idx 1
        class_def(1, "OrderValidator", vec![]),                // idx 2
        method_def(1, "validate", "OrderValidator", 10, 30),  // idx 3
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "validate".to_string(),
            receiver_type: None,
            line: 25,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // caller is in OrderController, target is OrderValidator, no receiver → false
    assert!(!verify_call_site_target(&def_idx, 1, 25, "validate", Some("OrderValidator"), None));
}

// ─── Test 5: No target class → always accept ────────────────────

#[test]
fn test_verify_call_site_target_no_target_class() {
    let definitions = vec![
        class_def(0, "OrderController", vec![]),              // idx 0
        method_def(0, "processOrder", "OrderController", 20, 40), // idx 1
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "validate".to_string(),
            receiver_type: Some("SomeRandomClass".to_string()),
            line: 25,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // target_class = None → should always return true (no filtering)
    assert!(verify_call_site_target(&def_idx, 1, 25, "validate", None, None));
}

// ─── Test 6: No call-site data → graceful fallback (true) ───────

#[test]
fn test_verify_call_site_target_no_call_site_data() {
    let definitions = vec![
        class_def(0, "OrderController", vec![]),              // idx 0
        method_def(0, "processOrder", "OrderController", 20, 40), // idx 1
    ];

    // Empty method_calls — no call-site data for any method
    let method_calls = HashMap::new();

    let def_idx = make_def_index(definitions, method_calls);

    // No call-site data → rejection (parser covers all patterns now)
    assert!(!verify_call_site_target(&def_idx, 1, 25, "validate", Some("OrderValidator"), None));
}

// ─── Test 7: Interface match (IOrderValidator → OrderValidator) ─

#[test]
fn test_verify_call_site_target_interface_match() {
    // OrderController.processOrder() calls validator.validate() at line 25
    // receiver_type = "IOrderValidator", target_class = "OrderValidator"
    // Should match via interface I-prefix convention
    let definitions = vec![
        class_def(0, "OrderController", vec![]),              // idx 0
        method_def(0, "processOrder", "OrderController", 20, 40), // idx 1
        class_def(1, "OrderValidator", vec!["IOrderValidator"]), // idx 2
        method_def(1, "validate", "OrderValidator", 10, 30),  // idx 3
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "validate".to_string(),
            receiver_type: Some("IOrderValidator".to_string()),
            line: 25,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // receiver is "IOrderValidator", target is "OrderValidator" → should match via I-prefix
    assert!(verify_call_site_target(&def_idx, 1, 25, "validate", Some("OrderValidator"), None));
}

// ─── Test 8: Comment line — method has call sites but not at queried line ─

#[test]
fn test_verify_call_site_target_comment_line_not_real_call() {
    // OrderController.processOrder() has a call to endsWith() at line 10
    // but we query for "resolve" at line 5 where no call site exists
    // → content index matched a comment or non-code text → should return false
    let definitions = vec![
        class_def(0, "OrderController", vec![]),              // idx 0
        method_def(0, "processOrder", "OrderController", 1, 20), // idx 1
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "endsWith".to_string(),
            receiver_type: Some("String".to_string()),
            line: 10,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // Method has call-site data (endsWith at line 10), but no call at line 5
    // → this is a false positive from content index → should return false
    assert!(!verify_call_site_target(&def_idx, 1, 5, "resolve", Some("PathUtils"), None));
}

// ─── Test 9: Pre-filter does NOT expand by base_types ────────────

#[test]
fn test_prefilter_does_not_expand_by_base_types() {
    // Scenario:
    // - ResourceManager implements IDisposable, has method Dispose
    // - Many files mention "idisposable" (simulating a large codebase)
    // - Only one file actually calls resourceManager.Dispose()
    // - The pre-filter should NOT include all IDisposable files
    //
    // We test this by running build_caller_tree and verifying that
    // only the file with the actual call is in the results.

    use crate::{ContentIndex, Posting};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::path::PathBuf;

    // --- Definition Index ---
    // file 0: ResourceManager.cs (defines ResourceManager : IDisposable + Dispose)
    // file 1: Caller.cs (calls resourceManager.Dispose())
    // files 2..11: IDisposable-mentioning files (no actual Dispose call on ResourceManager)

    let definitions = vec![
        // idx 0: class ResourceManager : IDisposable
        DefinitionEntry {
            file_id: 0,
            name: "ResourceManager".to_string(),
            kind: DefinitionKind::Class,
            line_start: 1,
            line_end: 50,
            parent: None,
            signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec!["IDisposable".to_string()],
        },
        // idx 1: method ResourceManager.Dispose
        DefinitionEntry {
            file_id: 0,
            name: "Dispose".to_string(),
            kind: DefinitionKind::Method,
            line_start: 10,
            line_end: 20,
            parent: Some("ResourceManager".to_string()),
            signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
        // idx 2: class Caller (in file 1)
        DefinitionEntry {
            file_id: 1,
            name: "Caller".to_string(),
            kind: DefinitionKind::Class,
            line_start: 1,
            line_end: 30,
            parent: None,
            signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
        // idx 3: method Caller.DoWork (contains the actual call)
        DefinitionEntry {
            file_id: 1,
            name: "DoWork".to_string(),
            kind: DefinitionKind::Method,
            line_start: 5,
            line_end: 25,
            parent: Some("Caller".to_string()),
            signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
    ];

    // Call site: Caller.DoWork calls resourceManager.Dispose() at line 15
    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(3, vec![
        CallSite {
            method_name: "Dispose".to_string(),
            receiver_type: Some("ResourceManager".to_string()),
            line: 15,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    // Build def index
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

    let num_files = 12u32; // file 0 + file 1 + 10 IDisposable files
    let mut files_list: Vec<String> = vec![
        "src/ResourceManager.cs".to_string(),
        "src/Caller.cs".to_string(),
    ];
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/ResourceManager.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/Caller.cs")), 1);

    for i in 2..num_files {
        let path = format!("src/Service{}.cs", i);
        files_list.push(path.clone());
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(&path)), i);
    }

    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        created_at: 0,
        extensions: vec!["cs".to_string()],
        files: files_list.clone(),
        definitions,
        name_index,
        kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index,
        path_to_id,
        method_calls,
        ..Default::default()
    };

    // --- Content Index ---
    // Token "dispose" appears in file 0 (definition) and file 1 (actual call)
    // Token "idisposable" appears in files 2..11 (many files mentioning the interface)
    // Token "resourcemanager" appears only in file 0 and file 1
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();

    // "dispose" in file 0 (definition, line 10) and file 1 (call, line 15)
    index.insert("dispose".to_string(), vec![
        Posting { file_id: 0, lines: vec![10] },
        Posting { file_id: 1, lines: vec![15] },
    ]);

    // "resourcemanager" in file 0 and file 1
    index.insert("resourcemanager".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![15] },
    ]);

    // "idisposable" in many files (simulating common interface)
    let idisposable_postings: Vec<Posting> = (2..num_files)
        .map(|fid| Posting { file_id: fid, lines: vec![1, 5, 10] })
        .collect();
    index.insert("idisposable".to_string(), idisposable_postings);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50; num_files as usize],
        ..Default::default()
    };

    // --- Run build_caller_tree ---
    let visited = VisitedMethods::default();
    let limits = CallerLimits {
        max_callers_per_level: 50,
        max_total_nodes: 200,
    };
    let node_count = AtomicUsize::new(0);

    let impact_truncated = AtomicBool::new(false);

    let caller_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::DirectOnly,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 3,
        visited,
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let callers = builder.build(
        "Dispose",
        Some("ResourceManager"),
        0,
        &[],
    );

    // Should find exactly one caller: Caller.DoWork
    assert_eq!(callers.len(), 1, "Expected exactly 1 caller, got {}: {:?}", callers.len(), callers);
    let caller = &callers[0];
    assert_eq!(caller["method"].as_str().unwrap(), "DoWork");
    assert_eq!(caller["class"].as_str().unwrap(), "Caller");

    // Verify no false positives from IDisposable files
    let caller_file = caller["file"].as_str().unwrap();
    assert_eq!(caller_file, "Caller.cs", "Caller should be from Caller.cs, not an IDisposable file");
}

// ─── Test 10: resolve_call_site scopes by caller_parent when no receiver_type ──

#[test]
fn test_resolve_call_site_scopes_by_caller_parent() {
    let definitions = vec![
        class_def(0, "ClassA", vec![]),
        method_def(0, "doWork", "ClassA", 5, 15),
        class_def(1, "ClassB", vec![]),
        method_def(1, "doWork", "ClassB", 5, 15),
        DefinitionEntry {
            file_id: 0,
            name: "doWork".to_string(),
            kind: DefinitionKind::Function,
            line_start: 20,
            line_end: 25,
            parent: None,
            signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let call = CallSite {
        method_name: "doWork".to_string(),
        receiver_type: None,
        line: 10,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };

    let resolved_a = resolve_call_site(&call, &def_idx, Some("ClassA"));
    assert_eq!(resolved_a.len(), 1);
    assert_eq!(def_idx.definitions[resolved_a[0] as usize].parent.as_deref(), Some("ClassA"));

    let resolved_b = resolve_call_site(&call, &def_idx, Some("ClassB"));
    assert_eq!(resolved_b.len(), 1);
    assert_eq!(def_idx.definitions[resolved_b[0] as usize].parent.as_deref(), Some("ClassB"));

    let resolved_top_level = resolve_call_site(&call, &def_idx, None);
    assert_eq!(resolved_top_level.len(), 1);
    assert_eq!(
        def_idx.definitions[resolved_top_level[0] as usize].kind,
        DefinitionKind::Function
    );
}

// ─── Test 11: build_callee_tree depth=2 no cross-class pollution ──

#[test]
fn test_callee_tree_depth2_no_cross_class_pollution() {
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    let definitions = vec![
        DefinitionEntry { file_id: 0, name: "ClassA".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 50, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 0, name: "process".to_string(), kind: DefinitionKind::Method, line_start: 5, line_end: 20, parent: Some("ClassA".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 0, name: "internalWork".to_string(), kind: DefinitionKind::Method, line_start: 22, line_end: 30, parent: Some("ClassA".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 1, name: "Helper".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 40, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 1, name: "run".to_string(), kind: DefinitionKind::Method, line_start: 5, line_end: 20, parent: Some("Helper".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 1, name: "helperStep".to_string(), kind: DefinitionKind::Method, line_start: 22, line_end: 35, parent: Some("Helper".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 2, name: "ClassB".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 40, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 2, name: "internalWork".to_string(), kind: DefinitionKind::Method, line_start: 5, line_end: 15, parent: Some("ClassB".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 2, name: "helperStep".to_string(), kind: DefinitionKind::Method, line_start: 17, line_end: 30, parent: Some("ClassB".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
    ];

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(1, vec![
        CallSite { method_name: "run".to_string(), receiver_type: Some("Helper".to_string()), line: 10, call_kind: Default::default(), receiver_is_generic: false },
        CallSite { method_name: "internalWork".to_string(), receiver_type: None, line: 15, call_kind: Default::default(), receiver_is_generic: false },
    ]);
    method_calls.insert(4, vec![
        CallSite { method_name: "helperStep".to_string(), receiver_type: None, line: 12, call_kind: Default::default(), receiver_is_generic: false },
    ]);

    let def_idx = make_def_index(definitions, method_calls);
    let visited = VisitedMethods::default();
    let limits = CallerLimits { max_callers_per_level: 50, max_total_nodes: 200 };
    let node_count = AtomicUsize::new(0);

    let empty_ci = crate::ContentIndex::default();
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        content_index: &empty_ci,
        ext_filter: "ts",
        resolution_policy: ResolutionPolicy::DirectOnly,
        ext_filter_list: super::utils::prepare_ext_filter("ts"),
        ..CallerTreeContext::test_default(&empty_ci, &def_idx, &limits, &node_count, &impact_truncated)
    };
    let mut callee_builder = CalleeTreeBuilder {
        ctx: &caller_ctx,
        csharp_imports: CSharpDownImports::default(),
        max_depth: 3,
        visited,
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        total_limit_hit: false,
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let callees = callee_builder.build("process", Some("ClassA"), 0);

    assert_eq!(callees.len(), 2, "Should have 2 callees, got {:?}", callees);
    let callee_names: Vec<(&str, &str)> = callees.iter()
        .map(|c| (c["method"].as_str().unwrap(), c["class"].as_str().unwrap_or("?")))
        .collect();
    assert!(callee_names.contains(&("run", "Helper")));
    assert!(callee_names.contains(&("internalWork", "ClassA")));
    assert!(!callee_names.contains(&("internalWork", "ClassB")), "ClassB.internalWork should NOT appear");

    let run_node = callees.iter().find(|c| c["method"] == "run").unwrap();
    let run_callees = run_node["callees"].as_array().unwrap();
    assert_eq!(run_callees.len(), 1);
    assert_eq!(run_callees[0]["method"].as_str().unwrap(), "helperStep");
    assert_eq!(run_callees[0]["class"].as_str().unwrap(), "Helper", "helperStep should be Helper, not ClassB");
}

// ─── Test 12: Generic arity mismatch filters out non-generic class ──

#[test]
fn test_resolve_call_site_generic_arity_mismatch() {
    // Scenario: new DataList<int>() should NOT resolve to a non-generic DataList class
    // that happens to have the same name (e.g. ReportRenderingModel.DataList : DataRegion)
    // Note: uses "DataList" instead of "List" because "List" is on the built-in blocklist.
    let definitions = vec![
        // idx 0: non-generic DataList class (user-defined)
        DefinitionEntry {
            file_id: 0, name: "DataList".to_string(), kind: DefinitionKind::Class,
            line_start: 1, line_end: 50, parent: None,
            signature: Some("internal sealed class DataList : DataRegion".to_string()),
            modifiers: vec![], attributes: vec![], base_types: vec!["DataRegion".to_string()],
        },
        // idx 1: constructor of non-generic DataList
        DefinitionEntry {
            file_id: 0, name: "DataList".to_string(), kind: DefinitionKind::Constructor,
            line_start: 10, line_end: 20, parent: Some("DataList".to_string()),
            signature: Some("internal DataList(int, ReportProcessing.DataList, ListInstance, RenderingContext)".to_string()),
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let def_idx = make_def_index(definitions, HashMap::new());

    // Call site: new DataList<CatalogEntry>() — generic call
    let call_generic = CallSite {
        method_name: "DataList".to_string(),
        receiver_type: Some("DataList".to_string()),
        line: 252,
        call_kind: Default::default(),
        receiver_is_generic: true, // <-- the key: call site had generics
    };

    // Should NOT resolve because the only DataList class is non-generic
    let resolved = resolve_call_site(&call_generic, &def_idx, None);
    assert!(resolved.is_empty(),
        "Generic call new DataList<CatalogEntry>() should NOT resolve to non-generic DataList class, got {:?}", resolved);

    // Call site: new DataList() — non-generic call
    let call_non_generic = CallSite {
        method_name: "DataList".to_string(),
        receiver_type: Some("DataList".to_string()),
        line: 300,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };

    // SHOULD resolve — both non-generic
    let resolved2 = resolve_call_site(&call_non_generic, &def_idx, None);
    assert!(!resolved2.is_empty(),
        "Non-generic call new DataList() SHOULD resolve to non-generic DataList class");
}

// ─── Test 13: Built-in Promise.resolve() not matched to user Deferred.resolve() ──

#[test]
fn test_builtin_promise_resolve_not_matched() {
    // Scenario: doWork() calls Promise.resolve(42).
    // User has classes UserService.resolve() and Deferred.resolve().
    // The built-in blocklist should prevent resolving Promise.resolve()
    // to any user-defined class.
    let definitions = vec![
        class_def(0, "UserService", vec![]),                          // idx 0
        method_def(0, "resolve", "UserService", 10, 20),             // idx 1
        class_def(1, "Deferred", vec![]),                             // idx 2
        method_def(1, "resolve", "Deferred", 5, 15),                 // idx 3
        class_def(2, "Worker", vec![]),                               // idx 4
        method_def(2, "doWork", "Worker", 1, 30),                    // idx 5
    ];

    let mut method_calls = HashMap::new();
    // doWork calls Promise.resolve(42)
    method_calls.insert(5u32, vec![
        CallSite {
            method_name: "resolve".to_string(),
            receiver_type: Some("Promise".to_string()),
            line: 10,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // resolve_call_site with receiver_type = Promise should return empty
    let call = CallSite {
        method_name: "resolve".to_string(),
        receiver_type: Some("Promise".to_string()),
        line: 10,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };

    let resolved = resolve_call_site(&call, &def_idx, Some("Worker"));
    assert!(resolved.is_empty(),
        "Promise.resolve() should NOT resolve to any user-defined class, got {:?}", resolved);
}

// ─── Test 14: Built-in Array.map() not matched to user MyCollection.map() ──

#[test]
fn test_builtin_array_map_not_matched() {
    // Scenario: processItems() calls Array.map().
    // User has MyCollection.map().
    // The blocklist should prevent resolving Array.map() to MyCollection.map().
    let definitions = vec![
        class_def(0, "MyCollection", vec![]),                         // idx 0
        method_def(0, "map", "MyCollection", 5, 15),                 // idx 1
        class_def(1, "Processor", vec![]),                            // idx 2
        method_def(1, "processItems", "Processor", 1, 20),           // idx 3
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(3u32, vec![
        CallSite {
            method_name: "map".to_string(),
            receiver_type: Some("Array".to_string()),
            line: 10,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    let call = CallSite {
        method_name: "map".to_string(),
        receiver_type: Some("Array".to_string()),
        line: 10,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };

    let resolved = resolve_call_site(&call, &def_idx, Some("Processor"));
    assert!(resolved.is_empty(),
        "Array.map() should NOT resolve to MyCollection.map(), got {:?}", resolved);
}

// ─── Test 15: Non-built-in type still matches normally ──

#[test]
fn test_non_builtin_type_still_matches() {
    // Scenario: caller calls MyService.process().
    // MyService is NOT a built-in type, so it should still resolve normally.
    let definitions = vec![
        class_def(0, "MyService", vec![]),                            // idx 0
        method_def(0, "process", "MyService", 5, 15),                // idx 1
        class_def(1, "Controller", vec![]),                           // idx 2
        method_def(1, "handleRequest", "Controller", 1, 20),         // idx 3
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(3u32, vec![
        CallSite {
            method_name: "process".to_string(),
            receiver_type: Some("MyService".to_string()),
            line: 10,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    let call = CallSite {
        method_name: "process".to_string(),
        receiver_type: Some("MyService".to_string()),
        line: 10,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };

    let resolved = resolve_call_site(&call, &def_idx, Some("Controller"));
    assert!(!resolved.is_empty(),
        "MyService.process() SHOULD resolve (not a built-in type), got empty");
    assert_eq!(resolved.len(), 1);
    assert_eq!(def_idx.definitions[resolved[0] as usize].parent.as_deref(), Some("MyService"));
}

// ─── Test 16: is_implementation_of — exact I-prefix convention ──

#[test]
fn test_is_implementation_of_exact_prefix() {
    // IFooService → FooService (exact match after stripping I)
    assert!(is_implementation_of("FooService", "IFooService"));
    assert!(is_implementation_of("fooservice", "IFooService")); // case-insensitive
    assert!(is_implementation_of("FOOSERVICE", "IFooService")); // case-insensitive
}

// ─── Test 17: is_implementation_of — suffix-tolerant ──

#[test]
fn test_is_implementation_of_suffix_tolerant() {
    // IDataModelService → DataModelWebService (class contains the stem "DataModelService")
    assert!(is_implementation_of("DataModelWebService", "IDataModelService"));
    // stem "DataModelService" is contained in "MyDataModelServiceImpl"
    assert!(is_implementation_of("MyDataModelServiceImpl", "IDataModelService"));
}

// ─── Test 18: is_implementation_of — no false positive for short stems ──

#[test]
fn test_is_implementation_of_short_stem_no_match() {
    // IFoo → stem "Foo" (3 chars < 5 minimum) → no fuzzy match
    assert!(!is_implementation_of("FooBar", "IFoo"));
    // IFoo → "Foo" exact match should still work
    assert!(is_implementation_of("Foo", "IFoo"));
    // IData → stem "Data" (4 chars < 5 minimum) → no fuzzy match
    // This prevents false positives like DataProcessor matching IData
    assert!(!is_implementation_of("DataProcessor", "IData"));
    // IData → "Data" exact match should still work
    assert!(is_implementation_of("Data", "IData"));
    // IDataService → stem "DataService" (11 chars >= 5) → fuzzy match should work
    assert!(is_implementation_of("DataServiceImpl", "IDataService"));
}

// ─── Test 19: is_implementation_of — no false positive for unrelated classes ──

#[test]
fn test_is_implementation_of_no_false_positive() {
    // IService → stem "Service" (7 chars, ≥ 4) but "UnrelatedRunner" does NOT contain "service"
    assert!(!is_implementation_of("UnrelatedRunner", "IService"));
    // Not an interface (doesn't start with I + uppercase)
    assert!(!is_implementation_of("FooService", "fooService"));
    assert!(!is_implementation_of("FooService", "invalidName"));
    // "I" alone is not valid
    assert!(!is_implementation_of("Foo", "I"));
}

#[test]
fn test_is_implementation_of_edge_cases_no_panic() {
    // Empty string
    assert!(!is_implementation_of("Foo", ""));
    // Single char "I" — already tested above, but confirm no panic
    assert!(!is_implementation_of("Foo", "I"));
    // "I" followed by lowercase — not a valid interface
    assert!(!is_implementation_of("Foo", "Ifoo"));
    // Multi-byte second char after "I" — should not panic
    assert!(!is_implementation_of("Foo", "Iй"));
    // Pure non-ASCII
    assert!(!is_implementation_of("Foo", "йцу"));
    // Two chars, second is uppercase — valid interface pattern
    assert!(is_implementation_of("X", "IX"));
}

// ─── Test 20: Fuzzy DI interface matching via verify_call_site_target ──

#[test]
fn test_verify_call_site_target_fuzzy_interface_match() {
    // IDataModelService → DataModelWebService (suffix-tolerant)
    // Caller calls svc.getData() with receiver_type = "IDataModelService"
    // Target class is "DataModelWebService" — should match via fuzzy DI
    let definitions = vec![
        class_def(0, "SomeController", vec![]),                        // idx 0
        method_def(0, "process", "SomeController", 20, 40),           // idx 1
        class_def(1, "DataModelWebService", vec!["IDataModelService"]), // idx 2
        method_def(1, "getData", "DataModelWebService", 10, 30),      // idx 3
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "getData".to_string(),
            receiver_type: Some("IDataModelService".to_string()),
            line: 25,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // receiver is IDataModelService, target is DataModelWebService
    // Should match via fuzzy DI: stem "DataModelService" is contained in "DataModelWebService"
    assert!(verify_call_site_target(&def_idx, 1, 25, "getData", Some("DataModelWebService"), None),
        "IDataModelService → DataModelWebService should match via fuzzy DI");
}

// ─── Test 21: Fuzzy DI — no false positive for unrelated class ──

#[test]
fn test_fuzzy_di_no_false_positive() {
    // IService → stem "Service", but "UnrelatedRunner" does NOT contain "Service"
    // So receiver IService should NOT match target UnrelatedRunner
    let definitions = vec![
        class_def(0, "SomeController", vec![]),                     // idx 0
        method_def(0, "process", "SomeController", 20, 40),        // idx 1
        class_def(1, "UnrelatedRunner", vec![]),                    // idx 2
        method_def(1, "run", "UnrelatedRunner", 10, 30),           // idx 3
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "run".to_string(),
            receiver_type: Some("IService".to_string()),
            line: 25,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // receiver is IService, target is UnrelatedRunner
    // "UnrelatedRunner" does NOT contain "Service" → should NOT match
    assert!(!verify_call_site_target(&def_idx, 1, 25, "run", Some("UnrelatedRunner"), None),
        "IService → UnrelatedRunner should NOT match (no 'Service' in class name)");
}

// ─── Test 22a: Fuzzy DI via verify_call_site_target WITHOUT base_types ──
// This is the key regression test for BUG #2: is_implementation_of was dead code
// because verify_call_site_target passed lowercased inputs, but the function
// checked for uppercase 'I'. Now we pass original-case values.

#[test]
fn test_verify_fuzzy_di_without_base_types() {
    // DataModelWebService does NOT declare IDataModelService in base_types
    // but follows the naming convention (contains stem "DataModelService")
    // Receiver is IDataModelService → should match via is_implementation_of
    let definitions = vec![
        class_def(0, "SomeController", vec![]),                        // idx 0
        method_def(0, "process", "SomeController", 20, 40),           // idx 1
        class_def(1, "DataModelWebService", vec![]),                   // idx 2 — NO base_types!
        method_def(1, "getData", "DataModelWebService", 10, 30),      // idx 3
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "getData".to_string(),
            receiver_type: Some("IDataModelService".to_string()),
            line: 25,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // Without base_types, the only way to match is via is_implementation_of
    // This test would FAIL before the BUG #2 fix (lowercased inputs)
    assert!(verify_call_site_target(&def_idx, 1, 25, "getData", Some("DataModelWebService"), None),
        "IDataModelService → DataModelWebService should match via is_implementation_of (fuzzy DI) even without base_types");
}

// ─── Test 22b: Reverse fuzzy DI — target is interface, receiver is implementation ──

#[test]
fn test_verify_reverse_fuzzy_di_without_base_types() {
    // Target is IDataModelService, receiver is DataModelWebService
    let definitions = vec![
        class_def(0, "SomeController", vec![]),                        // idx 0
        method_def(0, "process", "SomeController", 20, 40),           // idx 1
        class_def(1, "SomeService", vec![]),                           // idx 2
        method_def(1, "getData", "SomeService", 10, 30),              // idx 3
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "getData".to_string(),
            receiver_type: Some("DataModelWebService".to_string()),
            line: 25,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // Reverse: target is IDataModelService, receiver is DataModelWebService
    assert!(verify_call_site_target(&def_idx, 1, 25, "getData", Some("IDataModelService"), None),
        "DataModelWebService → IDataModelService should match via reverse is_implementation_of");
}

// ─── Test 22: find_implementations_of_interface via base_type_index ──

#[test]
fn test_find_implementations_of_interface() {
    let definitions = vec![
        class_def(0, "DataModelWebService", vec!["IDataModelService"]), // idx 0
        class_def(1, "AnotherService", vec!["IDataModelService"]),      // idx 1
    ];

    let mut def_idx = make_def_index(definitions, HashMap::new());
    // Manually populate base_type_index
    def_idx.base_type_index.insert(
        "idatamodelservice".to_string(),
        vec![0, 1],
    );

    let impls = find_implementations_of_interface(&def_idx, "idatamodelservice");
    assert_eq!(impls.len(), 2);
    assert!(impls.contains(&"datamodelwebservice".to_string()));
    assert!(impls.contains(&"anotherservice".to_string()));
}

// ─── Test 25: Extension method — verify_call_site_target accepts mismatched receiver ──

#[test]
fn test_verify_call_site_target_extension_method() {
    // TokenExtensions (static class) defines IsValidClrValue as an extension method.
    // Consumer.Process calls token.IsValidClrValue() with receiver_type = "TokenType".
    // verify_call_site_target(target="TokenExtensions") should return true because
    // the extension_methods map tells us IsValidClrValue is an extension from TokenExtensions.
    let definitions = vec![
        class_def(0, "TokenExtensions", vec![]),                   // idx 0
        method_def(0, "IsValidClrValue", "TokenExtensions", 5, 10), // idx 1
        class_def(1, "Consumer", vec![]),                          // idx 2
        method_def(1, "Process", "Consumer", 10, 25),              // idx 3
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(3u32, vec![
        CallSite {
            method_name: "IsValidClrValue".to_string(),
            receiver_type: Some("TokenType".to_string()),
            line: 15,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let mut def_idx = make_def_index(definitions, method_calls);
    // Add extension method mapping
    def_idx.extension_methods.insert(
        "IsValidClrValue".to_string(),
        vec!["TokenExtensions".to_string()],
    );

    // Should match: target is TokenExtensions, which is an extension class for IsValidClrValue
    assert!(verify_call_site_target(&def_idx, 3, 15, "isvalidclrvalue", Some("TokenExtensions"), None),
        "Extension method IsValidClrValue should match when target class is the extension class");
}

#[test]
fn test_verify_call_site_target_extension_method_no_match_without_map() {
    // Same setup but WITHOUT extension_methods map → should NOT match
    let definitions = vec![
        class_def(0, "TokenExtensions", vec![]),
        method_def(0, "IsValidClrValue", "TokenExtensions", 5, 10),
        class_def(1, "Consumer", vec![]),
        method_def(1, "Process", "Consumer", 10, 25),
    ];

    let mut method_calls = HashMap::new();
    method_calls.insert(3u32, vec![
        CallSite {
            method_name: "IsValidClrValue".to_string(),
            receiver_type: Some("TokenType".to_string()),
            line: 15,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);
    // No extension_methods mapping

    // Should NOT match: receiver is TokenType, target is TokenExtensions, no relationship
    assert!(!verify_call_site_target(&def_idx, 3, 15, "isvalidclrvalue", Some("TokenExtensions"), None),
        "Without extension_methods map, receiver=TokenType should NOT match target=TokenExtensions");
}

// ─── Test 24: Generic method call site — verify_call_site_target matches stripped name ──

#[test]
fn test_verify_call_site_target_generic_method_call() {
    // Bug: call sites for generic methods like SearchAsync<T>() were stored
    // with method_name = "SearchAsync<T>" (including type args), causing
    // verify_call_site_target to fail because it compared against "SearchAsync".
    // After the fix, method_name is stored as "SearchAsync" (stripped).
    let definitions = vec![
        class_def(0, "Controller", vec![]),                          // idx 0
        method_def(0, "Handle", "Controller", 10, 30),              // idx 1
        class_def(1, "SearchService", vec!["ISearchService"]),       // idx 2
        method_def(1, "SearchAsync", "SearchService", 5, 20),       // idx 3
    ];

    let mut method_calls = HashMap::new();
    // After fix: method_name is "SearchAsync" (not "SearchAsync<T>")
    method_calls.insert(1u32, vec![
        CallSite {
            method_name: "SearchAsync".to_string(),
            receiver_type: Some("ISearchService".to_string()),
            line: 20,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let def_idx = make_def_index(definitions, method_calls);

    // This should match: receiver ISearchService, target SearchService
    assert!(verify_call_site_target(&def_idx, 1, 20, "SearchAsync", Some("SearchService"), None),
        "Generic method call SearchAsync should match when method_name is properly stripped of type args");
}

// ─── B3: Template tree navigation tests ─────────────────────────────

#[test]
fn test_build_template_callee_tree_one_level() {
    // Parent component has template_children pointing to child selectors
    let definitions = vec![
        class_def(0, "ParentComponent", vec![]),    // idx 0
        class_def(0, "ChildWidget", vec![]),        // idx 1
        class_def(0, "DataGrid", vec![]),           // idx 2
    ];
    let def_idx = {
        let mut idx = make_def_index(definitions, HashMap::new());
        // ParentComponent (idx 0) has children: ["child-widget", "data-grid"]
        idx.template_children.insert(0, vec!["child-widget".to_string(), "data-grid".to_string()]);
        // Register selectors mapping to separate components
        idx.selector_index.insert("child-widget".to_string(), vec![1]);
        idx.selector_index.insert("data-grid".to_string(), vec![2]);
        idx
    };

    let mut visited = HashSet::new();
    let result = build_template_callee_tree("ParentComponent", 2, 0, &def_idx, &mut visited);
    assert_eq!(result.len(), 2, "Should find 2 template children");
    let selectors: Vec<&str> = result.iter().filter_map(|n| n["selector"].as_str()).collect();
    assert!(selectors.contains(&"child-widget"));
    assert!(selectors.contains(&"data-grid"));
}

#[test]
fn test_build_template_callee_tree_recurses_by_exact_definition_identity() {
    let definitions = vec![
        class_def(0, "RootComponent", vec![]),
        class_def(0, "HeaderComponent", vec![]),
        class_def(1, "HeaderComponent", vec![]),
        class_def(0, "ExpectedLeaf", vec![]),
        class_def(1, "WrongLeaf", vec![]),
    ];
    let index = {
        let mut index = make_def_index(definitions, HashMap::new());
        index
            .template_children
            .insert(0, vec!["header-primary".to_string()]);
        index
            .template_children
            .insert(1, vec!["expected-leaf".to_string()]);
        index
            .template_children
            .insert(2, vec!["wrong-leaf".to_string()]);
        index
            .selector_index
            .insert("header-primary".to_string(), vec![1]);
        index
            .selector_index
            .insert("expected-leaf".to_string(), vec![3]);
        index
            .selector_index
            .insert("wrong-leaf".to_string(), vec![4]);
        index
    };

    let mut visited = HashSet::new();
    let tree = build_template_callee_tree(
        "RootComponent",
        3,
        0,
        &index,
        &mut visited,
    );
    assert_eq!(tree[0]["class"], "HeaderComponent");
    let children = tree[0]["children"].as_array().unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0]["selector"], "expected-leaf");
}


#[test]
fn test_build_template_callee_tree_reports_duplicate_selector_ambiguity() {
    let mut definitions = vec![class_def(0, "ParentComponent", vec![])];
    for index in 0..12 {
        definitions.push(class_def(
            (index % 2) as u32,
            &format!("DuplicateChild{index}"),
            vec![],
        ));
    }
    let def_idx = {
        let mut index = make_def_index(definitions, HashMap::new());
        index
            .template_children
            .insert(0, vec!["duplicate-child".to_string()]);
        let mut candidates: Vec<u32> = (1..=12).collect();
        candidates.push(999);
        index
            .selector_index
            .insert("duplicate-child".to_string(), candidates);
        index
    };

    let mut visited = HashSet::new();
    let result = build_template_callee_tree(
        "ParentComponent",
        2,
        0,
        &def_idx,
        &mut visited,
    );
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["resolution"], "ambiguous");
    assert_eq!(result[0]["reason"], "ambiguous_template_selector");
    assert_eq!(result[0]["totalCandidates"], 12);
    assert_eq!(result[0]["candidatesTruncated"], true);
    let candidates = result[0]["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 10);
    assert!(candidates.iter().all(|candidate| candidate["file"].is_string()));
    assert!(result[0].get("class").is_none());
}

#[test]
fn test_angular_component_fallback_reports_unavailable_record() {
    let definitions = vec![angular_class_def(0, "LegacyComponent", "legacy-comp")];
    let index = make_def_index(definitions, HashMap::new());
    assert!(is_known_angular_component("LegacyComponent", &index));

    let mut reasons = std::collections::BTreeSet::new();
    record_angular_component_resolution_reasons(0, &index, &mut reasons);
    assert_eq!(
        reasons,
        std::collections::BTreeSet::from(["component_record_unavailable".to_string()])
    );
}

#[test]
fn test_template_navigation_ignores_commented_custom_elements_symmetrically() {
    let html = "<!-- <comment-child></comment-child> --><active-child></active-child>";
    let template_children = crate::definitions::extract_custom_elements(html);
    assert_eq!(template_children, vec!["active-child"]);

    let definitions = vec![
        class_def(0, "ParentComponent", vec![]),
        class_def(0, "ActiveChild", vec![]),
        class_def(0, "CommentChild", vec![]),
    ];
    let def_idx = {
        let mut idx = make_def_index(definitions, HashMap::new());
        idx.template_children.insert(0, template_children);
        idx.template_parents.insert("active-child".to_string(), vec![0]);
        idx.selector_index.insert("parent-component".to_string(), vec![0]);
        idx.selector_index.insert("active-child".to_string(), vec![1]);
        idx.selector_index.insert("comment-child".to_string(), vec![2]);
        idx
    };

    let mut down_visited = HashSet::new();
    let down = build_template_callee_tree(
        "ParentComponent",
        2,
        0,
        &def_idx,
        &mut down_visited,
    );
    assert_eq!(down.len(), 1);
    assert_eq!(down[0]["selector"], "active-child");
    assert_eq!(down[0]["templateUsage"], true);

    let mut active_up_visited = HashSet::new();
    let active_up = find_template_parents(
        "active-child",
        2,
        0,
        &def_idx,
        &mut active_up_visited,
    );
    assert_eq!(active_up.len(), 1);
    assert_eq!(active_up[0]["class"], "ParentComponent");
    assert_eq!(active_up[0]["templateUsage"], true);

    let mut commented_up_visited = HashSet::new();
    let commented_up = find_template_parents(
        "comment-child",
        2,
        0,
        &def_idx,
        &mut commented_up_visited,
    );
    assert!(commented_up.is_empty());
}

#[test]
fn test_build_template_callee_tree_recursive_depth2() {
    // Parent → child → grandchild
    let definitions = vec![
        class_def(0, "GrandParent", vec![]),   // idx 0
        class_def(0, "ChildComp", vec![]),      // idx 1
        class_def(0, "GrandChild", vec![]),     // idx 2
    ];
    let def_idx = {
        let mut idx = make_def_index(definitions, HashMap::new());
        idx.template_children.insert(0, vec!["child-comp".to_string()]);
        idx.template_children.insert(1, vec!["grand-child".to_string()]);
        idx.selector_index.insert("child-comp".to_string(), vec![1]);
        idx.selector_index.insert("grand-child".to_string(), vec![2]);
        idx
    };

    let mut visited = HashSet::new();
    let result = build_template_callee_tree("GrandParent", 3, 0, &def_idx, &mut visited);
    assert_eq!(result.len(), 1, "Should find 1 direct child");
    assert_eq!(result[0]["selector"].as_str().unwrap(), "child-comp");
    let children = result[0]["children"].as_array().unwrap();
    assert_eq!(children.len(), 1, "Child should have 1 grandchild");
    assert_eq!(children[0]["selector"].as_str().unwrap(), "grand-child");
}

#[test]
fn test_build_template_callee_tree_cyclic() {
    // Component A uses component B, component B uses component A
    let definitions = vec![
        class_def(0, "CompA", vec![]),  // idx 0
        class_def(0, "CompB", vec![]),  // idx 1
    ];
    let def_idx = {
        let mut idx = make_def_index(definitions, HashMap::new());
        idx.template_children.insert(0, vec!["comp-b".to_string()]);
        idx.template_children.insert(1, vec!["comp-a".to_string()]);
        idx.selector_index.insert("comp-a".to_string(), vec![0]);
        idx.selector_index.insert("comp-b".to_string(), vec![1]);
        idx
    };

    let mut visited = HashSet::new();
    let result = build_template_callee_tree("CompA", 10, 0, &def_idx, &mut visited);
    // Should not infinite loop — visited set prevents it
    assert_eq!(result.len(), 1, "Should find comp-b as child");
    assert_eq!(result[0]["selector"].as_str().unwrap(), "comp-b");
    // comp-b recurses into CompB which has comp-a as child.
    // comp-a selector was already visited (added when processing CompA's children)
    // so it should be skipped → comp-b has children with comp-a but comp-a has no further children
    // The visited set tracks selectors, not class names:
    // - "comp-b" was inserted when processing CompA's children
    // - When recursing into CompB, "comp-a" is NOT yet in visited (only "comp-b" is)
    // - So comp-a IS added as a child of comp-b
    // - But when comp-a recurses into CompA, "comp-b" is already visited → no further recursion
    // Total tree: CompA -> comp-b -> comp-a (with no further children)
    let children = result[0].get("children");
    assert!(children.is_some(), "comp-b should have children (comp-a)");
    let comp_a_children = children.unwrap().as_array().unwrap();
    assert_eq!(comp_a_children.len(), 1, "comp-b should have exactly 1 child (comp-a)");
    assert_eq!(comp_a_children[0]["selector"].as_str().unwrap(), "comp-a");
    // comp-a should have no further children (comp-b already visited)
    let grandchildren = comp_a_children[0].get("children");
    assert!(grandchildren.is_none() || grandchildren.unwrap().as_array().unwrap().is_empty(),
        "Cycle should be stopped: comp-a -> comp-b already visited");
}

#[test]
fn test_build_template_callee_tree_no_children() {
    // Component with no template_children → empty result
    let definitions = vec![
        class_def(0, "LeafComponent", vec![]),  // idx 0
    ];
    let def_idx = make_def_index(definitions, HashMap::new());

    let mut visited = HashSet::new();
    let result = build_template_callee_tree("LeafComponent", 3, 0, &def_idx, &mut visited);
    assert!(result.is_empty(), "Component with no template_children should return empty");
}

#[test]
fn test_find_template_parents_found() {
    // Selector appears in one parent's template_children
    let definitions = vec![
        class_def(0, "ParentComp", vec![]),  // idx 0
        class_def(0, "ChildComp", vec![]),   // idx 1
    ];
    let def_idx = {
        let mut idx = make_def_index(definitions, HashMap::new());
        idx.template_children.insert(0, vec!["child-comp".to_string()]);
        idx.template_parents.insert("child-comp".to_string(), vec![0]);
        idx.selector_index.insert("parent-comp".to_string(), vec![0]);
        idx
    };

    let mut visited = HashSet::new();
    let result = find_template_parents("child-comp", 3, 0, &def_idx, &mut visited);
    assert_eq!(result.len(), 1, "Should find 1 parent");
    assert_eq!(result[0]["class"].as_str().unwrap(), "ParentComp");
}

#[test]
fn test_callers_template_navigation_next_step_hint_points_to_result_file() {
    let definitions = vec![
        class_def(0, "ParentComp", vec![]),
        class_def(1, "ChildComp", vec![]),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.template_children.insert(0, vec!["child-comp".to_string()]);
    def_idx.template_parents.insert("child-comp".to_string(), vec![0]);
    def_idx.selector_index.insert("parent-comp".to_string(), vec![0]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["child-comp"],
        "direction": "up",
        "depth": 3,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["nextStepHint"].as_str().unwrap();

    assert_eq!(v["summary"]["templateNavigation"].as_bool(), Some(true));
    assert!(hint.contains("Template-navigation result"), "hint should identify template-navigation: {}", hint);
    assert!(hint.contains("No equivalent xray_definitions query"), "{hint}");
    assert!(v["summary"].get("nextStepQuery").is_none());
}

#[test]
fn executable_hints_callers_selected_component_and_ambiguous_basename() {
    for ambiguous in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::canonicalize_test_root(temp.path());
        let selected = root.join("feature").join("component.ts");
        let other = root.join("legacy").join("component.ts");
        for path in [&selected, &other] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "// component source\n".repeat(100)).unwrap();
        }
        let selected = crate::clean_path(&selected.to_string_lossy());
        let mut index = make_def_index(vec![
            class_def(0, "ParentComponent", vec![]),
            class_def(1, if ambiguous { "ParentComponent" } else { "OtherComponent" }, vec![]),
        ], HashMap::new());
        index.root = crate::clean_path(&root.to_string_lossy());
        index.files = vec![selected.clone(), crate::clean_path(&other.to_string_lossy())];
        for (position, path) in index.files.iter().enumerate() {
            index.path_to_id.insert(crate::path_identity_key(std::path::Path::new(path)), position as u32);
        }
        index.template_children.insert(0, vec!["child-component".to_string()]);
        index.template_parents.insert("child-component".to_string(), vec![0]);
        index.selector_index.insert("parent-component".to_string(), vec![0]);
        let mut ctx = make_ctx_with_idx(index);
        ctx.server_ext = "ts".to_string();
        ctx.def_extensions = vec!["ts".to_string()];
        ctx.workspace = std::sync::Arc::new(std::sync::RwLock::new(super::super::WorkspaceBinding::pinned(crate::clean_path(&root.to_string_lossy()))));
        let request = serde_json::json!({
            "method": ["child-component"], "direction": "up", "excludeDir": ["excluded"],
            "maxBodyLines": 4, "maxTotalBodyLines": 6, "bodyLineStart": 2, "bodyLineEnd": 8,
        });
        let result = super::super::dispatch_tool(&ctx, "xray_callers", &request);
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
        if ambiguous {
            assert!(output["summary"].get("nextStepQuery").is_none(), "{output}");
            assert!(output["summary"]["nextStepHint"].as_str().unwrap().contains("do not identify one"));
            continue;
        }
        let args = &output["summary"]["nextStepQuery"]["args"];
        super::super::arg_validation::assert_generated_query("xray_definitions", args);
        assert_eq!(args["file"], serde_json::json!([selected]));
        assert_eq!(args["name"], serde_json::json!(["ParentComponent"]));
        assert_eq!(args["kind"], serde_json::json!(["class"]));
        for key in ["excludeDir", "maxBodyLines", "maxTotalBodyLines", "bodyLineStart", "bodyLineEnd"] {
            assert_eq!(args[key], request[key], "{key}");
        }
        let read = super::super::dispatch_tool(&ctx, "xray_definitions", args);
        assert!(!read.is_error, "{}", read.content[0].text);
        let read: serde_json::Value = serde_json::from_str(&read.content[0].text).unwrap();
        assert_eq!(read["definitions"].as_array().unwrap().len(), 1);
        assert_eq!(read["definitions"][0]["file"], selected);
        assert_eq!(read["definitions"][0]["bodyStartLine"], 2);
        for (key, value) in [("ext", serde_json::json!(["ts"])), ("excludeFile", serde_json::json!(["absent"])), ("productionOnly", serde_json::json!(true))] {
            let mut restricted = request.clone();
            restricted[key] = value;
            let result = super::super::dispatch_tool(&ctx, "xray_callers", &restricted);
            let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
            assert!(output["summary"].get("nextStepQuery").is_none(), "{output}");
            assert!(output["summary"]["nextStepHint"].as_str().unwrap().contains("No equivalent"));
        }
    }
}

#[test]
fn test_callers_next_step_hint_template_navigation_accepts_known_non_hyphen_selector() {
    let definitions = vec![
        class_def(0, "ParentComp", vec![]),
        angular_class_def(1, "MenuComp", "menu"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.template_children.insert(0, vec!["menu".to_string()]);
    def_idx.template_parents.insert("menu".to_string(), vec![0]);
    def_idx.selector_index.insert("menu".to_string(), vec![1]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["menu"],
        "direction": "up",
        "depth": 3,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(v["summary"]["templateNavigation"].as_bool(), Some(true));
    assert_eq!(v["callTree"][0]["class"].as_str(), Some("ParentComp"));
}

#[test]
fn test_callers_template_navigation_known_selector_with_no_parents_does_not_fall_back_to_callers() {
    let definitions = vec![angular_class_def(0, "MenuComp", "menu")];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.selector_index.insert("menu".to_string(), vec![0]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["menu"],
        "direction": "up",
        "depth": 3,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["nextStepHint"].as_str().unwrap();

    assert_eq!(v["summary"]["templateNavigation"].as_bool(), Some(true));
    assert_eq!(v["summary"]["totalNodes"].as_u64(), Some(0));
    assert_eq!(v["callTree"].as_array().unwrap().len(), 0);
    assert!(
        hint.contains("no Angular parent templates found for 'menu'"),
        "known selector should stay in template-navigation mode: {}",
        hint
    );
}


#[test]
fn test_callers_non_typescript_component_attribute_does_not_trigger_template_navigation() {
    let mut definition = class_def(0, "Widget", vec![]);
    definition.attributes = vec!["Component(name: \"widget\")".to_string()];
    let mut def_idx = make_def_index(vec![definition], HashMap::new());
    def_idx.files[0] = "src/Widget.cs".to_string();
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["Widget"],
        "direction": "up",
        "depth": 1,
        "ext": ["cs"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert!(value["summary"].get("templateNavigation").is_none(), "{value}");
}


#[test]
fn test_is_known_angular_component_ignores_selector_name_alias() {
    let definitions = vec![angular_class_def(0, "RootComp", "root-selector")];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.name_index.insert("root-selector".to_string(), vec![0]);
    def_idx.selector_index.insert("root-selector".to_string(), vec![0]);

    assert!(!is_known_angular_component("root-selector", &def_idx));
    assert!(is_known_angular_selector("root-selector", &def_idx));
}

#[test]
fn test_angular_component_selector_legacy_fallback_requires_unique_selector() {
    let definitions = vec![angular_class_def(0, "RootComp", "root-selector")];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.selector_index.insert("first-selector".to_string(), vec![0]);
    def_idx.selector_index.insert("second-selector".to_string(), vec![0]);

    assert_eq!(angular_component_selector(0, &def_idx), None);
}


#[test]
fn test_callers_template_navigation_up_by_class_matches_selector() {
    let definitions = vec![
        angular_class_def(0, "ParentComp", "parent-comp"),
        angular_class_def(1, "ChildComp", "child-comp"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.template_parents.insert("child-comp".to_string(), vec![0]);
    def_idx.selector_index.insert("parent-comp".to_string(), vec![0]);
    def_idx.selector_index.insert("child-comp".to_string(), vec![1]);
    let ctx = make_ctx_with_idx(def_idx);

    let invoke = |method: &str| {
        let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
            "method": [method],
            "direction": "up",
            "depth": 3,
            "ext": ["ts"]
        }));
        assert!(!result.is_error);
        serde_json::from_str::<serde_json::Value>(&result.content[0].text).unwrap()
    };
    let by_selector = invoke("child-comp");
    let by_class = invoke("ChildComp");

    assert_eq!(by_class["summary"]["templateNavigation"].as_bool(), Some(true));
    assert_eq!(by_class["query"]["templateRootInterpretation"], "class");
    assert_eq!(by_selector["query"]["templateRootInterpretation"], "selector");
    assert_eq!(by_class["callTree"], by_selector["callTree"]);
    assert_eq!(by_class["callTree"][0]["class"], "ParentComp");
}


#[test]
fn test_callers_template_navigation_prefers_in_scope_class_over_same_text_selector() {
    let definitions = vec![
        angular_class_def(0, "menu", "menu"),
        angular_class_def(1, "SelectorRoot", "menu"),
        angular_class_def(0, "ClassChild", "class-child"),
        angular_class_def(1, "SelectorChild", "selector-child"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.template_children.insert(0, vec!["class-child".to_string()]);
    def_idx.template_children.insert(1, vec!["selector-child".to_string()]);
    def_idx.selector_index.insert("menu".to_string(), vec![0, 1]);
    def_idx.selector_index.insert("class-child".to_string(), vec![2]);
    def_idx.selector_index.insert("selector-child".to_string(), vec![3]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["menu"],
        "direction": "down",
        "depth": 1,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = value["callTree"].as_array().unwrap();

    assert_eq!(value["query"]["templateRootInterpretation"], "class");
    assert_eq!(tree.len(), 1, "{value}");
    assert_eq!(tree[0]["class"], "ClassChild", "{value}");
}


#[test]
fn test_callers_template_navigation_up_falls_back_to_selector_when_class_root_is_out_of_scope() {
    let definitions = vec![
        angular_class_def(0, "ParentComp", "parent-comp"),
        angular_class_def(1, "menu", "menu"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.files[1] = "src/menu.component.spec.ts".to_string();
    def_idx.template_parents.insert("menu".to_string(), vec![0]);
    def_idx.selector_index.insert("menu".to_string(), vec![1]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["menu"],
        "direction": "up",
        "depth": 2,
        "productionOnly": true,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(value["summary"]["templateNavigation"], true);
    assert_eq!(value["query"]["templateRootInterpretation"], "selector");
    assert_eq!(value["callTree"][0]["class"], "ParentComp", "{value}");
}

#[test]
fn test_callers_template_navigation_down_by_selector_resolves_component_root() {
    let definitions = vec![
        angular_class_def(0, "RootComp", "root-selector"),
        angular_class_def(1, "ChildComp", "child-comp"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.template_children.insert(0, vec!["child-comp".to_string()]);
    def_idx.selector_index.insert("root-selector".to_string(), vec![0]);
    def_idx.selector_index.insert("child-comp".to_string(), vec![1]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["root-selector"],
        "direction": "down",
        "depth": 1,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert_eq!(value["summary"]["templateNavigation"], true);
    assert_eq!(value["callTree"][0]["class"], "ChildComp", "{value}");
}


#[test]
fn test_callers_template_navigation_production_only_filters_test_parent() {
    let definitions = vec![
        angular_class_def(0, "ParentComp", "parent-comp"),
        angular_class_def(1, "MockParentComp", "mock-parent-comp"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.files[1] = "src/mock-parent.component.spec.ts".to_string();
    def_idx.template_parents.insert("child-comp".to_string(), vec![0, 1]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["child-comp"],
        "direction": "up",
        "depth": 1,
        "productionOnly": true,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = value["callTree"].as_array().unwrap();

    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0]["class"], "ParentComp");
    assert_eq!(value["summary"]["totalNodes"].as_u64(), Some(1));
    assert_eq!(value["resultStatus"]["scope"]["includesTests"].as_bool(), Some(false));
}


#[test]
fn test_callers_template_navigation_reports_ambiguous_class_root() {
    let definitions = vec![
        angular_class_def(0, "RootComp", "root-primary"),
        angular_class_def(1, "RootComp", "root-secondary"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.files[0] = "src/primary/root.component.ts".to_string();
    def_idx.files[1] = "src/secondary/root.component.ts".to_string();
    def_idx.template_children.insert(0, vec!["first-child".to_string()]);
    def_idx.template_children.insert(1, vec!["second-child".to_string()]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["RootComp"],
        "direction": "down",
        "depth": 1,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let candidates = value["rootResolution"]["candidates"].as_array().unwrap();

    assert!(value["callTree"].as_array().unwrap().is_empty());
    assert_eq!(value["rootResolution"]["reason"], "ambiguous_template_root");
    assert_eq!(value["resultStatus"]["evidenceLevel"], "template_index");
    assert_eq!(value["query"]["templateRootInterpretation"], "class");
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0]["file"], "src/primary/root.component.ts");
    assert_eq!(candidates[1]["file"], "src/secondary/root.component.ts");
}

#[test]
fn test_callers_template_navigation_up_reports_ambiguous_class_root() {
    let definitions = vec![
        angular_class_def(0, "RootComp", "root-primary"),
        angular_class_def(1, "RootComp", "root-secondary"),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["RootComp"],
        "direction": "up",
        "depth": 1,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert!(value["callTree"].as_array().unwrap().is_empty());
    assert_eq!(value["rootResolution"]["reason"], "ambiguous_template_root");
    assert_eq!(value["rootResolution"]["candidates"].as_array().unwrap().len(), 2);
}

#[test]
fn test_callers_template_navigation_down_selector_reports_bounded_ambiguity() {
    let definitions: Vec<_> = (0..12)
        .map(|index| angular_class_def(index % 2, &format!("Root{index}"), "shared-root"))
        .collect();
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.selector_index.insert("shared-root".to_string(), (0..12).collect());
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["shared-root"],
        "direction": "down",
        "depth": 1,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert!(value["callTree"].as_array().unwrap().is_empty());
    assert_eq!(value["rootResolution"]["reason"], "ambiguous_template_root");
    assert_eq!(value["query"]["templateRootInterpretation"], "selector");
    assert_eq!(value["rootResolution"]["totalCandidates"], 12);
    assert_eq!(value["rootResolution"]["candidatesTruncated"], true);
    assert_eq!(value["rootResolution"]["candidates"].as_array().unwrap().len(), 10);
}

#[test]
fn test_callers_template_navigation_reports_root_filtered_out_of_scope() {
    let definitions = vec![angular_class_def(1, "RootComp", "root-comp")];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.files[1] = "src/root.component.spec.ts".to_string();
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["RootComp"],
        "direction": "up",
        "depth": 1,
        "productionOnly": true,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let reasons = value["resultStatus"]["reasons"].as_array().unwrap();

    assert_eq!(value["summary"]["templateNavigation"], true);
    assert!(reasons.iter().any(|reason| reason == "template_root_out_of_scope"), "{value}");
}

#[test]
fn test_callers_template_navigation_ignores_inactive_root_posting() {
    let definitions = vec![
        angular_class_def(0, "RootComp", "active-root"),
        angular_class_def(1, "RootComp", "stale-root"),
        angular_class_def(0, "ChildComp", "child-comp"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.file_index.get_mut(&1).unwrap().clear();
    def_idx.template_children.insert(0, vec!["child-comp".to_string()]);
    def_idx.selector_index.insert("child-comp".to_string(), vec![2]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["RootComp"],
        "direction": "down",
        "depth": 1,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    assert!(value.get("rootResolution").is_none(), "{value}");
    assert_eq!(value["callTree"][0]["class"], "ChildComp", "{value}");
}


#[test]
fn test_callers_template_navigation_scope_disambiguates_class_and_selector_roots() {
    let definitions = vec![
        angular_class_def(0, "RootComp", "root-comp"),
        angular_class_def(1, "RootComp", "root-comp"),
        angular_class_def(0, "ExpectedChild", "expected-child"),
        angular_class_def(1, "MockChild", "mock-child"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.files[1] = "src/root.component.spec.ts".to_string();
    def_idx.template_children.insert(0, vec!["expected-child".to_string()]);
    def_idx.template_children.insert(1, vec!["mock-child".to_string()]);
    def_idx.selector_index.insert("root-comp".to_string(), vec![0, 1]);
    def_idx.selector_index.insert("expected-child".to_string(), vec![2]);
    def_idx.selector_index.insert("mock-child".to_string(), vec![3]);
    let ctx = make_ctx_with_idx(def_idx);

    for (method, interpretation) in [("RootComp", "class"), ("root-comp", "selector")] {
        let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
            "method": [method],
            "direction": "down",
            "depth": 1,
            "productionOnly": true,
            "ext": ["ts"]
        }));
        assert!(!result.is_error);
        let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
        let tree = value["callTree"].as_array().unwrap();

        assert!(value.get("rootResolution").is_none(), "{value}");
        assert_eq!(value["query"]["templateRootInterpretation"], interpretation);
        assert_eq!(tree.len(), 1, "{value}");
        assert_eq!(tree[0]["selector"], "expected-child", "{value}");
        assert_eq!(tree[0]["class"], "ExpectedChild", "{value}");
    }
}


#[test]
fn test_callers_template_navigation_scope_and_decorator_disambiguate_class_root() {
    let definitions = vec![
        angular_class_def(0, "RootComp", "root-comp"),
        class_def(0, "RootComp", vec![]),
        angular_class_def(1, "RootComp", "e2e-root-comp"),
        angular_class_def(2, "RootComp", "mock-root-comp"),
        angular_class_def(3, "RootComp", "js-root-comp"),
        angular_class_def(0, "ExpectedChild", "expected-child"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.files = vec![
        "src/root.component.ts".to_string(),
        "e2e/root.component.ts".to_string(),
        "src/mock-root.component.ts".to_string(),
        "src/root.component.js".to_string(),
    ];
    def_idx.template_children.insert(0, vec!["expected-child".to_string()]);
    def_idx.selector_index.insert("expected-child".to_string(), vec![5]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["RootComp"],
        "direction": "down",
        "depth": 1,
        "excludeDir": ["e2e"],
        "excludeFile": ["mock-root.component.ts"],
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = value["callTree"].as_array().unwrap();

    assert!(value.get("rootResolution").is_none());
    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0]["class"], "ExpectedChild");
}

#[test]
fn test_callers_template_navigation_filters_child_candidates_before_ambiguity() {
    let definitions = vec![
        angular_class_def(0, "RootComp", "root-comp"),
        angular_class_def(0, "ExpectedChild", "child-comp"),
        angular_class_def(1, "E2eChild", "child-comp"),
        angular_class_def(2, "MockChild", "child-comp"),
        angular_class_def(3, "JsChild", "child-comp"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.files = vec![
        "src/root.component.ts".to_string(),
        "e2e/child.component.ts".to_string(),
        "src/mock-child.component.ts".to_string(),
        "src/child.component.js".to_string(),
    ];
    def_idx.template_children.insert(0, vec!["child-comp".to_string()]);
    def_idx.selector_index.insert("child-comp".to_string(), vec![1, 2, 3, 4]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["RootComp"],
        "direction": "down",
        "depth": 1,
        "excludeDir": ["e2e"],
        "excludeFile": ["mock-child.component.ts"],
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = value["callTree"].as_array().unwrap();

    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0]["class"], "ExpectedChild");
    assert!(tree[0].get("resolution").is_none());
}

#[test]
fn test_callers_template_navigation_filters_recursive_nodes_in_both_directions() {
    let definitions = vec![
        angular_class_def(0, "RootComp", "root-comp"),
        angular_class_def(0, "ChildComp", "child-comp"),
        angular_class_def(1, "TestGrandChild", "grand-child"),
    ];
    let mut down_idx = make_def_index(definitions, HashMap::new());
    down_idx.files[1] = "src/test-grand-child.component.spec.ts".to_string();
    down_idx.template_children.insert(0, vec!["child-comp".to_string()]);
    down_idx.template_children.insert(1, vec!["grand-child".to_string()]);
    down_idx.selector_index.insert("child-comp".to_string(), vec![1]);
    down_idx.selector_index.insert("grand-child".to_string(), vec![2]);
    let down_ctx = make_ctx_with_idx(down_idx);

    let down_result = super::super::dispatch_tool(&down_ctx, "xray_callers", &serde_json::json!({
        "method": ["RootComp"],
        "direction": "down",
        "depth": 3,
        "productionOnly": true,
        "ext": ["ts"]
    }));
    assert!(!down_result.is_error);
    let down_value: serde_json::Value =
        serde_json::from_str(&down_result.content[0].text).unwrap();
    let down_tree = down_value["callTree"].as_array().unwrap();
    assert_eq!(down_tree.len(), 1);
    assert!(down_tree[0].get("children").is_none());
    assert_eq!(down_value["summary"]["totalNodes"], 1);

    let definitions = vec![
        angular_class_def(0, "ChildComp", "child-comp"),
        angular_class_def(1, "TestGrandParent", "grand-parent"),
        angular_class_def(0, "TargetComp", "target-comp"),
    ];
    let mut up_idx = make_def_index(definitions, HashMap::new());
    up_idx.files[1] = "src/test-grand-parent.component.spec.ts".to_string();
    up_idx.template_parents.insert("target-comp".to_string(), vec![0]);
    up_idx.template_parents.insert("child-comp".to_string(), vec![1]);
    up_idx.selector_index.insert("child-comp".to_string(), vec![0]);
    up_idx.selector_index.insert("grand-parent".to_string(), vec![1]);
    up_idx.selector_index.insert("target-comp".to_string(), vec![2]);
    let up_ctx = make_ctx_with_idx(up_idx);

    let up_result = super::super::dispatch_tool(&up_ctx, "xray_callers", &serde_json::json!({
        "method": ["target-comp"],
        "direction": "up",
        "depth": 3,
        "productionOnly": true,
        "ext": ["ts"]
    }));
    assert!(!up_result.is_error);
    let up_value: serde_json::Value = serde_json::from_str(&up_result.content[0].text).unwrap();
    let up_tree = up_value["callTree"].as_array().unwrap();
    assert_eq!(up_tree.len(), 1);
    assert_eq!(up_tree[0]["class"], "ChildComp");
    assert!(up_tree[0].get("parents").is_none());
    assert_eq!(up_value["summary"]["totalNodes"], 1);
}

#[test]
fn test_callers_template_navigation_legacy_policy_preserves_root_fan_out() {
    let definitions = vec![
        angular_class_def(0, "RootComp", "first-root"),
        angular_class_def(1, "RootComp", "second-root"),
        angular_class_def(0, "FirstChild", "first-child"),
        angular_class_def(1, "SecondChild", "second-child"),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.template_children.insert(0, vec!["first-child".to_string()]);
    def_idx.template_children.insert(1, vec!["second-child".to_string()]);
    def_idx.selector_index.insert("first-child".to_string(), vec![2]);
    def_idx.selector_index.insert("second-child".to_string(), vec![3]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["RootComp"],
        "direction": "down",
        "depth": 1,
        "ambiguityPolicy": "legacy",
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let value: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let mut selectors: Vec<_> = value["callTree"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["selector"].as_str().unwrap())
        .collect();
    selectors.sort_unstable();

    assert_eq!(selectors, vec!["first-child", "second-child"]);
    assert_eq!(value["summary"]["legacyAmbiguousRootFanOut"], true);
}


#[test]
fn test_callers_template_navigation_next_step_hint_uses_repo_relative_path_with_duplicate_basename() {
    let definitions = vec![
        class_def(0, "ParentComp", vec![]),
        class_def(1, "ChildComp", vec![]),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    def_idx.root = "C:/Repos/AngularApp".to_string();
    def_idx.files = vec![
        "C:/Repos/AngularApp/src/features/OrderController.ts".to_string(),
        "C:/Repos/AngularApp/src/legacy/OrderController.ts".to_string(),
    ];
    def_idx.template_children.insert(0, vec!["child-comp".to_string()]);
    def_idx.template_parents.insert("child-comp".to_string(), vec![0]);
    def_idx.selector_index.insert("parent-comp".to_string(), vec![0]);
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["child-comp"],
        "direction": "up",
        "depth": 3,
        "ext": ["ts"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["nextStepHint"].as_str().unwrap();

    assert!(hint.contains("No equivalent xray_definitions query"), "{hint}");
    assert!(v["summary"].get("nextStepQuery").is_none());
    assert!(
        !hint.contains("file=[\"OrderController.ts\"]"),
        "basename-only hint would be ambiguous: {}",
        hint
    );

    assert!(
        !hint.contains("C:/Repos/AngularApp"),
        "absolute hint should be stripped to a repo-relative path: {}",
        hint
    );
}

#[test]
fn test_callers_next_step_hint_generic_fallback_for_normal_call_tree() {
    let definitions = vec![class_def(0, "OrderService", vec![])];
    let def_idx = make_def_index(definitions, HashMap::new());
    let ctx = make_ctx_with_idx(def_idx);

    let result = super::super::dispatch_tool(&ctx, "xray_callers", &serde_json::json!({
        "method": ["process"],
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["nextStepHint"].as_str().unwrap();

    assert!(v["summary"].get("templateNavigation").is_none());
    assert_eq!(hint, "Next: if needed, xray_definitions for selected source or xray_grep for text references.");
}


#[test]
fn test_find_template_parents_multiple() {
    // Selector appears in two parents
    let definitions = vec![
        class_def(0, "ParentA", vec![]),  // idx 0
        class_def(0, "ParentB", vec![]),  // idx 1
        class_def(0, "SharedChild", vec![]),   // idx 2
    ];
    let def_idx = {
        let mut idx = make_def_index(definitions, HashMap::new());
        idx.template_children.insert(0, vec!["shared-child".to_string()]);
        idx.template_children.insert(1, vec!["shared-child".to_string()]);
        idx.template_parents.insert("shared-child".to_string(), vec![0, 1]);
        idx
    };

    let mut visited = HashSet::new();
    let result = find_template_parents("shared-child", 3, 0, &def_idx, &mut visited);
    assert_eq!(result.len(), 2, "Should find 2 parents using the selector");
    let parent_names: Vec<&str> = result.iter().filter_map(|n| n["class"].as_str()).collect();
    assert!(parent_names.contains(&"ParentA"));
    assert!(parent_names.contains(&"ParentB"));
}

#[test]
fn test_find_template_parents_recursive_depth() {
    // grandchild → child → parent
    // Searching UP from "grand-child" with depth=3 should find:
    //   level 1: ChildComp (direct parent)
    //   level 2: GrandParent (parent of ChildComp, nested in "parents")
    let definitions = vec![
        class_def(0, "GrandParent", vec![]),   // idx 0
        class_def(0, "ChildComp", vec![]),      // idx 1
        class_def(0, "GrandChild", vec![]),     // idx 2
    ];
    let def_idx = {
        let mut idx = make_def_index(definitions, HashMap::new());
        // GrandParent uses child-comp in its template
        idx.template_children.insert(0, vec!["child-comp".to_string()]);
        // ChildComp uses grand-child in its template
        idx.template_children.insert(1, vec!["grand-child".to_string()]);
        idx.template_parents.insert("child-comp".to_string(), vec![0]);
        idx.template_parents.insert("grand-child".to_string(), vec![1]);
        // Register selectors
        idx.selector_index.insert("grand-parent".to_string(), vec![0]);
        idx.selector_index.insert("child-comp".to_string(), vec![1]);
        idx.selector_index.insert("grand-child".to_string(), vec![2]);
        idx
    };

    // Search UP from "grand-child" with depth=3
    let mut visited = HashSet::new();
    let result = find_template_parents("grand-child", 3, 0, &def_idx, &mut visited);

    // Level 1: ChildComp is a direct parent (its template contains "grand-child")
    assert!(result.iter().any(|n| n["class"].as_str() == Some("ChildComp")),
        "Should find ChildComp as direct parent, got {:?}", result);

    // Level 2: GrandParent is a grandparent, nested in ChildComp's "parents" field
    let child_node = result.iter().find(|n| n["class"].as_str() == Some("ChildComp")).unwrap();
    let grandparents = child_node["parents"].as_array()
        .expect("ChildComp should have 'parents' field with grandparents");
    assert!(grandparents.iter().any(|p| p["class"].as_str() == Some("GrandParent")),
        "Should find GrandParent as grandparent (depth 2). Got parents: {:?}", grandparents);
}

#[test]
fn test_find_template_parents_respects_max_depth() {
    // Same 3-level hierarchy, but depth=1 should only return direct parent
    let definitions = vec![
        class_def(0, "GrandParent", vec![]),   // idx 0
        class_def(0, "ChildComp", vec![]),      // idx 1
        class_def(0, "GrandChild", vec![]),     // idx 2
    ];
    let def_idx = {
        let mut idx = make_def_index(definitions, HashMap::new());
        idx.template_children.insert(0, vec!["child-comp".to_string()]);
        idx.template_children.insert(1, vec!["grand-child".to_string()]);
        idx.template_parents.insert("child-comp".to_string(), vec![0]);
        idx.template_parents.insert("grand-child".to_string(), vec![1]);
        idx.selector_index.insert("grand-parent".to_string(), vec![0]);
        idx.selector_index.insert("child-comp".to_string(), vec![1]);
        idx.selector_index.insert("grand-child".to_string(), vec![2]);
        idx
    };

    let mut visited = HashSet::new();
    let result = find_template_parents("grand-child", 1, 0, &def_idx, &mut visited);

    // depth=1: only direct parent, no recursion
    assert_eq!(result.len(), 1, "Should find exactly 1 parent with depth=1");
    assert_eq!(result[0]["class"].as_str().unwrap(), "ChildComp");
    assert!(result[0].get("parents").is_none(),
        "With depth=1, should NOT recurse to find grandparents");
}

#[test]
fn test_find_template_parents_cyclic() {
    // CompA uses comp-b, CompB uses comp-a — upward should not infinite loop
    let definitions = vec![
        class_def(0, "CompA", vec![]),  // idx 0
        class_def(0, "CompB", vec![]),  // idx 1
    ];
    let def_idx = {
        let mut idx = make_def_index(definitions, HashMap::new());
        idx.template_children.insert(0, vec!["comp-b".to_string()]);
        idx.template_children.insert(1, vec!["comp-a".to_string()]);
        idx.template_parents.insert("comp-b".to_string(), vec![0]);
        idx.template_parents.insert("comp-a".to_string(), vec![1]);
        idx.selector_index.insert("comp-a".to_string(), vec![0]);
        idx.selector_index.insert("comp-b".to_string(), vec![1]);
        idx
    };

    let mut visited = HashSet::new();
    let result = find_template_parents("comp-a", 10, 0, &def_idx, &mut visited);
    // Should find CompB as parent (uses comp-a), then CompB's selector is comp-b,
    // searching for comp-b finds CompA as parent, but comp-a is already visited → stops
    assert!(!result.is_empty(), "Should find at least CompB as parent");
    // Should not panic or infinite loop
}

#[test]
fn test_find_template_parents_not_found() {
    // Non-existent selector → empty result
    let definitions = vec![
        class_def(0, "SomeComp", vec![]),  // idx 0
    ];
    let def_idx = {
        let mut idx = make_def_index(definitions, HashMap::new());
        idx.template_children.insert(0, vec!["existing-child".to_string()]);
        idx
    };

    let mut visited = HashSet::new();
    let result = find_template_parents("nonexistent-selector", 3, 0, &def_idx, &mut visited);
    assert!(result.is_empty(), "Non-existent selector should return empty");
}

// ─── Test: F-10 fix — class filter preserved during upward recursion ──

#[test]
fn test_caller_tree_preserves_class_filter_during_recursion() {
    // Scenario: We search for callers of ClassA.Process() (a common method name).
    // ClassB.Handle() calls classA.Process() → this is a valid caller at depth 0.
    // ClassC.Run() calls classB.Handle() → this is a valid caller at depth 1.
    // ClassD.Execute() also has a method named "Handle" but it's ClassD.Handle(),
    //   NOT ClassB.Handle(). Without the fix (passing None at recursion), depth 1
    //   would find ClassD.Execute() as a false positive because it searches for
    //   ALL "Handle" methods without class scoping.
    //
    // With the fix: at depth 1, we search for callers of "Handle" with class filter
    // "ClassB" (the caller's parent), so ClassD.Execute() is correctly excluded.

    use crate::{ContentIndex, Posting};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::path::PathBuf;

    // --- Definition Index ---
    let definitions = vec![
        // idx 0: class ClassA
        DefinitionEntry { file_id: 0, name: "ClassA".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 50, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 1: ClassA.Process (target method)
        DefinitionEntry { file_id: 0, name: "Process".to_string(), kind: DefinitionKind::Method, line_start: 10, line_end: 20, parent: Some("ClassA".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 2: class ClassB
        DefinitionEntry { file_id: 1, name: "ClassB".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 50, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 3: ClassB.Handle (calls ClassA.Process)
        DefinitionEntry { file_id: 1, name: "Handle".to_string(), kind: DefinitionKind::Method, line_start: 10, line_end: 30, parent: Some("ClassB".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 4: class ClassC
        DefinitionEntry { file_id: 2, name: "ClassC".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 50, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 5: ClassC.Run (calls ClassB.Handle)
        DefinitionEntry { file_id: 2, name: "Run".to_string(), kind: DefinitionKind::Method, line_start: 10, line_end: 30, parent: Some("ClassC".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 6: class ClassD (unrelated class with same method name "Handle")
        DefinitionEntry { file_id: 3, name: "ClassD".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 50, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 7: ClassD.Handle (DIFFERENT method, same name — should NOT appear)
        DefinitionEntry { file_id: 3, name: "Handle".to_string(), kind: DefinitionKind::Method, line_start: 10, line_end: 30, parent: Some("ClassD".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 8: class ClassE
        DefinitionEntry { file_id: 4, name: "ClassE".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 50, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 9: ClassE.Execute (calls ClassD.Handle — should NOT be in results)
        DefinitionEntry { file_id: 4, name: "Execute".to_string(), kind: DefinitionKind::Method, line_start: 10, line_end: 30, parent: Some("ClassE".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
    ];

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    // ClassB.Handle calls ClassA.Process at line 20
    method_calls.insert(3, vec![
        CallSite { method_name: "Process".to_string(), receiver_type: Some("ClassA".to_string()), line: 20, call_kind: Default::default(), receiver_is_generic: false },
    ]);
    // ClassC.Run calls ClassB.Handle at line 15
    method_calls.insert(5, vec![
        CallSite { method_name: "Handle".to_string(), receiver_type: Some("ClassB".to_string()), line: 15, call_kind: Default::default(), receiver_is_generic: false },
    ]);
    // ClassE.Execute calls ClassD.Handle at line 15
    method_calls.insert(9, vec![
        CallSite { method_name: "Handle".to_string(), receiver_type: Some("ClassD".to_string()), line: 15, call_kind: Default::default(), receiver_is_generic: false },
    ]);

    // Build def index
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

    let files_list = vec![
        "src/ClassA.cs".to_string(),
        "src/ClassB.cs".to_string(),
        "src/ClassC.cs".to_string(),
        "src/ClassD.cs".to_string(),
        "src/ClassE.cs".to_string(),
    ];
    for (i, f) in files_list.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(f)), i as u32);
    }

    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        files: files_list.clone(),
        definitions,
        name_index,
        kind_index,
        file_index,
        path_to_id,
        method_calls,
        ..Default::default()
    };

    // --- Content Index ---
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    // "process" appears in file 0 (definition) and file 1 (ClassB calls it)
    index.insert("process".to_string(), vec![
        Posting { file_id: 0, lines: vec![10] },
        Posting { file_id: 1, lines: vec![20] },
    ]);
    // "handle" appears in files 1, 2, 3, 4
    index.insert("handle".to_string(), vec![
        Posting { file_id: 1, lines: vec![10] },  // definition of ClassB.Handle
        Posting { file_id: 2, lines: vec![15] },  // ClassC calls ClassB.Handle
        Posting { file_id: 3, lines: vec![10] },  // definition of ClassD.Handle
        Posting { file_id: 4, lines: vec![15] },  // ClassE calls ClassD.Handle
    ]);
    // Class name tokens for pre-filtering
    index.insert("classa".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![20] },
    ]);
    index.insert("classb".to_string(), vec![
        Posting { file_id: 1, lines: vec![1] },
        Posting { file_id: 2, lines: vec![15] },
    ]);
    index.insert("classd".to_string(), vec![
        Posting { file_id: 3, lines: vec![1] },
        Posting { file_id: 4, lines: vec![15] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50; 5],
        ..Default::default()
    };

    // --- Run build_caller_tree with depth=3 ---
    let visited = VisitedMethods::default();
    let limits = CallerLimits { max_callers_per_level: 50, max_total_nodes: 200 };
    let node_count = AtomicUsize::new(0);

    let impact_truncated = AtomicBool::new(false);

    let caller_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::DirectOnly,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 3,
        visited,
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let callers = builder.build(
        "Process",
        Some("ClassA"),
        0,  // depth 3: should find ClassB.Handle (depth 0) → ClassC.Run (depth 1)
        &[],
    );

    // Depth 0: should find ClassB.Handle as the caller of ClassA.Process
    assert_eq!(callers.len(), 1, "Expected 1 caller at depth 0, got {}: {:?}", callers.len(), callers);
    assert_eq!(callers[0]["method"].as_str().unwrap(), "Handle");
    assert_eq!(callers[0]["class"].as_str().unwrap(), "ClassB");

    // Depth 1: ClassB.Handle should have ClassC.Run as its caller
    let sub_callers = callers[0]["callers"].as_array()
        .expect("ClassB.Handle should have sub-callers");
    assert_eq!(sub_callers.len(), 1, "Expected 1 sub-caller of ClassB.Handle, got {}: {:?}", sub_callers.len(), sub_callers);
    assert_eq!(sub_callers[0]["method"].as_str().unwrap(), "Run");
    assert_eq!(sub_callers[0]["class"].as_str().unwrap(), "ClassC");

    // CRITICAL: ClassE.Execute should NOT appear anywhere in the tree.
    // It calls ClassD.Handle, not ClassB.Handle. Without the F-10 fix,
    // it would appear as a false positive because the class filter was
    // dropped at depth > 0.
    let total_nodes = node_count.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(total_nodes, 2, "Should have exactly 2 nodes (ClassB.Handle + ClassC.Run), got {}", total_nodes);
}

// ─── F-1: Hint when 0 callers with class filter ─────────────────

#[test]
fn test_xray_callers_hint_when_empty_with_class_filter() {
    // When class filter is set and callTree is empty, response should include a hint
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());

    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        files: vec!["src/OrderController.ts".to_string()],
        index: HashMap::new(),
        total_tokens: 0,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![0],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    // Search for callers of a method with a class filter that yields 0 results
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process"],
        "class": "NonExistentClass",
        "depth": 1
    }));
    assert!(!result.is_error, "Should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v.get("hint").is_some(),
        "Should have hint when callTree is empty with class filter. Got: {}",
        serde_json::to_string_pretty(&v).unwrap());
    let hint = v["hint"].as_str().unwrap();
    assert!(hint.contains("class"), "Hint should mention class parameter");
}

#[test]
fn test_xray_callers_no_hint_without_class_filter() {
    // When no class filter is set, no hint should appear even if tree is empty
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());

    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        files: vec!["src/OrderController.ts".to_string()],
        index: HashMap::new(),
        total_tokens: 0,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![0],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    // Search without class filter — no hint expected
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["nonexistentmethod"],
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v.get("hint").is_none(),
        "Should NOT have hint when no class filter is set");
}

#[test]
fn test_xray_callers_no_hint_when_results_found() {
    // When callers ARE found with class filter, no hint should appear
    use crate::{ContentIndex, Posting};
    use std::path::PathBuf;

    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
        class_def(1, "Consumer", vec![]),
        method_def(1, "run", "Consumer", 5, 20),
    ];

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(3, vec![
        CallSite {
            method_name: "process".to_string(),
            receiver_type: Some("OrderService".to_string()),
            line: 10,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let mut def_idx = make_def_index(definitions, method_calls);
    def_idx.path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/OrderController.ts")), 0);
    def_idx.path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/OrderValidator.ts")), 1);

    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    index.insert("process".to_string(), vec![
        Posting { file_id: 0, lines: vec![5] },
        Posting { file_id: 1, lines: vec![10] },
    ]);
    index.insert("orderservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![10] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "src/OrderController.ts".to_string(),
            "src/OrderValidator.ts".to_string(),
        ],
        index,
        total_tokens: 100,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![50, 50],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process"],
        "class": "OrderService",
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = v["callTree"].as_array().unwrap();
    if !tree.is_empty() {
        assert!(v.get("hint").is_none(),
            "Should NOT have hint when callers are found");
    }
}

// ─── Test 23: resolve_call_site resolves via base_types (existing behavior preserved) ──

#[test]
fn test_resolve_call_site_via_base_types() {
    // IDataModelService.getData() should resolve to DataModelWebService.getData()
    // via base_types in the class definition
    let definitions = vec![
        class_def(0, "DataModelWebService", vec!["IDataModelService"]), // idx 0
        method_def(0, "getData", "DataModelWebService", 10, 30),       // idx 1
    ];

    let def_idx = make_def_index(definitions, HashMap::new());

    let call = CallSite {
        method_name: "getData".to_string(),
        receiver_type: Some("IDataModelService".to_string()),
        line: 5,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };

    let resolved = resolve_call_site(&call, &def_idx, None);
    assert!(!resolved.is_empty(),
        "IDataModelService.getData() should resolve to DataModelWebService.getData via base_types");
}

// ═══════════════════════════════════════════════════════════════════
// SQL Caller Tests — SP/SqlFunction integration with xray_callers
// ═══════════════════════════════════════════════════════════════════

/// Helper: create a DefinitionEntry for a stored procedure.
/// `schema` becomes the `parent` (analogous to class in C#/TS).
fn sp_def(file_id: u32, name: &str, schema: Option<&str>, line_start: u32, line_end: u32) -> DefinitionEntry {
    DefinitionEntry {
        file_id,
        name: name.to_string(),
        kind: DefinitionKind::StoredProcedure,
        line_start,
        line_end,
        parent: schema.map(|s| s.to_string()),
        signature: None,
        modifiers: vec![],
        attributes: vec![],
        base_types: vec![],
    }
}

/// Helper: create a DefinitionEntry for a SQL function.
fn sqlfn_def(file_id: u32, name: &str, schema: Option<&str>, line_start: u32, line_end: u32) -> DefinitionEntry {
    DefinitionEntry {
        file_id,
        name: name.to_string(),
        kind: DefinitionKind::SqlFunction,
        line_start,
        line_end,
        parent: schema.map(|s| s.to_string()),
        signature: None,
        modifiers: vec![],
        attributes: vec![],
        base_types: vec![],
    }
}

/// Helper: create a DefinitionEntry for a SQL table (should NOT appear in caller results).
fn table_def(file_id: u32, name: &str, schema: Option<&str>, line_start: u32, line_end: u32) -> DefinitionEntry {
    DefinitionEntry {
        file_id,
        name: name.to_string(),
        kind: DefinitionKind::Table,
        line_start,
        line_end,
        parent: schema.map(|s| s.to_string()),
        signature: None,
        modifiers: vec![],
        attributes: vec![],
        base_types: vec![],
    }
}

// ─── SQL Test 1: resolve_call_site resolves EXEC to SP definition ──

#[test]
fn test_resolve_call_site_sql_exec() {
    // SP usp_ProcessBatch calls EXEC [Sales].[usp_ValidateOrder]
    // Should resolve to the SP definition in Sales schema
    let definitions = vec![
        sp_def(0, "usp_ProcessBatch", Some("dbo"), 1, 50),      // idx 0
        sp_def(1, "usp_ValidateOrder", Some("Sales"), 1, 30),   // idx 1
    ];
    let def_idx = make_def_index(definitions, HashMap::new());

    let call = CallSite {
        method_name: "usp_ValidateOrder".to_string(),
        receiver_type: Some("Sales".to_string()),
        line: 10,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };

    let resolved = resolve_call_site(&call, &def_idx, Some("dbo"));
    assert_eq!(resolved.len(), 1, "EXEC [Sales].[usp_ValidateOrder] should resolve to 1 SP");
    assert_eq!(def_idx.definitions[resolved[0] as usize].name, "usp_ValidateOrder");
    assert_eq!(def_idx.definitions[resolved[0] as usize].parent.as_deref(), Some("Sales"));
}

// ─── SQL Test 2: resolve_call_site does NOT resolve FROM to Table ──

#[test]
fn test_resolve_call_site_sql_table_excluded() {
    // SP calls FROM [dbo].[Orders] — relation call sites never resolve to routines
    let definitions = vec![
        sp_def(0, "usp_GetOrders", Some("dbo"), 1, 30),    // idx 0
        table_def(1, "Orders", Some("dbo"), 1, 10),         // idx 1
    ];
    let def_idx = make_def_index(definitions, HashMap::new());

    let call = CallSite {
        method_name: "Orders".to_string(),
        receiver_type: Some("dbo".to_string()),
        line: 5,
        call_kind: CallSiteKind::SqlRelation,
        receiver_is_generic: false,
    };

    let resolved = resolve_call_site(&call, &def_idx, Some("dbo"));
    assert!(resolved.is_empty(),
        "FROM [dbo].[Orders] should NOT resolve to Table definition (tables excluded from callers)");
}

// ─── SQL Test 3: find_containing_method finds containing SP ──

#[test]
fn test_find_containing_method_sql_sp() {
    // A call site at line 15 is inside SP usp_ProcessBatch (lines 1-50)
    let definitions = vec![
        sp_def(0, "usp_ProcessBatch", Some("dbo"), 1, 50),   // idx 0
    ];
    let def_idx = make_def_index(definitions, HashMap::new());

    let result = find_containing_method(&def_idx, 0, 15);
    assert!(result.is_some(), "Should find SP containing line 15");
    let (name, parent, line_start, _di) = result.unwrap();
    assert_eq!(name, "usp_ProcessBatch");
    assert_eq!(parent.as_deref(), Some("dbo"), "SP parent should be the schema name");
    assert_eq!(line_start, 1);
}

// ─── SQL Test 4: build_callee_tree (direction=down) for SP ──

#[test]
fn test_sql_callee_tree_exec_dependencies() {
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    // usp_ProcessBatch (dbo) calls:
    //   EXEC [Sales].[usp_ValidateOrder]
    //   EXEC [dbo].[usp_ReserveStock]
    //   FROM [dbo].[Orders] (table — should NOT appear)
    let definitions = vec![
        sp_def(0, "usp_ProcessBatch", Some("dbo"), 1, 50),      // idx 0
        sp_def(1, "usp_ValidateOrder", Some("Sales"), 1, 30),   // idx 1
        sp_def(2, "usp_ReserveStock", Some("dbo"), 1, 25),      // idx 2
        table_def(3, "Orders", Some("dbo"), 1, 5),               // idx 3
    ];

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(0, vec![
        CallSite { method_name: "usp_ValidateOrder".to_string(), receiver_type: Some("Sales".to_string()), line: 10, call_kind: Default::default(), receiver_is_generic: false },
        CallSite { method_name: "usp_ReserveStock".to_string(), receiver_type: Some("dbo".to_string()), line: 20, call_kind: Default::default(), receiver_is_generic: false },
        CallSite { method_name: "Orders".to_string(), receiver_type: Some("dbo".to_string()), line: 15, call_kind: Default::default(), receiver_is_generic: false },
    ]);

    // Build DefinitionIndex with proper .sql files
    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();

    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }

    let files_list = vec![
        "sql/usp_ProcessBatch.sql".to_string(),
        "sql/usp_ValidateOrder.sql".to_string(),
        "sql/usp_ReserveStock.sql".to_string(),
        "sql/Orders.sql".to_string(),
    ];

    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        created_at: 0,
        extensions: vec!["sql".to_string()],
        files: files_list,
        definitions,
        name_index,
        kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index,
        path_to_id: HashMap::new(),
        method_calls,
        ..Default::default()
    };

    let visited = VisitedMethods::default();
    let limits = CallerLimits { max_callers_per_level: 50, max_total_nodes: 200 };
    let node_count = AtomicUsize::new(0);

    let empty_ci = crate::ContentIndex::default();
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        content_index: &empty_ci,
        ext_filter: "sql",
        resolution_policy: ResolutionPolicy::DirectOnly,
        ext_filter_list: super::utils::prepare_ext_filter("sql"),
        ..CallerTreeContext::test_default(&empty_ci, &def_idx, &limits, &node_count, &impact_truncated)
    };

    let mut callee_builder = CalleeTreeBuilder {
        ctx: &caller_ctx,
        csharp_imports: CSharpDownImports::default(),
        max_depth: 3,
        visited,
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        total_limit_hit: false,
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let callees = callee_builder.build("usp_ProcessBatch", Some("dbo"), 0);

    // Should find 2 SP callees (usp_ValidateOrder and usp_ReserveStock)
    // Should NOT find Orders (Table kind excluded)
    assert_eq!(callees.len(), 2, "Should have 2 SP callees, got {:?}", callees);

    let callee_names: Vec<&str> = callees.iter()
        .map(|c| c["method"].as_str().unwrap())
        .collect();
    assert!(callee_names.contains(&"usp_ValidateOrder"), "Should find usp_ValidateOrder");
    assert!(callee_names.contains(&"usp_ReserveStock"), "Should find usp_ReserveStock");
    assert!(!callee_names.contains(&"Orders"), "Table Orders should NOT be in callees");
}

// ─── SQL Test 5: build_caller_tree (direction=up) for SP ──

#[test]
fn test_sql_caller_tree_who_calls_sp() {
    use crate::{ContentIndex, Posting};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::path::PathBuf;

    // usp_ProcessBatch (dbo) calls EXEC [Sales].[usp_ValidateOrder]
    // Question: who calls usp_ValidateOrder? → answer: usp_ProcessBatch
    let definitions = vec![
        sp_def(0, "usp_ProcessBatch", Some("dbo"), 1, 50),      // idx 0
        sp_def(1, "usp_ValidateOrder", Some("Sales"), 1, 30),   // idx 1
    ];

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(0, vec![
        CallSite {
            method_name: "usp_ValidateOrder".to_string(),
            receiver_type: Some("Sales".to_string()),
            line: 20,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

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

    let files_list = vec![
        "sql/usp_ProcessBatch.sql".to_string(),
        "sql/usp_ValidateOrder.sql".to_string(),
    ];
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("sql/usp_ProcessBatch.sql")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("sql/usp_ValidateOrder.sql")), 1);

    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        created_at: 0,
        extensions: vec!["sql".to_string()],
        files: files_list.clone(),
        definitions,
        name_index,
        kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index,
        path_to_id,
        method_calls,
        ..Default::default()
    };

    // Content index: "usp_validateorder" appears in file 0 (call) and file 1 (definition)
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    index.insert("usp_validateorder".to_string(), vec![
        Posting { file_id: 0, lines: vec![20] },   // call in usp_ProcessBatch
        Posting { file_id: 1, lines: vec![1] },     // definition
    ]);
    index.insert("sales".to_string(), vec![
        Posting { file_id: 0, lines: vec![20] },
        Posting { file_id: 1, lines: vec![1] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 50,
        extensions: vec!["sql".to_string()],
        file_token_counts: vec![25, 25],
        ..Default::default()
    };

    let visited = VisitedMethods::default();
    let limits = CallerLimits { max_callers_per_level: 50, max_total_nodes: 200 };
    let node_count = AtomicUsize::new(0);

    let impact_truncated = AtomicBool::new(false);

    let caller_ctx = CallerTreeContext {
        ext_filter: "sql",
        resolution_policy: ResolutionPolicy::DirectOnly,
        ext_filter_list: super::utils::prepare_ext_filter("sql"),
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };

    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 3,
        visited,
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let callers = builder.build(
        "usp_ValidateOrder",
        Some("Sales"),
        0,
        &[],
    );

    assert_eq!(callers.len(), 1, "Expected 1 caller of usp_ValidateOrder, got {:?}", callers);
    assert_eq!(callers[0]["method"].as_str().unwrap(), "usp_ProcessBatch");
    assert_eq!(callers[0]["file"].as_str().unwrap(), "usp_ProcessBatch.sql");
}


#[test]
fn test_sql_function_definition_is_not_reported_as_unscoped_self_caller() {
    use crate::{ContentIndex, Posting};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    let definitions = vec![sqlfn_def(0, "ufn_WR_Value", Some("dbo"), 1, 6)];
    let mut name_index = HashMap::new();
    name_index.insert("ufn_wr_value".to_string(), vec![0]);
    let mut kind_index = HashMap::new();
    kind_index.insert(DefinitionKind::SqlFunction, vec![0]);
    let mut file_index = HashMap::new();
    file_index.insert(0, vec![0]);
    let mut path_to_id = HashMap::new();
    path_to_id.insert(
        crate::path_identity_key(&PathBuf::from("sql/functions.sql")),
        0,
    );
    let mut method_calls = HashMap::new();
    method_calls.insert(0, Vec::new());

    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        created_at: 0,
        extensions: vec!["sql".to_string()],
        files: vec!["sql/functions.sql".to_string()],
        definitions,
        name_index,
        kind_index,
        file_index,
        path_to_id,
        method_calls,
        ..Default::default()
    };

    let mut index = HashMap::new();
    index.insert(
        "ufn_wr_value".to_string(),
        vec![Posting {
            file_id: 0,
            lines: vec![2],
        }],
    );
    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec!["sql/functions.sql".to_string()],
        index,
        total_tokens: 1,
        extensions: vec!["sql".to_string()],
        file_token_counts: vec![1],
        ..Default::default()
    };

    let limits = CallerLimits {
        max_callers_per_level: 50,
        max_total_nodes: 200,
    };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        ext_filter: "sql",
        resolution_policy: ResolutionPolicy::DirectOnly,
        ext_filter_list: super::utils::prepare_ext_filter("sql"),
        ..CallerTreeContext::test_default(
            &content_index,
            &def_idx,
            &limits,
            &node_count,
            &impact_truncated,
        )
    };
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 3,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };

    let callers = builder.build("ufn_WR_Value", None, 0, &[]);
    assert!(callers.is_empty(), "definition must not be a self-caller: {callers:?}");
}


#[test]
fn test_sql_routine_without_call_edges_is_non_exhaustive_with_sql_only_reasons() {
    let definitions = vec![
        sp_def(0, "usp_WR_Root", Some("dbo"), 1, 10),
        sqlfn_def(0, "ufn_WR_Value", Some("dbo"), 12, 20),
    ];
    let mut name_index = HashMap::new();
    name_index.insert("usp_wr_root".to_string(), vec![0]);
    name_index.insert("ufn_wr_value".to_string(), vec![1]);
    let mut kind_index = HashMap::new();
    kind_index.insert(DefinitionKind::StoredProcedure, vec![0]);
    kind_index.insert(DefinitionKind::SqlFunction, vec![1]);
    let mut file_index = HashMap::new();
    file_index.insert(0, vec![0, 1]);

    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        created_at: 0,
        extensions: vec!["sql".to_string()],
        files: vec!["sql/routines.sql".to_string()],
        definitions,
        name_index,
        kind_index,
        file_index,
        ..Default::default()
    };
    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        files: vec!["sql/routines.sql".to_string()],
        extensions: vec!["sql".to_string()],
        file_token_counts: vec![0],
        ..Default::default()
    };
    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    for methods in [
        serde_json::json!(["usp_WR_Root"]),
        serde_json::json!(["usp_WR_Root", "ufn_WR_Value"]),
    ] {
        let result = handle_xray_callers(
            &ctx,
            &serde_json::json!({
                "method": methods,
                "class": "dbo",
                "direction": "down",
                "ext": ["sql"],
                "depth": 1
            }),
        );
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: serde_json::Value =
            serde_json::from_str(&result.content[0].text).unwrap();
        let status = &output["resultStatus"];
        assert_eq!(status["status"], "partial", "{output:#}");
        assert_eq!(status["complete"], false, "{output:#}");
        assert_eq!(status["safeForExhaustiveClaims"], false, "{output:#}");
        assert_eq!(status["totalKnown"], false, "{output:#}");
        let reasons = status["reasons"].as_array().unwrap();
        assert!(
            reasons
                .iter()
                .any(|reason| reason == "no_call_graph_matches"),
            "{output:#}"
        );
        assert!(
            reasons
                .iter()
                .any(|reason| reason == "sql_routine_call_graph_best_effort"),
            "{output:#}"
        );
        assert!(
            reasons.iter().all(|reason| matches!(
                reason.as_str(),
                Some("no_call_graph_matches" | "sql_routine_call_graph_best_effort")
            )),
            "non-SQL reason leaked into SQL status: {output:#}"
        );
    }
}


#[test]
fn test_sql_function_call_graph_uses_parser_emitted_edges_end_to_end() {
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    let temp = tempfile::tempdir().unwrap();
    let source = r#"
CREATE FUNCTION [dbo].[ufn_WR_Value](@Id INT)
RETURNS INT
AS
BEGIN
    RETURN @Id + 1
END
GO
CREATE FUNCTION [dbo].[ufn_WR_Recurse](@Id INT)
RETURNS INT
AS
BEGIN
    RETURN CASE WHEN @Id <= 0 THEN 0 ELSE [dbo].[ufn_WR_Recurse](@Id - 1) END
END
GO
CREATE FUNCTION [Payload].[value](@Id INT)
RETURNS INT
AS
BEGIN
    RETURN @Id
END
GO
CREATE FUNCTION [Geom].[STDistance](@Id INT)
RETURNS INT
AS
BEGIN
    RETURN @Id
END
GO
CREATE PROCEDURE [dbo].[usp_WR_Xml]
AS
BEGIN
    DECLARE @Payload XML = '<root id="1" />'
    SELECT @Payload.value('(/root/@id)[1]', 'int')
    SELECT Payload.value('(/root/@id)[1]', 'int')
    SELECT XmlColumn.value('(/root/@id)[1]', 'int') FROM [dbo].[XmlDocs]
    SELECT Geom.STDistance(OtherGeom)
END
GO
CREATE PROCEDURE [dbo].[TargetProc]
AS
BEGIN
    SELECT 1
END
GO
CREATE PROCEDURE [dbo].[RealCaller]
AS
BEGIN
    EXEC [dbo].[TargetProc]
END
GO
CREATE PROCEDURE [dbo].[StringOnly]
AS
BEGIN
    DECLARE @sql NVARCHAR(MAX) = N'EXEC [dbo].[TargetProc]'
END
GO
CREATE PROCEDURE [dbo].[LineCommentOnly]
AS
BEGIN
    -- EXEC [dbo].[TargetProc]
    SELECT 1
END
GO
CREATE PROCEDURE [dbo].[BlockCommentOnly]
AS
BEGIN
    /* EXEC [dbo].[TargetProc] */
    SELECT 1
END
GO
CREATE PROCEDURE [dbo].[Odd Three]
AS
BEGIN
    SELECT 3
END
GO
CREATE PROCEDURE [dbo].[Odd Four]
AS
BEGIN
    SELECT 4
END
GO
CREATE PROCEDURE [dbo].[Calls Three]
AS
BEGIN
    EXEC [dbo].[Odd Three]
END
GO
CREATE PROCEDURE [dbo].[Calls Four]
AS
BEGIN
    EXEC [dbo].[Odd Four]
END
GO
CREATE PROCEDURE [sales].[Shared Name]
AS
BEGIN
    SELECT 5
END
GO
CREATE PROCEDURE [ops].[Shared Name]
AS
BEGIN
    SELECT 6
END
GO
CREATE PROCEDURE [sales].[Sales Caller]
AS
BEGIN
    EXEC [sales].[Shared Name]
END
GO
CREATE PROCEDURE [ops].[Ops Caller]
AS
BEGIN
    EXEC [ops].[Shared Name]
END
GO
ALTER PROCEDURE [dbo].[Alter Target]
AS
BEGIN
    SELECT 7
END
GO
ALTER PROC [dbo].[Alter Caller]
AS
BEGIN
    EXEC [dbo].[Alter Target]
END
GO
ALTER FUNCTION [dbo].[Alter Function](@Id INT)
RETURNS INT
AS
BEGIN
    RETURN @Id + 1
END
GO
ALTER PROCEDURE [dbo].[Uses Alter Function]
AS
BEGIN
    SELECT [dbo].[Alter Function](1)
END
GO
CREATE FUNCTION [dbo].[ComputeTotal](@Id INT)
RETURNS INT
AS
BEGIN
    RETURN @Id + 1
END
GO
CREATE PROCEDURE [dbo].[Uses ComputeTotal]
AS
BEGIN
    SELECT dbo.ComputeTotal(1)
END
GO
CREATE PROCEDURE [dbo].[usp_WR_Leaf]
AS
BEGIN
    SELECT 1
END
GO
CREATE PROCEDURE [dbo].[usp_WR_Root]
    @Id INT
AS
BEGIN
    EXEC [dbo].[usp_WR_Leaf]
    SELECT [dbo].[ufn_WR_Value](@Id)
    SELECT [Payload].[value](@Id)
END
"#;
    std::fs::write(temp.path().join("call_graph.sql"), source).unwrap();
    let root = temp.path().to_string_lossy().to_string();

    let def_idx = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: root.clone(),
            ext: "sql".to_string(),
            threads: 1,
            respect_git_exclude: false,
        },
    );
    let content_index = crate::index::build_content_index(&crate::ContentIndexArgs {
        dir: root,
        ext: "sql".to_string(),
        threads: 1,
        ..Default::default()
    })
    .unwrap();

    let limits = CallerLimits {
        max_callers_per_level: 50,
        max_total_nodes: 200,
    };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        ext_filter: "sql",
        resolution_policy: ResolutionPolicy::DirectOnly,
        ext_filter_list: super::utils::prepare_ext_filter("sql"),
        ..CallerTreeContext::test_default(
            &content_index,
            &def_idx,
            &limits,
            &node_count,
            &impact_truncated,
        )
    };

    let mut caller_builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 3,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let callers = caller_builder.build("ufn_WR_Value", None, 0, &[]);
    assert_eq!(callers.len(), 1, "expected only the real caller: {callers:?}");
    assert_eq!(callers[0]["method"], "usp_WR_Root");

    let mut masked_exec_builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 3,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let target_callers = masked_exec_builder.build("TargetProc", Some("dbo"), 0, &[]);
    assert_eq!(
        target_callers.len(),
        1,
        "comments/literals must not create reverse SQL edges: {target_callers:?}"
    );
    assert_eq!(target_callers[0]["method"], "RealCaller");

    for (target, parent, expected_caller) in [
        ("Odd Three", "dbo", "Calls Three"),
        ("Odd Four", "dbo", "Calls Four"),
        ("Shared Name", "sales", "Sales Caller"),
        ("Shared Name", "ops", "Ops Caller"),
        ("Alter Target", "dbo", "Alter Caller"),
        ("Alter Function", "dbo", "Uses Alter Function"),
        ("ComputeTotal", "dbo", "Uses ComputeTotal"),
    ] {
        let mut quoted_caller_builder = CallerTreeBuilder {
            ctx: &caller_ctx,
            max_depth: 3,
            visited: VisitedMethods::default(),
            file_cache: HashMap::new(),
            total_body_lines_emitted: 0,
            root_accounted_callers: HashSet::new(),
            total_limit_hit: false,
            tests_found: Vec::new(),
            per_level_dropped: 0,
            root_page_offset: 0,
            root_page_size: 0,
            root_total_candidates: 0,
            interface_lookup_cache: HashMap::new(),
            unresolved_call_reasons: std::collections::BTreeMap::new(),
            unverified_member_sites: HashSet::new(),
        };
        let quoted_callers = quoted_caller_builder.build(target, Some(parent), 0, &[]);
        assert_eq!(
            quoted_callers.len(),
            1,
            "quoted SQL target {target} must have one caller: {quoted_callers:?}"
        );
        assert_eq!(quoted_callers[0]["method"], expected_caller);
    }

    for (caller, parent, expected_target) in [
        ("Calls Three", "dbo", "Odd Three"),
        ("Calls Four", "dbo", "Odd Four"),
        ("Sales Caller", "sales", "Shared Name"),
        ("Ops Caller", "ops", "Shared Name"),
        ("Alter Caller", "dbo", "Alter Target"),
        ("Uses Alter Function", "dbo", "Alter Function"),
        ("Uses ComputeTotal", "dbo", "ComputeTotal"),
    ] {
        let mut quoted_callee_builder = CalleeTreeBuilder {
            ctx: &caller_ctx,
            csharp_imports: CSharpDownImports::default(),
            max_depth: 3,
            visited: VisitedMethods::default(),
            file_cache: HashMap::new(),
            total_body_lines_emitted: 0,
            total_limit_hit: false,
            per_level_dropped: 0,
            root_page_offset: 0,
            root_page_size: 0,
            root_total_candidates: 0,
            unresolved_call_reasons: std::collections::BTreeMap::new(),
            unverified_member_sites: HashSet::new(),
        };
        let quoted_callees = quoted_callee_builder.build(caller, Some(parent), 0);
        assert_eq!(
            quoted_callees.len(),
            1,
            "quoted SQL caller {caller} must have one target: {quoted_callees:?}"
        );
        assert_eq!(quoted_callees[0]["method"], expected_target);
    }

    let mut recursive_caller_builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 3,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let recursive_callers =
        recursive_caller_builder.build("ufn_WR_Recurse", None, 0, &[]);
    assert_eq!(
        recursive_callers.len(),
        1,
        "real SQL recursion must remain a self-edge: {recursive_callers:?}"
    );
    assert_eq!(recursive_callers[0]["method"], "ufn_WR_Recurse");

    let mut collision_builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 3,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let collision_callers = collision_builder.build("value", None, 0, &[]);
    assert_eq!(
        collision_callers.len(),
        1,
        "only the explicitly bracketed UDF call should resolve: {collision_callers:?}"
    );
    assert_eq!(collision_callers[0]["method"], "usp_WR_Root");

    let mut spatial_collision_builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 3,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let spatial_collision_callers =
        spatial_collision_builder.build("STDistance", None, 0, &[]);
    assert!(
        spatial_collision_callers.is_empty(),
        "spatial member calls must not resolve as UDF callers: {spatial_collision_callers:?}"
    );

    let mut callee_builder = CalleeTreeBuilder {
        ctx: &caller_ctx,
        csharp_imports: CSharpDownImports::default(),
        max_depth: 3,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        total_limit_hit: false,
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let callees = callee_builder.build("usp_WR_Root", Some("dbo"), 0);
    let callee_names: HashSet<_> = callees
        .iter()
        .filter_map(|callee| callee["method"].as_str())
        .collect();
    assert_eq!(
        callee_names,
        HashSet::from(["usp_WR_Leaf", "ufn_WR_Value", "value"]),
        "down graph must contain procedure and explicit scalar function edges"
    );
}

// ─── SQL Test 6: SqlFunction included in callee tree ──

#[test]
fn test_resolve_call_site_sql_function() {
    let definitions = vec![
        sp_def(0, "ComputeTotal", Some("dbo"), 1, 10),
        sqlfn_def(1, "ComputeTotal", Some("dbo"), 1, 15),
        sqlfn_def(2, "ComputeTotal", Some("sales"), 1, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());

    let scalar_call = CallSite {
        method_name: "ComputeTotal".to_string(),
        receiver_type: Some("dbo".to_string()),
        line: 10,
        call_kind: CallSiteKind::SqlScalarFunction,
        receiver_is_generic: false,
    };
    assert_eq!(
        resolve_call_site(&scalar_call, &def_idx, Some("dbo")),
        vec![1],
        "scalar call must resolve only to the same-schema SQL function"
    );

    let execute_call = CallSite {
        call_kind: CallSiteKind::SqlExecute,
        ..scalar_call.clone()
    };
    assert_eq!(
        resolve_call_site(&execute_call, &def_idx, Some("dbo")),
        vec![0],
        "EXEC must resolve only to the stored procedure"
    );

    let relation_call = CallSite {
        call_kind: CallSiteKind::SqlRelation,
        ..scalar_call
    };
    assert!(
        resolve_call_site(&relation_call, &def_idx, Some("dbo")).is_empty(),
        "relation references must not become routine edges"
    );
}

// ─── SQL Test 7: Cross-schema EXEC resolution ──

#[test]
fn test_resolve_call_site_sql_cross_schema() {
    // SP in dbo schema calls SP in Sales schema
    let definitions = vec![
        sp_def(0, "usp_ProcessBatch", Some("dbo"), 1, 50),
        sp_def(1, "usp_ValidateOrder", Some("Sales"), 1, 30),
        sp_def(2, "usp_ValidateOrder", Some("Inventory"), 1, 25), // same name, different schema
    ];
    let def_idx = make_def_index(definitions, HashMap::new());

    // Call with Sales schema → should only match Sales version
    let call_sales = CallSite {
        method_name: "usp_ValidateOrder".to_string(),
        receiver_type: Some("Sales".to_string()),
        line: 10,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };
    let resolved = resolve_call_site(&call_sales, &def_idx, Some("dbo"));
    assert_eq!(resolved.len(), 1, "Should resolve to exactly 1 SP (Sales schema)");
    assert_eq!(def_idx.definitions[resolved[0] as usize].parent.as_deref(), Some("Sales"));

    // Call with Inventory schema → should only match Inventory version
    let call_inv = CallSite {
        method_name: "usp_ValidateOrder".to_string(),
        receiver_type: Some("Inventory".to_string()),
        line: 15,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };
    let resolved_inv = resolve_call_site(&call_inv, &def_idx, Some("dbo"));
    assert_eq!(resolved_inv.len(), 1, "Should resolve to exactly 1 SP (Inventory schema)");
    assert_eq!(def_idx.definitions[resolved_inv[0] as usize].parent.as_deref(), Some("Inventory"));
}

// ═══════════════════════════════════════════════════════════════════
// Tests for extracted helper functions (complexity reduction)
// ═══════════════════════════════════════════════════════════════════

// ─── find_target_line tests ──────────────────────────────────────

#[test]
fn test_find_target_line_method_found() {
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 10, 20),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    assert_eq!(find_target_line(&def_idx, "process", None), Some(10));
}

#[test]
fn test_find_target_line_with_class_filter() {
    let definitions = vec![
        class_def(0, "ClassA", vec![]),
        method_def(0, "doWork", "ClassA", 5, 15),
        class_def(1, "ClassB", vec![]),
        method_def(1, "doWork", "ClassB", 10, 20),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    assert_eq!(find_target_line(&def_idx, "dowork", Some("ClassA")), Some(5));
    assert_eq!(find_target_line(&def_idx, "dowork", Some("ClassB")), Some(10));
}

#[test]
fn test_find_target_line_not_found() {
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    assert_eq!(find_target_line(&def_idx, "nonexistent", None), None);
}

#[test]
fn test_find_target_line_skips_non_callable_kinds() {
    // A class definition should not be returned — only methods/constructors/functions
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    assert_eq!(find_target_line(&def_idx, "orderservice", None), None);
}

#[test]
fn test_find_target_line_class_filter_no_match() {
    let definitions = vec![
        class_def(0, "ClassA", vec![]),
        method_def(0, "doWork", "ClassA", 5, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    assert_eq!(find_target_line(&def_idx, "dowork", Some("ClassB")), None);
}

// ─── collect_definition_locations tests ──────────────────────────

#[test]
fn test_collect_sql_call_site_postings_remaps_file_ids_and_skips_tombstones() {
    let definitions = vec![
        method_def(0, "CallerA", "dbo", 1, 20),
        method_def(1, "CallerB", "dbo", 1, 30),
        method_def(0, "StaleCaller", "dbo", 40, 60),
        method_def(2, "NonSqlCaller", "Example", 1, 70),
    ];
    let target_call = |line| CallSite {
        method_name: "Odd Name".to_string(),
        receiver_type: Some("dbo".to_string()),
        line,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };
    let mut def_idx = make_def_index(
        definitions,
        HashMap::from([
            (0, vec![target_call(10)]),
            (1, vec![target_call(20)]),
            (2, vec![target_call(50)]),
            (3, vec![target_call(60)]),
        ]),
    );
    def_idx.files = vec![
        "src/a.sql".to_string(),
        "src/b.sql".to_string(),
        "src/non_sql.cs".to_string(),
    ];
    def_idx.file_index.get_mut(&0).unwrap().retain(|definition_index| *definition_index != 2);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "src/b.sql".to_string(),
            "src/a.sql".to_string(),
            "src/non_sql.cs".to_string(),
        ],
        extensions: vec!["sql".to_string(), "cs".to_string()],
        file_token_counts: vec![0, 0, 0],
        ..Default::default()
    };
    let limits = CallerLimits { max_callers_per_level: 50, max_total_nodes: 200 };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext::test_default(
        &content_index,
        &def_idx,
        &limits,
        &node_count,
        &impact_truncated,
    );

    let postings = collect_sql_call_site_postings(&caller_ctx, "Odd Name");
    assert_eq!(postings.len(), 2);
    assert_eq!((postings[0].file_id, postings[0].lines.as_slice()), (0, [20].as_slice()));
    assert_eq!((postings[1].file_id, postings[1].lines.as_slice()), (1, [10].as_slice()));
}

#[test]
fn test_collect_definition_locations_single_method() {
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 10, 20),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let locations = collect_definition_locations(&def_idx, "process");
    assert_eq!(locations.len(), 1);
    assert!(locations.contains(&(0, 10)));
}

#[test]
fn test_collect_definition_locations_multiple_overloads() {
    let definitions = vec![
        class_def(0, "ClassA", vec![]),
        method_def(0, "doWork", "ClassA", 5, 15),
        class_def(1, "ClassB", vec![]),
        method_def(1, "doWork", "ClassB", 10, 20),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let locations = collect_definition_locations(&def_idx, "dowork");
    assert_eq!(locations.len(), 2);
    assert!(locations.contains(&(0, 5)));
    assert!(locations.contains(&(1, 10)));
}

#[test]
fn test_collect_definition_locations_empty() {
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let locations = collect_definition_locations(&def_idx, "nonexistent");
    assert!(locations.is_empty());
}

#[test]
fn test_collect_definition_locations_excludes_classes() {
    // Class definitions should not be included
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let locations = collect_definition_locations(&def_idx, "orderservice");
    assert!(locations.is_empty());
}

// ─── passes_caller_file_filters tests ───────────────────────────



// ─── build_caller_node tests ────────────────────────────────────

#[test]
fn test_build_caller_node_basic() {
    let node = build_caller_node("doWork", Some("OrderService"), 10, &[25], "src/OrderService.cs", vec![]);
    assert_eq!(node["method"].as_str().unwrap(), "doWork");
    assert_eq!(node["class"].as_str().unwrap(), "OrderService");
    assert_eq!(node["line"].as_u64().unwrap(), 10);
    assert_eq!(node["callSite"].as_u64().unwrap(), 25);
    assert_eq!(node["file"].as_str().unwrap(), "OrderService.cs");
    assert!(node.get("callers").is_none());
    // Single call site → callSites array should NOT be present
    assert!(node.get("callSites").is_none(), "Single call site should not have callSites array");
}

#[test]
fn test_build_caller_node_no_parent() {
    let node = build_caller_node("doWork", None, 10, &[25], "src/OrderService.cs", vec![]);
    assert_eq!(node["method"].as_str().unwrap(), "doWork");
    assert!(node.get("class").is_none());
}

#[test]
fn test_build_caller_node_with_sub_callers() {
    let sub = vec![json!({"method": "run", "line": 5, "callSite": 12})];
    let node = build_caller_node("doWork", Some("OrderService"), 10, &[25], "src/OrderService.cs", sub);
    assert!(node.get("callers").is_some());
    assert_eq!(node["callers"].as_array().unwrap().len(), 1);
}

#[test]
fn test_build_caller_node_extracts_filename() {
    let node = build_caller_node("doWork", None, 10, &[25], "src/deep/nested/OrderService.cs", vec![]);
    assert_eq!(node["file"].as_str().unwrap(), "OrderService.cs");
}

#[test]
fn test_build_caller_node_multiple_call_sites() {
    // When a method is called 3 times within the same caller, callSites array should be present
    let node = build_caller_node("doWork", Some("OrderService"), 10, &[25, 40, 55], "src/OrderService.cs", vec![]);
    assert_eq!(node["callSite"].as_u64().unwrap(), 25, "callSite should be the first call site");
    let call_sites = node["callSites"].as_array().expect("callSites array should be present for >1 call sites");
    assert_eq!(call_sites.len(), 3);
    assert_eq!(call_sites[0].as_u64().unwrap(), 25);
    assert_eq!(call_sites[1].as_u64().unwrap(), 40);
    assert_eq!(call_sites[2].as_u64().unwrap(), 55);
}

// ─── SQL Test 8: SP with no schema (parent=None) resolved via no-receiver call ──

#[test]
fn test_resolve_call_site_sql_no_schema() {
    // SP with no schema, called without schema prefix
    let definitions = vec![
        sp_def(0, "usp_Cleanup", None, 1, 20),    // idx 0 — no schema
        sp_def(1, "usp_Main", Some("dbo"), 1, 50), // idx 1
    ];
    let def_idx = make_def_index(definitions, HashMap::new());

    // Call without receiver_type (no schema prefix)
    let call = CallSite {
        method_name: "usp_Cleanup".to_string(),
        receiver_type: None,
        line: 10,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };

    // With caller_parent=None, all matching methods are accepted
    let resolved = resolve_call_site(&call, &def_idx, None);
    assert_eq!(resolved.len(), 1, "Should resolve to usp_Cleanup without schema");
    assert_eq!(def_idx.definitions[resolved[0] as usize].name, "usp_Cleanup");
}


// ═══════════════════════════════════════════════════════════════════
// Impact Analysis Tests — is_test_method + impactAnalysis parameter
// ═══════════════════════════════════════════════════════════════════

#[test]
fn test_is_test_method_csharp_test_attribute() {
    let def = DefinitionEntry {
        file_id: 0, name: "TestSaveOrder".to_string(), kind: DefinitionKind::Method,
        line_start: 10, line_end: 30, parent: Some("OrderTests".to_string()),
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec!["Test".to_string()],
    };
    assert!(is_test_method(&def, "src/OrderTests.cs"));
}

#[test]
fn test_is_test_method_xunit_fact() {
    let def = DefinitionEntry {
        file_id: 0, name: "ShouldSave".to_string(), kind: DefinitionKind::Method,
        line_start: 10, line_end: 30, parent: Some("OrderTests".to_string()),
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec!["Fact".to_string()],
    };
    assert!(is_test_method(&def, "src/OrderTests.cs"));
}

#[test]
fn test_is_test_method_xunit_theory() {
    let def = DefinitionEntry {
        file_id: 0, name: "ShouldValidate".to_string(), kind: DefinitionKind::Method,
        line_start: 10, line_end: 30, parent: Some("ValidationTests".to_string()),
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec!["Theory".to_string(), "InlineData(1)".to_string()],
    };
    assert!(is_test_method(&def, "src/ValidationTests.cs"));
}

#[test]
fn test_is_test_method_mstest_testmethod() {
    let def = DefinitionEntry {
        file_id: 0, name: "TestProcess".to_string(), kind: DefinitionKind::Method,
        line_start: 10, line_end: 30, parent: Some("ProcessTests".to_string()),
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec!["TestMethod".to_string()],
    };
    assert!(is_test_method(&def, "src/ProcessTests.cs"));
}

#[test]
fn test_is_test_method_rust_test() {
    let def = DefinitionEntry {
        file_id: 0, name: "test_save_order".to_string(), kind: DefinitionKind::Function,
        line_start: 10, line_end: 30, parent: None,
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec!["test".to_string()],
    };
    assert!(is_test_method(&def, "src/lib.rs"));
}

#[test]
fn test_is_test_method_rust_tokio_test() {
    let def = DefinitionEntry {
        file_id: 0, name: "test_async_save".to_string(), kind: DefinitionKind::Function,
        line_start: 10, line_end: 30, parent: None,
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec!["tokio::test".to_string()],
    };
    assert!(is_test_method(&def, "src/lib.rs"));
}

#[test]
fn test_is_test_method_ts_spec_file() {
    let def = DefinitionEntry {
        file_id: 0, name: "shouldSaveOrder".to_string(), kind: DefinitionKind::Method,
        line_start: 10, line_end: 30, parent: Some("OrderSpec".to_string()),
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec![],  // no attributes — TS uses file heuristic
    };
    assert!(is_test_method(&def, "src/order.spec.ts"));
}

#[test]
fn test_is_test_method_ts_test_file() {
    let def = DefinitionEntry {
        file_id: 0, name: "shouldProcess".to_string(), kind: DefinitionKind::Method,
        line_start: 10, line_end: 30, parent: Some("ProcessTest".to_string()),
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec![],
    };
    assert!(is_test_method(&def, "src/process.test.ts"));
}

#[test]
fn test_is_test_method_tsx_spec_file() {
    let def = DefinitionEntry {
        file_id: 0, name: "shouldRender".to_string(), kind: DefinitionKind::Method,
        line_start: 10, line_end: 30, parent: Some("ComponentSpec".to_string()),
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec![],
    };
    assert!(is_test_method(&def, "src/component.spec.tsx"));
}

#[test]
fn test_is_test_method_negative_no_attributes_no_test_file() {
    let def = DefinitionEntry {
        file_id: 0, name: "processOrder".to_string(), kind: DefinitionKind::Method,
        line_start: 10, line_end: 30, parent: Some("OrderService".to_string()),
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec![],
    };
    assert!(!is_test_method(&def, "src/OrderService.cs"));
}

#[test]
fn test_csharp_type_owner_name_preserves_nested_paths() {
    assert_eq!(
        csharp_type_owner_name("Demo.List<int>"),
        ("Demo.List".to_string(), true)
    );
    assert_eq!(
        csharp_type_owner_name("Demo.Outer<int>.Inner"),
        ("Demo.Outer.Inner".to_string(), false)
    );
    assert_eq!(
        csharp_type_owner_name("Demo.Outer.Inner<System.String>"),
        ("Demo.Outer.Inner".to_string(), true)
    );
}

#[test]
fn test_csharp_type_generic_detection_ignores_generic_base_types() {
    let definition = |name: &str, signature: &str| DefinitionEntry {
        file_id: 0,
        name: name.to_string(),
        kind: DefinitionKind::Class,
        line_start: 1,
        line_end: 10,
        parent: None,
        signature: Some(signature.to_string()),
        modifiers: vec![],
        attributes: vec![],
        base_types: vec![],
    };
    assert!(csharp_type_definition_is_generic(&definition("List", "public class List<T>")));
    assert!(csharp_type_definition_is_generic(&definition(
        "List",
        "public class List<T> : IBase /* class List */"
    )));
    assert!(csharp_type_definition_is_generic(&definition(
        "List",
        r#"[Description(@"/* class List */")] public class List<T>"#
    )));
    assert!(csharp_type_definition_is_generic(&definition(
        "List",
        r#"[Description(@$"/* class List */")] public class List<T>"#
    )));
    assert!(!csharp_type_definition_is_generic(&definition(
        "Config",
        r#"public record Config(string Path = "class Config<T>")"#
    )));
    assert!(!csharp_type_definition_is_generic(&definition(
        "Config",
        r####"public record Config(string Path = $"""class Config<T>""")"####
    )));
    assert!(!csharp_type_definition_is_generic(&definition(
        "List",
        r#"[Description("http://example/class List<T>")] public class List"#
    )));
    assert!(!csharp_type_definition_is_generic(&definition(
        "List",
        r#"[Description(@$"C:\")] public class List /* class List<T> */"#
    )));
    assert!(csharp_type_definition_is_generic(&definition("Box", "public record struct Box<T>")));
    assert!(csharp_type_definition_is_generic(&definition(
        "List",
        "[Obsolete(\"Use class List instead\")] public class List<T>"
    )));
    assert!(!csharp_type_definition_is_generic(&definition(
        "List",
        "public class List : IBase<List<int>>"
    )));
    assert!(!csharp_type_definition_is_generic(&definition(
        "List",
        "[Description(\"class List<T>\")] public class List"
    )));
}

#[test]
fn test_csharp_source_code_only_preserves_line_endings() {
    let source = "\"value\\\r\ncontinued\" class Order";
    let masked = csharp_source_code_only(source);
    assert!(masked.contains("\r\n"), "{masked:?}");
}

#[test]
fn test_is_class_generic_preserves_non_csharp_fallback() {
    let definitions = vec![DefinitionEntry {
        file_id: 0,
        name: "Widget".to_string(),
        kind: DefinitionKind::Class,
        line_start: 1,
        line_end: 20,
        parent: None,
        signature: Some("@Component({ template: `<p>Don't</p>` }) export class Widget<T>".to_string()),
        modifiers: vec![],
        attributes: vec![],
        base_types: vec![],
    }];
    let mut index = make_def_index(definitions, HashMap::new());
    index.files[0] = "Widget.ts".to_string();
    assert!(is_class_generic(&index, "widget"));
}

#[test]
fn test_is_test_method_negative_non_test_attribute() {
    let def = DefinitionEntry {
        file_id: 0, name: "processOrder".to_string(), kind: DefinitionKind::Method,
        line_start: 10, line_end: 30, parent: Some("OrderService".to_string()),
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec!["Authorize".to_string(), "HttpGet".to_string()],
    };
    assert!(!is_test_method(&def, "src/OrderService.cs"));
}

#[test]
fn test_is_test_method_does_not_match_attribute_arguments() {
    let def = DefinitionEntry {
        file_id: 0, name: "DiscoverArtifacts".to_string(), kind: DefinitionKind::Method,
        line_start: 10, line_end: 30, parent: Some("ArtifactController".to_string()),
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec!["Monitor(typeof(ArtifactsActivity))".to_string()],
    };
    assert!(!is_test_method(&def, "src/ArtifactController.cs"));
}

#[test]
fn test_is_test_method_supports_additional_framework_attributes() {
    for attribute in [
        "SkippableFact",
        "UITestMethod",
        "TestInitialize",
        "TestCleanup",
        "TestFixtureSetUp",
        "TestFixtureTearDown",
        "rstest",
        "test_case",
        "wasm_bindgen_test",
        "tracing_test::traced_test",
        "test_context(MyContext)",
        "TestCase<int>(1)",
        "test_strategy::proptest",
        "quickcheck",
        "cfg(test)",
        "cfg(all(feature = \"slow\", test))",
        "cfg(any(test, feature = \"test-support\"))",
    ] {
        let def = DefinitionEntry {
            file_id: 0, name: "process_order".to_string(), kind: DefinitionKind::Method,
            line_start: 10, line_end: 30, parent: Some("OrderProcessor".to_string()),
            signature: None, modifiers: vec![], base_types: vec![],
            attributes: vec![attribute.to_string()],
        };
        assert!(is_test_method(&def, "src/OrderProcessor.cs"), "{attribute}");
    }
}

#[test]
fn test_is_test_method_does_not_treat_cfg_feature_as_test_only() {
    for attribute in [
        "cfg(feature = \"test\")",
        "cfg(not(test))",
    ] {
        let def = DefinitionEntry {
            file_id: 0, name: "process_order".to_string(), kind: DefinitionKind::Method,
            line_start: 10, line_end: 30, parent: Some("OrderProcessor".to_string()),
            signature: None, modifiers: vec![], base_types: vec![],
            attributes: vec![attribute.to_string()],
        };
        assert!(!is_test_method(&def, "src/OrderProcessor.rs"), "{attribute}");
    }
}

#[test]
fn test_is_test_method_negative_ts_non_test_file() {
    let def = DefinitionEntry {
        file_id: 0, name: "processOrder".to_string(), kind: DefinitionKind::Method,
        line_start: 10, line_end: 30, parent: Some("OrderService".to_string()),
        signature: None, modifiers: vec![], base_types: vec![],
        attributes: vec![],
    };
    assert!(!is_test_method(&def, "src/order.service.ts"));
}

// ─── Impact analysis: handler-level tests ───────────────────────

#[test]
fn test_impact_analysis_rejects_direction_down() {
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process"],
        "direction": "down",
        "impactAnalysis": true
    }));
    assert!(result.is_error, "impactAnalysis with direction=down should return error");
    assert!(result.content[0].text.contains("direction='up'"),
        "Error should mention direction='up'");
}

#[test]
fn test_impact_analysis_false_no_tests_covering() {
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    // Without impactAnalysis, response should NOT have testsCovering
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process"],
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v.get("testsCovering").is_none(),
        "Without impactAnalysis, should NOT have testsCovering field");
}

#[test]
fn test_impact_analysis_finds_test_methods() {
    use crate::{ContentIndex, Posting};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    // OrderService.process() is called by OrderTests.testProcess() which has [Test] attribute
    let definitions = vec![
        // idx 0: class OrderService
        DefinitionEntry { file_id: 0, name: "OrderService".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 50, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 1: OrderService.process (target method)
        DefinitionEntry { file_id: 0, name: "process".to_string(), kind: DefinitionKind::Method, line_start: 10, line_end: 20, parent: Some("OrderService".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 2: class OrderTests
        DefinitionEntry { file_id: 1, name: "OrderTests".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 50, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        // idx 3: OrderTests.testProcess — has [Test] attribute
        DefinitionEntry { file_id: 1, name: "testProcess".to_string(), kind: DefinitionKind::Method, line_start: 10, line_end: 30, parent: Some("OrderTests".to_string()), signature: None, modifiers: vec![], attributes: vec!["Test".to_string()], base_types: vec![] },
    ];

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(3, vec![
        CallSite { method_name: "process".to_string(), receiver_type: Some("OrderService".to_string()), line: 20, call_kind: Default::default(), receiver_is_generic: false },
    ]);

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

    let files_list = vec![
        "src/OrderService.cs".to_string(),
        "src/OrderTests.cs".to_string(),
    ];
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/OrderService.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/OrderTests.cs")), 1);

    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        files: files_list.clone(),
        definitions,
        name_index,
        kind_index,
        file_index,
        path_to_id,
        method_calls,
        ..Default::default()
    };

    // Content index
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    index.insert("process".to_string(), vec![
        Posting { file_id: 0, lines: vec![10] },
        Posting { file_id: 1, lines: vec![20] },
    ]);
    index.insert("orderservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![20] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 50,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![25, 25],
        ..Default::default()
    };

    // Test via build_caller_tree directly
    let limits = CallerLimits { max_callers_per_level: 50, max_total_nodes: 200 };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::DirectOnly,
        impact_analysis: true,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };

    let initial_chain = vec!["process".to_string()];
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 5,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let callers = builder.build(
        "process", Some("OrderService"), 0, &initial_chain,
    );
    let tests_found = builder.tests_found;

    // Should find the test method
    assert_eq!(callers.len(), 1, "Should find 1 caller");
    assert_eq!(callers[0]["method"].as_str().unwrap(), "testProcess");
    assert_eq!(callers[0]["isTest"].as_bool(), Some(true), "Node should be marked isTest=true");
    assert_eq!(callers[0]["nodeKind"].as_str(), Some("test"));

    // tests_found collector should have the test info with full path, depth, callChain
    assert_eq!(tests_found.len(), 1, "Should find 1 test method");
    assert_eq!(tests_found[0]["method"].as_str().unwrap(), "testProcess");
    assert_eq!(tests_found[0]["class"].as_str().unwrap(), "OrderTests");
    assert_eq!(tests_found[0]["file"].as_str().unwrap(), "src/OrderTests.cs",
        "Should have full file path, not just filename");
    assert_eq!(tests_found[0]["depth"].as_u64().unwrap(), 1,
        "Direct caller should have depth=1");
    let chain = tests_found[0]["callChain"].as_array().unwrap();
    assert_eq!(chain.len(), 2, "callChain should be [target, test]");
    assert_eq!(chain[0].as_str().unwrap(), "process");
    assert_eq!(chain[1].as_str().unwrap(), "testProcess");

    let production_node_count = AtomicUsize::new(0);
    let production_impact_truncated = AtomicBool::new(false);
    let production_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::DirectOnly,
        impact_analysis: true,
        production_only: true,
        ..CallerTreeContext::test_default(
            &content_index,
            &def_idx,
            &limits,
            &production_node_count,
            &production_impact_truncated,
        )
    };
    let mut production_builder = CallerTreeBuilder {
        ctx: &production_ctx,
        max_depth: 5,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let production_callers = production_builder.build(
        "process", Some("OrderService"), 0, &initial_chain,
    );
    assert!(production_callers.is_empty(), "productionOnly should exclude test callers");
    assert!(production_builder.tests_found.is_empty(), "productionOnly should not collect test coverage nodes");


    // No sub-callers on test nodes (leaf)
    assert!(callers[0].get("callers").is_none(),
        "Test method nodes should not have sub-callers");
}

#[test]
fn test_impact_analysis_non_test_method_recurses_normally() {
    use crate::{ContentIndex, Posting};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    // OrderService.process() → Controller.handle() → TestController.testHandle()
    // At depth 0: Controller.handle() is NOT a test → should recurse
    // At depth 1: TestController.testHandle() IS a test → should stop
    let definitions = vec![
        DefinitionEntry { file_id: 0, name: "OrderService".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 50, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 0, name: "process".to_string(), kind: DefinitionKind::Method, line_start: 10, line_end: 20, parent: Some("OrderService".to_string()), signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 1, name: "Controller".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 50, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 1, name: "handle".to_string(), kind: DefinitionKind::Method, line_start: 10, line_end: 30, parent: Some("Controller".to_string()), signature: None, modifiers: vec![], attributes: vec!["Monitor(typeof(ArtifactsActivity))".to_string()], base_types: vec![] },
        DefinitionEntry { file_id: 2, name: "ControllerTests".to_string(), kind: DefinitionKind::Class, line_start: 1, line_end: 50, parent: None, signature: None, modifiers: vec![], attributes: vec![], base_types: vec![] },
        DefinitionEntry { file_id: 2, name: "testHandle".to_string(), kind: DefinitionKind::Method, line_start: 10, line_end: 30, parent: Some("ControllerTests".to_string()), signature: None, modifiers: vec![], attributes: vec!["Fact".to_string()], base_types: vec![] },
    ];

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(3, vec![
        CallSite { method_name: "process".to_string(), receiver_type: Some("OrderService".to_string()), line: 20, call_kind: Default::default(), receiver_is_generic: false },
    ]);
    method_calls.insert(5, vec![
        CallSite { method_name: "handle".to_string(), receiver_type: Some("Controller".to_string()), line: 20, call_kind: Default::default(), receiver_is_generic: false },
    ]);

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

    let files_list = vec![
        "src/OrderService.cs".to_string(),
        "src/Controller.cs".to_string(),
        "test/ControllerTests.cs".to_string(),
    ];
    for (i, f) in files_list.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(f)), i as u32);
    }

    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        files: files_list.clone(),
        definitions,
        name_index,
        kind_index,
        file_index,
        path_to_id,
        method_calls,
        ..Default::default()
    };

    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    index.insert("process".to_string(), vec![
        Posting { file_id: 0, lines: vec![10] },
        Posting { file_id: 1, lines: vec![20] },
    ]);
    index.insert("handle".to_string(), vec![
        Posting { file_id: 1, lines: vec![10] },
        Posting { file_id: 2, lines: vec![20] },
    ]);
    index.insert("orderservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![20] },
    ]);
    index.insert("controller".to_string(), vec![
        Posting { file_id: 1, lines: vec![1] },
        Posting { file_id: 2, lines: vec![20] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![30, 30, 30],
        ..Default::default()
    };

    let limits = CallerLimits { max_callers_per_level: 50, max_total_nodes: 200 };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::DirectOnly,
        impact_analysis: true,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };

    let initial_chain = vec!["process".to_string()];
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 5,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let callers = builder.build(
        "process", Some("OrderService"), 0, &initial_chain,
    );
    let tests_found = builder.tests_found;

    // Depth 0: Controller.handle (NOT a test) → should have sub-callers
    assert_eq!(callers.len(), 1);
    assert_eq!(callers[0]["method"].as_str().unwrap(), "handle");
    assert!(callers[0].get("isTest").is_none(), "Non-test method should NOT have isTest");

    // Depth 1: ControllerTests.testHandle (IS a test) → leaf node
    let sub = callers[0]["callers"].as_array().expect("Non-test method should have callers array");
    assert_eq!(sub.len(), 1);
    assert_eq!(sub[0]["method"].as_str().unwrap(), "testHandle");
    assert_eq!(sub[0]["isTest"].as_bool(), Some(true));

    // tests_found should have the test with depth and callChain
    assert_eq!(tests_found.len(), 1);
    assert_eq!(tests_found[0]["method"].as_str().unwrap(), "testHandle");
    assert_eq!(tests_found[0]["class"].as_str().unwrap(), "ControllerTests");
    assert_eq!(tests_found[0]["depth"].as_u64().unwrap(), 2,
        "Test at depth 2: process → handle → testHandle");
    let chain = tests_found[0]["callChain"].as_array().unwrap();
    assert_eq!(chain.len(), 3, "callChain: [process, handle, testHandle]");
    assert_eq!(chain[0].as_str().unwrap(), "process");
    assert_eq!(chain[1].as_str().unwrap(), "handle");
    assert_eq!(chain[2].as_str().unwrap(), "testHandle");
}

// ═══════════════════════════════════════════════════════════════════
// Multi-method batch tests
// ═══════════════════════════════════════════════════════════════════

#[test]
fn test_multi_method_returns_results_array() {
    // When method contains commas, response should have "results" array
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
        method_def(0, "validate", "OrderService", 20, 30),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process","validate"],
        "depth": 1
    }));
    assert!(!result.is_error, "Multi-method should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Should have "results" array with 2 entries
    let results = v["results"].as_array().expect("Should have results array");
    assert_eq!(results.len(), 2, "Should have 2 method results");
    assert_eq!(results[0]["method"].as_str().unwrap(), "process");
    assert_eq!(results[1]["method"].as_str().unwrap(), "validate");

    // Each result should have callTree
    assert!(results[0].get("callTree").is_some(), "Each result should have callTree");
    assert!(results[1].get("callTree").is_some(), "Each result should have callTree");

    // Summary should have totalMethods
    assert_eq!(v["summary"]["totalMethods"].as_u64().unwrap(), 2);

    // Query should have methods array
    let methods = v["query"]["methods"].as_array().expect("Should have methods in query");
    assert_eq!(methods.len(), 2);
}

#[test]
fn test_callers_path_separators_single_and_batch() {
    for prefix in ["C:/workspace/src/", r"C:\workspace\src\", r"C:\workspace/src\"] {
        // Caller nodes display filenames using the host's native path semantics.
        let displayed_file = |name: &str| {
            let path = format!("{prefix}{name}");
            std::path::Path::new(&path).file_name().unwrap().to_str().unwrap().to_string()
        };
        let ctx = build_callers_fixture_with_n_callers(2);
        {
            let mut defs = ctx.def_index.as_ref().unwrap().write().unwrap();
            for path in &mut defs.files {
                *path = format!("{prefix}{}", path.strip_prefix("src/").unwrap());
            }
            defs.path_to_id = defs.files.iter().enumerate()
                .map(|(id, path)| (crate::path_identity_key(std::path::Path::new(path)), id as u32))
                .collect();
            ctx.index.write().unwrap().files = defs.files.clone();
        }
        for batch in [false, true] {
            for direction in ["up", "down"] {
                let (method, excluded_name) = if direction == "up" {
                    ("process", "Caller0.cs")
                } else {
                    ("run0", "OrderService.cs")
                };
                let baseline_args = json!({
                    "method": if batch { vec![method, "run1"] } else { vec![method] },
                    "direction": direction,
                    "depth": 1,
                    "ext": ["cs"],
                    "productionOnly": true,
                });
                let baseline_result = handle_xray_callers(&ctx, &baseline_args);
                assert!(!baseline_result.is_error, "args={baseline_args}: {}", baseline_result.content[0].text);
                let baseline: Value = serde_json::from_str(&baseline_result.content[0].text).unwrap();
                let baseline_first = if batch { &baseline["results"][0] } else { &baseline };
                let mut baseline_paths: Vec<_> = baseline_first["callTree"].as_array().unwrap().iter()
                    .map(|node| node["file"].as_str().unwrap())
                    .collect();
                baseline_paths.sort();
                let expected_baseline = if direction == "up" {
                    vec![displayed_file("Caller0.cs"), displayed_file("Caller1.cs")]
                } else {
                    vec![displayed_file("OrderService.cs")]
                };
                assert_eq!(baseline_paths, expected_baseline, "prefix={prefix}, args={baseline_args}: {baseline}");
                for excluded in [
                    format!("src/{excluded_name}"),
                    format!(r"src\{excluded_name}"),
                    format!("C:/workspace/src/{excluded_name}"),
                    format!(r"C:\workspace\src\{excluded_name}"),
                    format!(r"C:\workspace/src\{excluded_name}"),
                ] {
                    let mut args = baseline_args.clone();
                    args["excludeFile"] = json!(["missing/path", excluded.to_uppercase()]);
                    let result = handle_xray_callers(&ctx, &args);
                    assert!(!result.is_error, "args={args}: {}", result.content[0].text);
                    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
                    let first = if batch { &output["results"][0] } else { &output };
                    let tree = first["callTree"].as_array().unwrap();
                    let paths: Vec<_> = tree.iter()
                        .map(|node| node["file"].as_str().unwrap())
                        .collect();
                    let expected = if direction == "up" {
                        vec![displayed_file("Caller1.cs")]
                    } else {
                        vec![]
                    };
                    assert_eq!(paths, expected, "prefix={prefix}, args={args}: {output}");
                }
            }
        }
    }
}

#[test]
fn test_single_callers_offset_pages_top_level_roots() {
    let ctx = build_callers_fixture_with_n_callers(5);
    let full_result = handle_xray_callers(&ctx, &json!({
        "method": ["process"],
        "class": "OrderService",
        "depth": 1,
        "maxCallersPerLevel": 10,
    }));
    assert!(!full_result.is_error, "{}", full_result.content[0].text);
    let full: Value = serde_json::from_str(&full_result.content[0].text).unwrap();
    let full_roots = full["callTree"].as_array().unwrap();
    assert_eq!(full_roots.len(), 5);

    let page_result = handle_xray_callers(&ctx, &json!({
        "method": ["process"],
        "class": "OrderService",
        "depth": 1,
        "maxCallersPerLevel": 10,
        "offset": 1,
        "maxResults": 2,
    }));
    assert!(!page_result.is_error, "{}", page_result.content[0].text);
    let page: Value = serde_json::from_str(&page_result.content[0].text).unwrap();
    assert_eq!(page["callTree"].as_array().unwrap(), &full_roots[1..3]);
    assert_eq!(page["resultStatus"]["page"]["unit"], "topLevelRoots");
    assert_eq!(page["resultStatus"]["page"]["offset"], 1);
    assert_eq!(page["resultStatus"]["page"]["returned"], 2);
    assert_eq!(page["resultStatus"]["page"]["total"], 5);
    assert_eq!(page["resultStatus"]["page"]["nextOffset"], 3);
    assert_eq!(page["resultStatus"]["totalKnown"], false);
    assert_eq!(page["resultStatus"]["page"]["totalKnown"], false);
    assert_eq!(page["resultStatus"]["total"]["nodes"], 5);
    assert_eq!(page["resultStatus"]["omitted"]["nodes"], 3);

    let exhausted_result = handle_xray_callers(&ctx, &json!({
        "method": ["process"],
        "class": "OrderService",
        "depth": 1,
        "maxCallersPerLevel": 10,
        "offset": 99,
        "maxResults": 1,
        "impactAnalysis": true,
    }));
    assert!(!exhausted_result.is_error, "{}", exhausted_result.content[0].text);
    let exhausted: Value = serde_json::from_str(&exhausted_result.content[0].text).unwrap();
    let reasons = exhausted["resultStatus"]["reasons"].as_array().unwrap();
    assert!(reasons.iter().any(|reason| reason == "offset_out_of_range"));
    assert!(reasons.iter().any(|reason| reason == "impact_analysis_page_scoped"));
    assert!(!reasons.iter().any(|reason| reason == "no_call_graph_matches"));
    assert_eq!(exhausted["resultStatus"]["omitted"]["nodes"], 5);
}

#[test]
fn test_single_callers_offset_does_not_spend_body_budget_on_skipped_roots() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let ctx = build_callers_fixture_with_n_callers(5);
    let source = (1..=60)
        .map(|line| format!("// line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    {
        let mut definitions = ctx.def_index.as_ref().unwrap().write().unwrap();
        let mut path_to_id = HashMap::new();
        for (file_id, file) in definitions.files.iter_mut().enumerate() {
            let path = root.join(format!("file{file_id}.cs"));
            std::fs::write(&path, &source).unwrap();
            *file = path.to_string_lossy().to_string();
            path_to_id.insert(crate::path_identity_key(&path), file_id as u32);
        }
        definitions.path_to_id = path_to_id;
    }
    {
        let definitions = ctx.def_index.as_ref().unwrap().read().unwrap();
        let mut content = ctx.index.write().unwrap();
        content.files = definitions.files.clone();
        content.path_to_id = Some(definitions.path_to_id.clone());
    }

    let result = handle_xray_callers(&ctx, &json!({
        "method": ["process"],
        "class": "OrderService",
        "depth": 1,
        "maxCallersPerLevel": 10,
        "offset": 3,
        "maxResults": 1,
        "includeBody": true,
        "maxBodyLines": 0,
        "maxTotalBodyLines": 40,
    }));
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let roots = output["callTree"].as_array().unwrap();
    assert_eq!(roots.len(), 1, "{output:#}");
    assert_eq!(roots[0]["method"], "run3");
    assert!(roots[0]["body"].as_array().is_some_and(|body| !body.is_empty()), "{output:#}");
    assert!(roots[0].get("bodyOmitted").is_none(), "{output:#}");
}

#[test]
fn test_callees_offset_pages_top_level_roots() {
    let ctx = build_down_limit_fixture();
    let full_result = handle_xray_callers(&ctx, &json!({
        "method": ["start"],
        "class": "Root",
        "direction": "down",
        "depth": 1,
        "maxCallersPerLevel": 10,
    }));
    assert!(!full_result.is_error, "{}", full_result.content[0].text);
    let full: Value = serde_json::from_str(&full_result.content[0].text).unwrap();
    let full_roots = full["callTree"].as_array().unwrap();
    assert_eq!(full_roots.len(), 3);

    let page_result = handle_xray_callers(&ctx, &json!({
        "method": ["start"],
        "class": "Root",
        "direction": "down",
        "depth": 1,
        "maxCallersPerLevel": 10,
        "offset": 1,
        "maxResults": 1,
    }));
    assert!(!page_result.is_error, "{}", page_result.content[0].text);
    let page: Value = serde_json::from_str(&page_result.content[0].text).unwrap();
    assert_eq!(page["callTree"].as_array().unwrap(), &full_roots[1..2]);
    assert_eq!(page["resultStatus"]["page"]["unit"], "topLevelRoots");
    assert_eq!(page["resultStatus"]["page"]["offset"], 1);
    assert_eq!(page["resultStatus"]["page"]["total"], 3);
    assert_eq!(page["resultStatus"]["page"]["nextOffset"], 2);
    assert_eq!(page["resultStatus"]["totalKnown"], false);
    assert_eq!(page["resultStatus"]["page"]["totalKnown"], false);
    assert_eq!(page["resultStatus"]["total"]["nodes"], 3);
    assert_eq!(page["resultStatus"]["omitted"]["nodes"], 2);
}

#[test]
fn test_large_call_tree_byte_cap_returns_recoverable_root_page() {
    // Exceed the byte cap even without guidance, but not the traversal cap.
    let caller_count = 60;
    let mut ctx = build_callers_fixture_with_n_callers(caller_count);
    ctx.max_response_bytes = 5_000;
    let result = super::super::dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["process"],
        "class": "OrderService",
        "depth": 1,
        "maxCallersPerLevel": caller_count + 1,
    }));
    assert!(!result.is_error, "{}", result.content[0].text);
    assert!(result.content[0].text.len() <= 5_000);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let roots = output["callTree"].as_array().unwrap();
    assert!(!roots.is_empty() && roots.len() < caller_count, "{output:#}");
    assert_eq!(output["resultStatus"]["page"]["returned"], roots.len());
    assert_eq!(output["resultStatus"]["page"]["nextOffset"], roots.len());
    assert!(output["resultStatus"]["page"]["continuationToken"].as_str().is_some());
    assert_eq!(output["resultStatus"]["shown"]["nodes"], roots.len());
    assert_eq!(output["resultStatus"]["totalKnown"], true);
    assert_eq!(output["resultStatus"]["page"]["totalKnown"], true);
    assert_eq!(output["resultStatus"]["total"]["nodes"], caller_count);
    assert_eq!(output["resultStatus"]["omitted"]["nodes"], caller_count - roots.len());
}


#[test]
fn test_byte_fitted_offset_caller_page_preserves_lower_bound_accounting() {
    let mut ctx = build_callers_fixture_with_n_callers(30);
    ctx.max_response_bytes = 3_000;
    let result = super::super::dispatch_tool(&ctx, "xray_callers", &json!({
        "method": ["process"],
        "class": "OrderService",
        "depth": 1,
        "maxCallersPerLevel": 40,
        "offset": 5,
        "maxResults": 20,
    }));
    assert!(!result.is_error, "{}", result.content[0].text);
    assert!(result.content[0].text.len() <= 3_000);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let roots = output["callTree"].as_array().unwrap();
    assert!(!roots.is_empty() && roots.len() < 20, "{output:#}");
    assert_eq!(output["resultStatus"]["page"]["offset"], 5);
    assert_eq!(output["resultStatus"]["page"]["returned"], roots.len());
    assert_eq!(output["resultStatus"]["page"]["total"], 30);
    assert_eq!(output["resultStatus"]["page"]["nextOffset"], 5 + roots.len());
    assert_eq!(output["resultStatus"]["totalKnown"], false);
    assert_eq!(output["resultStatus"]["page"]["totalKnown"], false);
    let shown_nodes = output["resultStatus"]["shown"]["nodes"].as_u64().unwrap();
    let total_nodes = output["resultStatus"]["total"]["nodes"].as_u64().unwrap();
    assert!(total_nodes >= shown_nodes + (30 - roots.len()) as u64, "{output:#}");
}


#[test]
fn test_oversized_callee_subtree_continues_through_node_pages() {
    let mut definitions = vec![
        class_def(0, "Graph", vec![]),
        method_def(0, "Start", "Graph", 10, 20),
        method_def(0, "Branch", "Graph", 30, 40),
        method_def(0, "Tail", "Graph", 41, 45),
    ];
    for leaf in 0..80 {
        definitions.push(method_def(
            0,
            &format!("Leaf{leaf}"),
            "Graph",
            50 + leaf,
            50 + leaf,
        ));
    }
    let mut method_calls = HashMap::new();
    method_calls.insert(1, vec![
        CallSite {
            method_name: "Branch".to_string(),
            receiver_type: Some("Graph".to_string()),
            line: 15,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
        CallSite {
            method_name: "Tail".to_string(),
            receiver_type: Some("Graph".to_string()),
            line: 16,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);
    method_calls.insert(
        2,
        (0..80)
            .map(|leaf| CallSite {
                method_name: format!("Leaf{leaf}"),
                receiver_type: Some("Graph".to_string()),
                line: 35,
                call_kind: Default::default(),
                receiver_is_generic: false,
            })
            .collect(),
    );
    let mut definition_index = make_def_index(definitions, method_calls);
    definition_index.files = vec!["src/Graph.cs".to_string()];
    definition_index.extensions = vec!["cs".to_string()];
    definition_index.path_to_id = HashMap::from([(
        crate::path_identity_key(std::path::Path::new("src/Graph.cs")),
        0,
    )]);
    let mut ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(crate::ContentIndex {
            root: ".".to_string(),
            files: definition_index.files.clone(),
            extensions: vec!["cs".to_string()],
            file_token_counts: vec![0],
            ..Default::default()
        })),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(definition_index))),
        server_ext: "cs".to_string(),
        ..Default::default()
    };
    ctx.max_response_bytes = 5_000;
    let base_args = json!({
        "method": ["Start"],
        "class": "Graph",
        "direction": "down",
        "depth": 2,
        "maxCallersPerLevel": 100,
        "maxTotalNodes": 200,
        "maxResults": 1,
    });

    let mut token = None;
    let mut records = Vec::new();
    let mut saw_tail = false;
    for _ in 0..100 {
        let mut args = base_args.clone();
        if let Some(current_token) = token.take() {
            args["continuationToken"] = json!(current_token);
        }
        let result = super::super::dispatch_tool(&ctx, "xray_callers", &args);
        assert!(!result.is_error, "{}", result.content[0].text);
        assert!(result.content[0].text.len() <= 5_000);
        let page: Value = serde_json::from_str(&result.content[0].text).unwrap();
        if page["resultStatus"]["page"]["unit"] == "callTreeNodes" {
            assert_eq!(page["resultStatus"]["page"]["rootOffset"], 0);
            assert_eq!(page["resultStatus"]["page"]["rootTotal"], 2);
            records.extend(page["callTreeNodes"].as_array().unwrap().iter().cloned());
        } else {
            assert_eq!(page["resultStatus"]["page"]["unit"], "topLevelRoots", "{page:#}");
            assert_eq!(page["resultStatus"]["page"]["offset"], 1);
            assert_eq!(page["callTree"].as_array().unwrap().len(), 1, "{page:#}");
            assert_eq!(page["callTree"][0]["method"], "Tail");
            saw_tail = true;
        }
        token = page["resultStatus"]["page"]["continuationToken"]
            .as_str()
            .map(str::to_string);
        if token.is_none() {
            break;
        }
    }

    assert!(saw_tail, "node cursor must transition to the next top-level root");
    assert_eq!(records.len(), 81);
    let unique_ids: std::collections::HashSet<_> = records
        .iter()
        .map(|record| record["nodeId"].as_str().unwrap())
        .collect();
    assert_eq!(unique_ids.len(), 81);
    assert_eq!(
        records.iter().filter(|record| record["parentNodeId"].is_null()).count(),
        1,
    );
}

#[test]
fn test_multi_method_offset_pages_input_order() {
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
        method_def(0, "validate", "OrderService", 20, 30),
    ];
    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(crate::ContentIndex::default())),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(
            make_def_index(definitions, HashMap::new()),
        ))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &json!({
        "method": ["process", "validate", "missing"],
        "depth": 1,
        "offset": 1,
        "maxResults": 1,
    }));
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let results = output["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["method"], "validate");
    assert_eq!(output["summary"]["totalMethods"], 3);
    assert_eq!(output["resultStatus"]["page"]["unit"], "methods");
    assert_eq!(output["resultStatus"]["page"]["offset"], 1);
    assert_eq!(output["resultStatus"]["page"]["nextOffset"], 2);
    assert!(output["resultStatus"]["page"]["continuationToken"].as_str().is_some());
    assert_eq!(output["resultStatus"]["totalKnown"], false);
    assert_eq!(output["resultStatus"]["page"]["totalKnown"], false);
}

#[test]
fn test_single_method_no_comma_returns_calltree_directly() {
    // Single method (no comma) should return backward-compatible format
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process"],
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Should have callTree directly (not results array)
    assert!(v.get("callTree").is_some(), "Single method should have callTree directly");
    assert!(v.get("results").is_none(), "Single method should NOT have results array");

    // Query should have "method" (string), not "methods" (array)
    assert!(v["query"]["method"].is_string(), "Query should have method string");
}

#[test]
fn test_callers_production_only_result_status_scope() {
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process"],
        "depth": 1,
        "productionOnly": true
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let result_status = &v["resultStatus"];

    assert_eq!(result_status["scope"]["productionOnly"], true);
    assert_eq!(result_status["scope"]["includesTests"], false);
    assert_eq!(result_status["scope"]["builtInExcludes"].as_array().unwrap().len(), 2);
    assert_eq!(result_status["scope"]["builtInExcludes"][0], "test files");
    assert_eq!(result_status["scope"]["builtInExcludes"][1], "test methods");
    assert!(result_status["reasons"].as_array().unwrap().iter()
        .any(|reason| reason.as_str() == Some("production_only_scope")));
}


#[test]
fn test_multi_method_array_form_each_entry_is_one_method() {
    // 2026-04-25 list-params migration: `method` is now array<string>; each entry
    // is one method (no inner comma-split). Replaces the legacy
    // `" process , validate "` whitespace-trimming-around-comma test — array form
    // has no separator. Per-entry .trim() is still applied by the parser.
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
        method_def(0, "validate", "OrderService", 20, 30),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["  process  ","  validate  "],
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let results = v["results"].as_array().expect("Should have results");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["method"].as_str().unwrap(), "process");
    assert_eq!(results[1]["method"].as_str().unwrap(), "validate");
}

#[test]
fn test_multi_method_empty_array_returns_error() {
    // 2026-04-25 list-params migration: empty array (or array of
    // whitespace-only entries, filtered by read_string_array) → error.
    // Replaces the legacy "comma-only string" edge case.
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    // Empty array → error.
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": [],
        "depth": 1
    }));
    assert!(result.is_error, "Empty method array should return error");

    // Array of whitespace-only entries → also error (filtered to empty).
    let result_ws = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["   ", "\t"],
        "depth": 1
    }));
    assert!(result_ws.is_error, "Whitespace-only entries should return error");
}

#[test]
fn test_multi_method_each_gets_independent_nodes() {
    // Each method should get its own nodesInTree count
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
        method_def(0, "validate", "OrderService", 20, 30),
        method_def(0, "save", "OrderService", 35, 45),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process","validate","save"],
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let results = v["results"].as_array().unwrap();
    assert_eq!(results.len(), 3);

    // Each should have nodesInTree field
    for r in results {
        assert!(r.get("nodesInTree").is_some(), "Each result should have nodesInTree");
    }
}

#[test]
fn test_multi_method_with_class_filter() {
    // Class filter should be applied to all methods
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
        method_def(0, "validate", "OrderService", 20, 30),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process","validate"],
        "class": "OrderService",
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(v["query"]["class"].as_str().unwrap(), "OrderService");
}

#[test]
fn test_multi_method_direction_down() {
    // Multi-method should work with direction=down too
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
        method_def(0, "validate", "OrderService", 20, 30),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process","validate"],
        "direction": "down",
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(v["query"]["direction"].as_str().unwrap(), "down");
    let results = v["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
}


#[test]
fn test_multi_method_total_limit_reports_partial() {
    let ctx = build_callers_fixture_with_n_callers(3);
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process", "missing"],
        "class": "OrderService",
        "depth": 1,
        "maxCallersPerLevel": 10,
        "maxTotalNodes": 1
    }));
    assert!(!result.is_error, "{}", result.content[0].text);

    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalNodes"], 1, "{output:#}");
    assert_eq!(output["results"][0]["truncated"], true, "{output:#}");
    let status = &output["resultStatus"];
    assert_eq!(status["status"], "partial", "{output:#}");
    assert_eq!(status["totalKnown"], false, "{output:#}");
    assert_eq!(status["shown"]["nodes"], 1, "{output:#}");
    assert_eq!(status["total"]["nodes"], 2, "{output:#}");
    assert_eq!(status["omitted"]["nodes"], 1, "{output:#}");
    assert!(status["reasons"].as_array().unwrap().iter()
        .any(|reason| reason == "max_total_nodes_limit"), "{output:#}");
}


#[test]
fn test_multi_method_up_per_level_zero_reports_partial() {
    let ctx = build_callers_fixture_with_n_callers(3);
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process", "missing"],
        "class": "OrderService",
        "depth": 1,
        "maxCallersPerLevel": 0,
        "maxTotalNodes": 10
    }));
    assert!(!result.is_error, "{}", result.content[0].text);

    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalNodes"], 0, "{output:#}");
    assert_eq!(output["summary"]["perLevelTruncated"], true, "{output:#}");
    let status = &output["resultStatus"];
    assert_eq!(status["status"], "partial", "{output:#}");
    assert_eq!(status["totalKnown"], false, "{output:#}");
    assert_eq!(status["shown"]["nodes"], 0, "{output:#}");
    assert!(status["total"]["nodes"].as_u64().unwrap() >= 1, "{output:#}");
    assert!(status["reasons"].as_array().unwrap().iter()
        .any(|reason| reason == "max_callers_per_level_limit"), "{output:#}");
}

#[test]
fn test_multi_method_down_per_level_limit_reports_partial() {
    let ctx = build_down_limit_fixture();
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["start", "missing"],
        "class": "Root",
        "direction": "down",
        "depth": 1,
        "maxCallersPerLevel": 1,
        "maxTotalNodes": 10
    }));
    assert!(!result.is_error, "{}", result.content[0].text);

    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["totalNodes"], 1, "{output:#}");
    assert_eq!(output["summary"]["perLevelTruncated"], true, "{output:#}");
    assert_eq!(output["summary"]["callersDroppedPerLevel"], 2, "{output:#}");
    let status = &output["resultStatus"];
    assert_eq!(status["status"], "partial", "{output:#}");
    assert_eq!(status["totalKnown"], false, "{output:#}");
    assert_eq!(status["shown"]["nodes"], 1, "{output:#}");
    assert_eq!(status["total"]["nodes"], 3, "{output:#}");
    assert_eq!(status["omitted"]["nodes"], 2, "{output:#}");
    assert!(status["reasons"].as_array().unwrap().iter()
        .any(|reason| reason == "max_callers_per_level_limit"), "{output:#}");
}


// ═══════════════════════════════════════════════════════════════════
// Cross-index enrichment tests: includeGrepReferences
// ═══════════════════════════════════════════════════════════════════

#[test]
fn test_include_grep_references_finds_extra_files() {
    // Content index has method name in files not present in call tree
    use crate::{ContentIndex, Posting};
    use std::path::PathBuf;

    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "ProcessOrder", "OrderService", 5, 15),
        class_def(1, "Consumer", vec![]),
        method_def(1, "Run", "Consumer", 5, 20),
    ];

    let mut method_calls_map: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls_map.insert(3, vec![
        CallSite {
            method_name: "ProcessOrder".to_string(),
            receiver_type: Some("OrderService".to_string()),
            line: 10,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let mut def_idx = make_def_index(definitions, method_calls_map);
    def_idx.path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/OrderController.ts")), 0);
    def_idx.path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/OrderValidator.ts")), 1);
    def_idx.path_to_id.insert(
        crate::path_identity_key(&PathBuf::from("src/Pipelines/ValidationPipeline.ts")),
        2,
    );
    def_idx.path_to_id.insert(
        crate::path_identity_key(&PathBuf::from("src/test/TestOnlyReference.ts")),
        3,
    );

    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    index.insert("processorder".to_string(), vec![
        Posting { file_id: 0, lines: vec![5] },
        Posting { file_id: 1, lines: vec![10] },
        Posting { file_id: 2, lines: vec![42] },  // extra indexed code file
        Posting { file_id: 3, lines: vec![7] },   // test-only reference
    ]);
    index.insert("orderservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![10] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "src/OrderController.ts".to_string(),
            "src/OrderValidator.ts".to_string(),
            "src/Pipelines/ValidationPipeline.ts".to_string(),
            "src/test/TestOnlyReference.ts".to_string(),
        ],
        index,
        total_tokens: 100,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![50, 50, 50, 50],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["ProcessOrder"],
        "class": "OrderService",
        "depth": 1,
        "ext": ["ts"],
        "includeGrepReferences": true
    }));
    assert!(!result.is_error, "Should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    // grepReferences should include ValidationPipeline.ts (not in call tree)
    let grep_refs = v.get("grepReferences");
    assert!(grep_refs.is_some(), "Should have grepReferences. Got: {}", serde_json::to_string_pretty(&v).unwrap());
    let refs = grep_refs.unwrap().as_array().unwrap();
    assert!(!refs.is_empty(), "grepReferences should not be empty");
    assert!(v.get("grepReferencesNote").is_some(), "Should have grepReferencesNote");
    assert_eq!(v["resultStatus"]["safeForExhaustiveClaims"], false);
    assert!(v["resultStatus"]["reasons"].as_array().unwrap().iter()
        .any(|reason| reason.as_str() == Some("grep_references_outside_call_graph")));

    let test_included_result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["ProcessOrder"],
        "class": "OrderService",
        "depth": 1,
        "ext": ["ts"],
        "excludeFile": ["ValidationPipeline"],
        "includeGrepReferences": true
    }));
    assert!(!test_included_result.is_error, "{}", test_included_result.content[0].text);
    let test_included: serde_json::Value =
        serde_json::from_str(&test_included_result.content[0].text).unwrap();
    assert_eq!(
        test_included["resultStatus"]["safeForExhaustiveClaims"],
        false,
        "{}",
        test_included
    );
    assert!(test_included["resultStatus"]["reasons"].as_array().unwrap().iter()
        .any(|reason| reason.as_str() == Some("grep_references_outside_call_graph")));

    let scoped_result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["ProcessOrder"],
        "class": "OrderService",
        "depth": 1,
        "ext": ["ts"],
        "excludeFile": ["ValidationPipeline"],
        "productionOnly": true,
        "includeGrepReferences": true
    }));
    assert!(!scoped_result.is_error, "{}", scoped_result.content[0].text);
    let scoped: serde_json::Value = serde_json::from_str(&scoped_result.content[0].text).unwrap();
    assert_eq!(scoped["resultStatus"]["safeForExhaustiveClaims"], true, "{}", scoped);
    assert!(!scoped["resultStatus"]["reasons"].as_array().unwrap().iter()
        .any(|reason| reason.as_str() == Some("grep_references_outside_call_graph")), "{}", scoped);
}

#[test]
fn test_grep_references_excludes_definition_file() {
    // A3 fix: the file where the method is DEFINED should not appear in grepReferences
    use crate::{ContentIndex, Posting};
    use std::path::PathBuf;

    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "ProcessOrder", "OrderService", 5, 15),
        class_def(1, "Consumer", vec![]),
        method_def(1, "Run", "Consumer", 5, 20),
    ];

    let mut method_calls_map: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls_map.insert(3, vec![
        CallSite {
            method_name: "ProcessOrder".to_string(),
            receiver_type: Some("OrderService".to_string()),
            line: 10,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let mut def_idx = make_def_index(definitions, method_calls_map);
    // Override files to match content_index paths (make_def_index has hardcoded .ts names)
    def_idx.files = vec!["src/OrderService.cs".to_string(), "src/Consumer.cs".to_string()];
    def_idx.path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/OrderService.cs")), 0);
    def_idx.path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/Consumer.cs")), 1);

    // Content index: "processorder" appears in 3 files:
    // - file 0: OrderService.cs (DEFINITION file → should be excluded by A3)
    // - file 1: Consumer.cs (in call tree → excluded by tree_files)
    // - file 2: Utils.cs (neither → should appear in grepReferences)
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    index.insert("processorder".to_string(), vec![
        Posting { file_id: 0, lines: vec![5] },
        Posting { file_id: 1, lines: vec![10] },
        Posting { file_id: 2, lines: vec![42] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec![
            "src/OrderService.cs".to_string(),
            "src/Consumer.cs".to_string(),
            "src/Utils.cs".to_string(),
        ],
        index,
        total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50, 50, 50],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["ProcessOrder"],
        "class": "OrderService",
        "depth": 1,
        "includeGrepReferences": true
    }));
    assert!(!result.is_error, "Error: {}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    let grep_refs = v.get("grepReferences").and_then(|v| v.as_array());
    assert!(grep_refs.is_some(), "Should have grepReferences");
    let refs = grep_refs.unwrap();

    // Only Utils.cs should appear (not OrderService.cs definition file, not Consumer.cs in tree)
    for r in refs {
        let file = r["file"].as_str().unwrap();
        assert!(!file.contains("OrderService"),
            "Definition file 'OrderService.cs' should be excluded from grepReferences, but found: {}", file);
        assert!(!file.contains("Consumer"),
            "Call tree file 'Consumer.cs' should be excluded from grepReferences, but found: {}", file);
    }
    assert!(refs.iter().any(|r| r["file"].as_str().unwrap().contains("Utils")),
        "Utils.cs should appear in grepReferences");
}

#[test]
fn test_include_grep_references_default_off() {
    // Without includeGrepReferences param, no grepReferences in output
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "ProcessOrder", "OrderService", 5, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["ProcessOrder"],
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v.get("grepReferences").is_none(),
        "Without includeGrepReferences, should NOT have grepReferences in output");
}

// ═══════════════════════════════════════════════════════════════════
// Nearest-match hint tests for xray_callers
// ═══════════════════════════════════════════════════════════════════

#[test]
fn test_callers_hint_nearest_method_name() {
    // Typo in method name → hint should suggest nearest match
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "ProcessOrder", "OrderService", 5, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    // Typo: "ProcessOrdr" instead of "ProcessOrder"
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["ProcessOrdr"],
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v.get("hint").and_then(|h| h.as_str());
    assert!(hint.is_some(), "Should have hint for typo. Got: {}", serde_json::to_string_pretty(&v).unwrap());
    let h = hint.unwrap();
    assert!(h.contains("Nearest match") || h.contains("not found"),
        "Hint should mention nearest match. Got: {}", h);
}

#[test]
fn test_callers_hint_nearest_class_name() {
    // Typo in class name → hint should suggest nearest class
    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "ProcessOrder", "OrderService", 5, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let content_index = crate::ContentIndex::default();

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    // Typo: "OrderServise" instead of "OrderService"
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["ProcessOrder"],
        "class": "OrderServise",
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v.get("hint").and_then(|h| h.as_str());
    assert!(hint.is_some(), "Should have hint for class typo. Got: {}", serde_json::to_string_pretty(&v).unwrap());
    let h = hint.unwrap();
    assert!(h.contains("Nearest") || h.contains("not found"),
        "Hint should suggest nearest class. Got: {}", h);
}

#[test]
fn test_callers_hint_not_shown_when_results_exist() {
    // When callers ARE found, no hint should appear (regression guard)
    use crate::{ContentIndex, Posting};
    use std::path::PathBuf;

    let definitions = vec![
        class_def(0, "OrderService", vec![]),
        method_def(0, "process", "OrderService", 5, 15),
        class_def(1, "Consumer", vec![]),
        method_def(1, "run", "Consumer", 5, 20),
    ];

    let mut method_calls_map: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls_map.insert(3, vec![
        CallSite {
            method_name: "process".to_string(),
            receiver_type: Some("OrderService".to_string()),
            line: 10,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);

    let mut def_idx = make_def_index(definitions, method_calls_map);
    def_idx.path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/OrderController.ts")), 0);
    def_idx.path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/OrderValidator.ts")), 1);

    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    index.insert("process".to_string(), vec![
        Posting { file_id: 0, lines: vec![5] },
        Posting { file_id: 1, lines: vec![10] },
    ]);
    index.insert("orderservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![10] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: vec!["src/OrderController.ts".to_string(), "src/OrderValidator.ts".to_string()],
        index,
        total_tokens: 100,
        extensions: vec!["ts".to_string()],
        file_token_counts: vec![50, 50],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process"],
        "class": "OrderService",
        "depth": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = v["callTree"].as_array().unwrap();
    if !tree.is_empty() {
        assert!(v.get("hint").is_none(),
            "Should NOT have hint when callers are found. Got: {:?}", v.get("hint"));
    }
}

// ─── MINOR-7 / MINOR-8: per-level truncation signal ───────────────

#[test]
fn test_per_level_truncation_reports_dropped_count() {
    // 5 caller classes (ClassB..ClassF) each with one method DoWork() that
    // calls target ClassA.Process. With max_callers_per_level=2 we expect
    // `per_level_dropped == 3` (5 collected - 2 kept).
    use crate::{ContentIndex, Posting};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::collections::HashSet;

    let mut definitions = vec![
        class_def(0, "ClassA", vec![]),                          // idx 0
        method_def(0, "Process", "ClassA", 1, 5),                // idx 1 (target)
    ];
    // 5 callers in files 1..=5
    for (i, cls) in ["ClassB", "ClassC", "ClassD", "ClassE", "ClassF"].iter().enumerate() {
        let fid = (i as u32) + 1;
        definitions.push(class_def(fid, cls, vec![]));
        definitions.push(method_def(fid, "DoWork", cls, 1, 10));
    }

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    let files_list: Vec<String> = (0..6)
        .map(|i| format!("src/File{}.cs", i))
        .collect();
    let mut path_to_id = HashMap::new();
    for (i, f) in files_list.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(f)), i as u32);
    }
    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        files: files_list.clone(),
        definitions,
        name_index,
        kind_index,
        file_index,
        path_to_id,
        method_calls: HashMap::new(),
        ..Default::default()
    };

    // Content index: "process" appears at line 5 in files 1..=5 (caller lines)
    // plus the definition line 1 in file 0.
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    let mut process_postings = vec![Posting { file_id: 0, lines: vec![1] }];
    for fid in 1..=5u32 {
        process_postings.push(Posting { file_id: fid, lines: vec![5] });
    }
    index.insert("process".to_string(), process_postings);
    // parent_class pre-filter: each caller file must reference "classa"
    let mut classa_postings = vec![Posting { file_id: 0, lines: vec![1] }];
    for fid in 1..=5u32 {
        classa_postings.push(Posting { file_id: fid, lines: vec![5] });
    }
    index.insert("classa".to_string(), classa_postings);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50; 6],
        ..Default::default()
    };

    let limits = CallerLimits { max_callers_per_level: 2, max_total_nodes: 200 };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::DirectOnly,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 1,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let callers = builder.build("Process", None, 0, &[]);

    assert_eq!(callers.len(), 2, "Expected 2 callers after per-level truncation, got {}", callers.len());
    assert_eq!(builder.per_level_dropped, 3,
        "Expected per_level_dropped = 3 (5 collected - 2 kept), got {}",
        builder.per_level_dropped);
}

#[test]
fn test_per_level_truncation_not_set_when_under_limit() {
    // 2 callers, limit = 10 → nothing dropped, per_level_dropped stays 0.
    use crate::{ContentIndex, Posting};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::collections::HashSet;

    let mut definitions = vec![
        class_def(0, "ClassA", vec![]),
        method_def(0, "Process", "ClassA", 1, 5),
    ];
    for (i, cls) in ["ClassB", "ClassC"].iter().enumerate() {
        let fid = (i as u32) + 1;
        definitions.push(class_def(fid, cls, vec![]));
        definitions.push(method_def(fid, "DoWork", cls, 1, 10));
    }
    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    let files_list: Vec<String> = (0..3).map(|i| format!("src/File{}.cs", i)).collect();
    let mut path_to_id = HashMap::new();
    for (i, f) in files_list.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(f)), i as u32);
    }
    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        files: files_list.clone(),
        definitions,
        name_index,
        kind_index,
        file_index,

        path_to_id,
        method_calls: HashMap::new(),
        ..Default::default()
    };
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    index.insert("process".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![5] },
        Posting { file_id: 2, lines: vec![5] },
    ]);
    index.insert("classa".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![5] },
        Posting { file_id: 2, lines: vec![5] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50; 3],
        ..Default::default()
    };
    let limits = CallerLimits { max_callers_per_level: 10, max_total_nodes: 200 };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::DirectOnly,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 1,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let _ = builder.build("Process", Some("ClassA"), 0, &[]);
    assert_eq!(builder.per_level_dropped, 0, "Nothing should be dropped under the limit");
}

// ─── Advisory hints (interface-vias + low-count) — end-to-end ───────────
//
// These tests exercise the wiring of advisory_hints functions through
// `handle_xray_callers`. Pure-function correctness is covered in
// `mcp::handlers::advisory_hints::tests`; here we only assert that
// hints surface in the response JSON under the `advisories` field.
// See user-stories/xray-response-hints-for-incomplete-results.md.

fn make_ctx_with_idx(def_idx: DefinitionIndex) -> super::HandlerContext {
    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        files: def_idx.files.clone(),
        index: HashMap::new(),
        total_tokens: 0,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![0; def_idx.files.len()],
        ..Default::default()
    };
    super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    }
}

#[test]
fn test_interface_expansion_pages_unique_root_sequence() {
    let definitions = vec![
        DefinitionEntry {
            file_id: 0,
            name: "IDatabaseClient".to_string(),
            kind: DefinitionKind::Interface,
            line_start: 1,
            line_end: 20,
            parent: None,
            signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
        method_def(0, "UpsertMappingAsync", "IDatabaseClient", 5, 6),
        class_def(0, "DatabaseClient", vec!["IDatabaseClient"]),
        method_def(0, "UpsertMappingAsync", "DatabaseClient", 40, 50),
        class_def(0, "AlternateDatabaseClient", vec!["IDatabaseClient"]),
        method_def(0, "UpsertMappingAsync", "AlternateDatabaseClient", 120, 130),
        class_def(1, "Bridge", vec![]),
        method_def(1, "Run", "Bridge", 10, 40),
        class_def(1, "AlternateOnly", vec![]),
        method_def(1, "RunAlternate", "AlternateOnly", 110, 140),
    ];
    let mut method_calls = HashMap::new();
    method_calls.insert(7, vec![
        CallSite {
            method_name: "UpsertMappingAsync".to_string(),
            receiver_type: Some("DatabaseClient".to_string()),
            line: 20,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
        CallSite {
            method_name: "UpsertMappingAsync".to_string(),
            receiver_type: Some("AlternateDatabaseClient".to_string()),
            line: 21,
            call_kind: Default::default(),
            receiver_is_generic: false,
        },
    ]);
    method_calls.insert(9, vec![CallSite {
        method_name: "UpsertMappingAsync".to_string(),
        receiver_type: Some("AlternateDatabaseClient".to_string()),
        line: 120,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);
    let mut definition_index = make_def_index(definitions, method_calls);
    definition_index.path_to_id = definition_index
        .files
        .iter()
        .enumerate()
        .map(|(file_id, file)| {
            (
                crate::path_identity_key(std::path::Path::new(file)),
                file_id as u32,
            )
        })
        .collect();
    definition_index
        .base_type_index
        .insert("idatabaseclient".to_string(), vec![2, 4]);
    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        files: definition_index.files.clone(),
        index: HashMap::from([(
            "upsertmappingasync".to_string(),
            vec![crate::Posting { file_id: 1, lines: vec![20, 21, 120] }],
        )]),
        total_tokens: 3,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![0, 3],
        ..Default::default()
    };
    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(definition_index))),
        server_ext: "ts".to_string(),
        ..Default::default()
    };
    let base_args = json!({
        "method": ["UpsertMappingAsync"],
        "class": "DatabaseClient",
        "depth": 1,
        "resolveInterfaces": true,
        "maxCallersPerLevel": 10,
        "maxResults": 1,
    });

    let first_result = handle_xray_callers(&ctx, &base_args);
    assert!(!first_result.is_error, "{}", first_result.content[0].text);
    let first: Value = serde_json::from_str(&first_result.content[0].text).unwrap();
    assert_eq!(first["callTree"].as_array().unwrap().len(), 1, "{first:#}");
    assert_eq!(first["resultStatus"]["page"]["returned"], 1);
    assert_eq!(first["resultStatus"]["page"]["total"], 2);
    let token = first["resultStatus"]["page"]["continuationToken"]
        .as_str()
        .unwrap();

    let second_result = handle_xray_callers(&ctx, &json!({
        "method": ["UpsertMappingAsync"],
        "class": "DatabaseClient",
        "depth": 1,
        "resolveInterfaces": true,
        "maxCallersPerLevel": 10,
        "maxResults": 1,
        "continuationToken": token,
    }));
    assert!(!second_result.is_error, "{}", second_result.content[0].text);
    let second: Value = serde_json::from_str(&second_result.content[0].text).unwrap();
    assert_eq!(second["callTree"].as_array().unwrap().len(), 1, "{second:#}");
    assert_eq!(second["resultStatus"]["page"]["returned"], 1);
    assert_eq!(second["resultStatus"]["page"]["total"], 2);
    assert_ne!(first["callTree"][0]["method"], second["callTree"][0]["method"]);
    assert!(second["resultStatus"]["page"].get("continuationToken").is_none());
}


#[test]
fn test_interface_decorator_pages_keep_stable_root_sequence_at_depth_three() {
    let definitions = vec![
        DefinitionEntry {
            file_id: 0,
            name: "IFoo".to_string(),
            kind: DefinitionKind::Interface,
            line_start: 1,
            line_end: 10,
            parent: None,
            signature: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        },
        method_def(0, "Go", "IFoo", 5, 6),
        class_def(0, "Decorator", vec!["IFoo"]),
        method_def(0, "Go", "Decorator", 20, 30),
        class_def(1, "ImplB", vec!["IFoo"]),
        method_def(1, "Go", "ImplB", 10, 15),
        class_def(2, "CallerD", vec![]),
        method_def(2, "Run", "CallerD", 5, 10),
        class_def(3, "CallerB", vec![]),
        method_def(3, "Run", "CallerB", 5, 10),
    ];
    let mut method_calls = HashMap::new();
    method_calls.insert(3, vec![CallSite {
        method_name: "Go".to_string(),
        receiver_type: Some("IFoo".to_string()),
        line: 25,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);
    method_calls.insert(7, vec![CallSite {
        method_name: "Go".to_string(),
        receiver_type: Some("Decorator".to_string()),
        line: 7,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);
    method_calls.insert(9, vec![CallSite {
        method_name: "Go".to_string(),
        receiver_type: Some("ImplB".to_string()),
        line: 7,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);

    let mut definition_index = make_def_index(definitions, method_calls);
    definition_index.files = vec![
        "src/Decorator.cs".to_string(),
        "src/ImplB.cs".to_string(),
        "src/CallerD.cs".to_string(),
        "src/CallerB.cs".to_string(),
    ];
    definition_index.extensions = vec!["cs".to_string()];
    definition_index.path_to_id = definition_index
        .files
        .iter()
        .enumerate()
        .map(|(file_id, file)| {
            (
                crate::path_identity_key(std::path::Path::new(file)),
                file_id as u32,
            )
        })
        .collect();
    definition_index
        .base_type_index
        .insert("ifoo".to_string(), vec![2, 4]);
    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        files: definition_index.files.clone(),
        index: HashMap::from([(
            "go".to_string(),
            vec![
                crate::Posting { file_id: 0, lines: vec![25] },
                crate::Posting { file_id: 2, lines: vec![7] },
                crate::Posting { file_id: 3, lines: vec![7] },
            ],
        )]),
        total_tokens: 3,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![1, 0, 1, 1],
        ..Default::default()
    };
    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(definition_index))),
        server_ext: "cs".to_string(),
        ..Default::default()
    };
    let query = json!({
        "method": ["Go"],
        "class": "IFoo",
        "depth": 3,
        "resolveInterfaces": true,
        "maxCallersPerLevel": 10,
        "maxResults": 1,
    });

    let mut token = None;
    let mut roots = Vec::new();
    for expected_offset in 0..3 {
        let mut page_query = query.clone();
        if let Some(current_token) = token.take() {
            page_query["continuationToken"] = json!(current_token);
        }
        let result = handle_xray_callers(&ctx, &page_query);
        assert!(!result.is_error, "{}", result.content[0].text);
        let page: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(page["resultStatus"]["page"]["offset"], expected_offset, "{page:#}");
        assert_eq!(page["resultStatus"]["page"]["total"], 3, "{page:#}");
        assert_eq!(page["callTree"].as_array().unwrap().len(), 1, "{page:#}");
        roots.push(page["callTree"][0]["class"].as_str().unwrap().to_string());
        token = page["resultStatus"]["page"]["continuationToken"]
            .as_str()
            .map(str::to_string);
    }

    assert_eq!(roots, vec!["Decorator", "CallerD", "CallerB"]);
    assert!(token.is_none());
}


#[test]
fn test_advisory_interface_vias_emitted_when_class_implements_interface() {
    // DatabaseClient implements IDatabaseClient. The interface-vias advisory is
    // useful only when implementation expansion was explicitly disabled.
    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "IDatabaseClient".to_string(),
            kind: DefinitionKind::Interface, line_start: 1, line_end: 20,
            parent: None, signature: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        // Method declared on the interface — required by the new
        // `interfaces_declaring_method` gate (interface must declare a
        // method with the searched name for the caveat to fire).
        method_def(0, "UpsertMappingAsync", "IDatabaseClient", 5, 6),
        DefinitionEntry {
            file_id: 0, name: "DatabaseClient".to_string(),
            kind: DefinitionKind::Class, line_start: 30, line_end: 200,
            parent: None, signature: None, modifiers: vec![],
            attributes: vec![], base_types: vec!["IDatabaseClient".to_string()],
        },
        method_def(0, "UpsertMappingAsync", "DatabaseClient", 50, 80),
    ];
    let mut def_idx = make_def_index(definitions, HashMap::new());
    // Wire base_type_index so interface_vias_caveat lookup succeeds.
    // (Definitions order: 0=IDatabaseClient, 1=interface method, 2=DatabaseClient,
    // 3=class method — DatabaseClient is at index 2.)
    def_idx.base_type_index
        .entry("idatabaseclient".to_string())
        .or_default().push(2);

    let ctx = make_ctx_with_idx(def_idx);

    let expanded = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["UpsertMappingAsync"],
        "class": "DatabaseClient",
        "depth": 1,
        "resolveInterfaces": true
    }));
    assert!(!expanded.is_error, "handler should not error: {:?}", expanded.content[0].text);
    let expanded_value: serde_json::Value =
        serde_json::from_str(&expanded.content[0].text).unwrap();
    let expanded_advisories = expanded_value["advisories"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        expanded_advisories
            .iter()
            .filter_map(|value| value.as_str())
            .all(|advisory| !advisory.contains("IDatabaseClient")),
        "expanded mode must not claim interface callsites are excluded: {expanded_value:#}"
    );

    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["UpsertMappingAsync"],
        "class": "DatabaseClient",
        "depth": 1,
        "resolveInterfaces": false
    }));
    assert!(!result.is_error, "handler should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let advisories = v.get("advisories")
        .and_then(|a| a.as_array())
        .unwrap_or_else(|| panic!(
            "expected `advisories` array; got: {}",
            serde_json::to_string_pretty(&v).unwrap()));
    let combined: String = advisories.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n");
    assert!(combined.contains("IDatabaseClient"),
        "advisory should name the interface; got: {combined}");
    assert!(combined.contains("class=IDatabaseClient"),
        "advisory should suggest re-running with the interface; got: {combined}");
    assert!(combined.contains("resolveInterfaces=true"),
        "advisory should explain how to enable expansion; got: {combined}");
}

#[test]
fn test_advisory_interface_vias_absent_when_class_has_no_interface() {
    // Class without interface base types → no interface-vias advisory.
    let definitions = vec![
        class_def(0, "PlainClass", vec![]),
        method_def(0, "DoWork", "PlainClass", 5, 15),
    ];
    let def_idx = make_def_index(definitions, HashMap::new());
    let ctx = make_ctx_with_idx(def_idx);
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["DoWork"],
        "class": "PlainClass",
        "depth": 1
    }));
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let combined = v.get("advisories")
        .and_then(|a| a.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default();
    assert!(!combined.contains("implements interface"),
        "interface-vias advisory must NOT fire here; got: {combined}");
}

#[test]
fn test_advisory_low_count_emitted_for_few_callers() {
    // E2E for the low-count advisory using the builder + handler split,
    // mirroring the working pattern from `test_impact_analysis_finds_test_methods`:
    // build the call tree directly (so we control caller count exactly),
    // then assert the wiring code in `handle_xray_callers` emits the
    // advisories field. Pure-function correctness is in
    // `mcp::handlers::advisory_hints::tests`; here we only verify that
    // a low (≤3) caller count surfaces the `xray_grep ... countOnly=true`
    // hint.
    use crate::{ContentIndex, Posting};
    use std::path::PathBuf;

    // OrderService.process() is called by Caller.run() — exactly 1 caller.
    let definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "OrderService".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "process".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("OrderService".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "Caller".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 1, name: "run".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 30,
            parent: Some("Caller".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(3, vec![CallSite {
        method_name: "process".to_string(),
        receiver_type: Some("OrderService".to_string()),
        line: 20,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);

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
    let files_list = vec![
        "src/OrderService.cs".to_string(),
        "src/Caller.cs".to_string(),
    ];
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/OrderService.cs")), 0);
    path_to_id.insert(crate::path_identity_key(&PathBuf::from("src/Caller.cs")), 1);

    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        files: files_list.clone(),
        definitions,
        name_index,
        kind_index,
        file_index,
        path_to_id,
        method_calls,
        ..Default::default()
    };

    // Content index — drives caller-file pre-filter; both target method name
    // and parent class name must appear as tokens in the caller file.
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    index.insert("process".to_string(), vec![
        Posting { file_id: 0, lines: vec![10] },
        Posting { file_id: 1, lines: vec![20] },
    ]);
    index.insert("orderservice".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 1, lines: vec![20] },
    ]);

    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 50,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![25, 25],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    };
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process"],
        "class": "OrderService",
        "depth": 1
    }));
    assert!(!result.is_error, "handler should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = v["callTree"].as_array().expect("expected callTree array");
    assert!(!tree.is_empty() && tree.len() <= 3,
        "fixture must produce 1..=3 callers for the low-count branch; got tree: {}",
        serde_json::to_string_pretty(&v).unwrap());
    let advisories = v.get("advisories")
        .and_then(|a| a.as_array())
        .unwrap_or_else(|| panic!(
            "expected `advisories`; got: {}",
            serde_json::to_string_pretty(&v).unwrap()));
    let combined: String = advisories.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n");
    assert!(combined.contains("xray_grep") && combined.contains("countOnly=true"),
        "low-count advisory should suggest xray_grep ... countOnly=true; got: {combined}");
}

/// Reusable fixture builder for advisory truncation/multi-method tests.
/// Builds a single class `OrderService` with `process()` plus N caller
/// classes each invoking it. Returns a wired `HandlerContext`.
///
/// Mirrors the wiring pattern from `test_advisory_low_count_emitted_for_few_callers`
/// (full DefinitionIndex + ContentIndex with parent-class postings so the
/// caller-file pre-filter sees both `process` and `orderservice` tokens
/// in every caller file).
fn build_callers_fixture_with_n_callers(num_callers: usize) -> super::HandlerContext {
    use crate::{ContentIndex, Posting};
    use std::path::PathBuf;

    let mut definitions = vec![
        DefinitionEntry {
            file_id: 0, name: "OrderService".to_string(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            file_id: 0, name: "process".to_string(),
            kind: DefinitionKind::Method, line_start: 10, line_end: 20,
            parent: Some("OrderService".to_string()), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        },
    ];

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    let mut files_list = vec!["src/OrderService.cs".to_string()];

    for i in 0..num_callers {
        let file_id = (i + 1) as u32;
        let class_name = format!("Caller{i}");
        let method_name = format!("run{i}");
        files_list.push(format!("src/Caller{i}.cs"));
        // Class def index = 2 + 2*i, method def index = 3 + 2*i
        definitions.push(DefinitionEntry {
            file_id, name: class_name.clone(),
            kind: DefinitionKind::Class, line_start: 1, line_end: 50,
            parent: None, signature: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        });
        let method_def_idx = definitions.len() as u32;
        definitions.push(DefinitionEntry {
            file_id, name: method_name,
            kind: DefinitionKind::Method, line_start: 10, line_end: 30,
            parent: Some(class_name), signature: None,
            modifiers: vec![], attributes: vec![], base_types: vec![],
        });
        method_calls.insert(method_def_idx, vec![CallSite {
            method_name: "process".to_string(),
            receiver_type: Some("OrderService".to_string()),
            line: 20,
            call_kind: Default::default(),
            receiver_is_generic: false,
        }]);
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
    for (i, p) in files_list.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(p)), i as u32);
    }

    let def_idx = DefinitionIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        files: files_list.clone(),
        definitions,
        name_index,
        kind_index,
        file_index,
        path_to_id,
        method_calls,
        ..Default::default()
    };

    let mut process_postings = vec![Posting { file_id: 0, lines: vec![10] }];
    let mut orderservice_postings = vec![Posting { file_id: 0, lines: vec![1] }];
    for i in 0..num_callers {
        let fid = (i + 1) as u32;
        process_postings.push(Posting { file_id: fid, lines: vec![20] });
        orderservice_postings.push(Posting { file_id: fid, lines: vec![20] });
    }
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    index.insert("process".to_string(), process_postings);
    index.insert("orderservice".to_string(), orderservice_postings);

    let token_counts = vec![25u32; files_list.len()];
    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 25 * (1 + num_callers) as u64,
        extensions: vec!["cs".to_string()],
        file_token_counts: token_counts,
        ..Default::default()
    };

    super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        ..Default::default()
    }
}

fn build_down_limit_fixture() -> super::HandlerContext {
    let definitions = vec![
        class_def(0, "Root", vec![]),
        method_def(0, "start", "Root", 5, 15),
        class_def(1, "Alpha", vec![]),
        method_def(1, "alpha", "Alpha", 5, 15),
        class_def(1, "Beta", vec![]),
        method_def(1, "beta", "Beta", 20, 30),
        class_def(1, "Gamma", vec![]),
        method_def(1, "gamma", "Gamma", 35, 45),
    ];
    let mut method_calls = HashMap::new();
    method_calls.insert(1, vec![
        CallSite { method_name: "alpha".to_string(), receiver_type: Some("Alpha".to_string()), line: 7, call_kind: Default::default(), receiver_is_generic: false },
        CallSite { method_name: "beta".to_string(), receiver_type: Some("Beta".to_string()), line: 8, call_kind: Default::default(), receiver_is_generic: false },
        CallSite { method_name: "gamma".to_string(), receiver_type: Some("Gamma".to_string()), line: 9, call_kind: Default::default(), receiver_is_generic: false },
    ]);
    let def_idx = make_def_index(definitions, method_calls);

    super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(crate::ContentIndex::default())),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_idx))),
        server_ext: "ts".to_string(),
        ..Default::default()
    }
}


#[test]
fn test_max_total_nodes_reports_partial_when_eligible_callers_are_omitted() {
    let ctx = build_callers_fixture_with_n_callers(3);

    for cap in 1..=3 {
        let result = handle_xray_callers(&ctx, &serde_json::json!({
            "method": ["process"],
            "class": "OrderService",
            "depth": 1,
            "maxCallersPerLevel": 10,
            "maxTotalNodes": cap
        }));
        assert!(!result.is_error, "handler should not error: {}", result.content[0].text);

        let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["callTree"].as_array().unwrap().len(), cap, "{output:#}");
        let status = &output["resultStatus"];
        let truncated = cap < 3;
        assert_eq!(status["status"], if truncated { "partial" } else { "complete" }, "{output:#}");
        assert_eq!(status["complete"], !truncated, "{output:#}");
        assert_eq!(status["totalKnown"], !truncated, "{output:#}");
        assert_eq!(status["safeForExhaustiveClaims"], !truncated, "{output:#}");
        let total_lower_bound = if truncated { cap + 1 } else { cap };
        assert_eq!(status["shown"]["nodes"].as_u64(), Some(cap as u64), "{output:#}");
        assert_eq!(status["total"]["nodes"].as_u64(), Some(total_lower_bound as u64), "{output:#}");
        assert_eq!(status["omitted"]["nodes"].as_u64(), Some((total_lower_bound - cap) as u64), "{output:#}");
        assert_eq!(status["reasons"].as_array().unwrap().iter()
            .any(|reason| reason == "max_total_nodes_limit"), truncated, "{output:#}");
    }
}


#[test]
fn test_up_max_callers_per_level_zero_reports_partial() {
    let ctx = build_callers_fixture_with_n_callers(3);
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process"],
        "class": "OrderService",
        "depth": 1,
        "maxCallersPerLevel": 0,
        "maxTotalNodes": 10
    }));
    assert!(!result.is_error, "{}", result.content[0].text);

    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["callTree"].as_array().unwrap().is_empty(), "{output:#}");
    assert_eq!(output["summary"]["perLevelTruncated"], true, "{output:#}");
    assert!(output["summary"]["callersDroppedPerLevel"].as_u64().unwrap() >= 1, "{output:#}");
    let status = &output["resultStatus"];
    assert_eq!(status["status"], "partial", "{output:#}");
    assert_eq!(status["complete"], false, "{output:#}");
    assert_eq!(status["totalKnown"], false, "{output:#}");
    assert_eq!(status["shown"]["nodes"], 0, "{output:#}");
    assert!(status["total"]["nodes"].as_u64().unwrap() >= 1, "{output:#}");
    assert!(status["omitted"]["nodes"].as_u64().unwrap() >= 1, "{output:#}");
    assert!(status["reasons"].as_array().unwrap().iter()
        .any(|reason| reason == "max_callers_per_level_limit"), "{output:#}");
}

#[test]
fn test_down_max_callers_per_level_reports_partial_when_callees_are_omitted() {
    let ctx = build_down_limit_fixture();

    for cap in 0..=3 {
        let result = handle_xray_callers(&ctx, &serde_json::json!({
            "method": ["start"],
            "class": "Root",
            "direction": "down",
            "depth": 1,
            "maxCallersPerLevel": cap,
            "maxTotalNodes": 10
        }));
        assert!(!result.is_error, "handler should not error: {}", result.content[0].text);

        let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["callTree"].as_array().unwrap().len(), cap, "{output:#}");
        let status = &output["resultStatus"];
        let truncated = cap < 3;
        assert_eq!(status["status"], if truncated { "partial" } else { "complete" }, "{output:#}");
        assert_eq!(status["complete"], !truncated, "{output:#}");
        assert_eq!(status["totalKnown"], !truncated, "{output:#}");
        assert_eq!(status["safeForExhaustiveClaims"], !truncated, "{output:#}");
        assert_eq!(status["shown"]["nodes"].as_u64(), Some(cap as u64), "{output:#}");
        assert_eq!(status["total"]["nodes"].as_u64(), Some(3), "{output:#}");
        assert_eq!(status["omitted"]["nodes"].as_u64(), Some((3 - cap) as u64), "{output:#}");
        assert_eq!(status["reasons"].as_array().unwrap().iter()
            .any(|reason| reason == "max_callers_per_level_limit"), truncated, "{output:#}");
        if truncated {
            assert_eq!(output["summary"]["perLevelTruncated"], true, "{output:#}");
            assert_eq!(output["summary"]["callersDroppedPerLevel"], 3 - cap, "{output:#}");
        }
    }
}


#[test]
fn test_down_max_total_nodes_preserves_exact_fit_completeness() {
    let ctx = build_down_limit_fixture();

    for cap in 1..=3 {
        let result = handle_xray_callers(&ctx, &serde_json::json!({
            "method": ["start"],
            "class": "Root",
            "direction": "down",
            "depth": 1,
            "maxCallersPerLevel": 10,
            "maxTotalNodes": cap
        }));
        assert!(!result.is_error, "handler should not error: {}", result.content[0].text);

        let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["callTree"].as_array().unwrap().len(), cap, "{output:#}");
        let status = &output["resultStatus"];
        let truncated = cap < 3;
        assert_eq!(status["status"], if truncated { "partial" } else { "complete" }, "{output:#}");
        assert_eq!(status["totalKnown"], !truncated, "{output:#}");
        assert_eq!(status["safeForExhaustiveClaims"], !truncated, "{output:#}");
        let total_lower_bound = if truncated { cap + 1 } else { cap };
        assert_eq!(status["shown"]["nodes"].as_u64(), Some(cap as u64), "{output:#}");
        assert_eq!(status["total"]["nodes"].as_u64(), Some(total_lower_bound as u64), "{output:#}");
        assert_eq!(status["omitted"]["nodes"].as_u64(), Some((total_lower_bound - cap) as u64), "{output:#}");
        assert_eq!(status["reasons"].as_array().unwrap().iter()
            .any(|reason| reason == "max_total_nodes_limit"), truncated, "{output:#}");
    }
}


#[test]
fn test_advisory_low_count_suppressed_when_truncated() {
    // Regression: the low-count advisory must NOT fire when the result was
    // truncated by `maxCallersPerLevel`. Otherwise it lies — "Found 2 callers"
    // would appear for a method that actually has 5 callers, mis-attributing
    // the cap to AST blind spots instead of response sizing.
    //
    // Setup: 5 real callers, but maxCallersPerLevel=2 → tree has 2 nodes,
    // summary has perLevelTruncated=true. Advisory must be absent.
    let ctx = build_callers_fixture_with_n_callers(5);
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process"],
        "class": "OrderService",
        "depth": 1,
        "maxCallersPerLevel": 2
    }));
    assert!(!result.is_error, "handler should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let tree = v["callTree"].as_array().expect("expected callTree array");
    assert_eq!(tree.len(), 2, "maxCallersPerLevel=2 should cap to 2 nodes; got: {}",
        serde_json::to_string_pretty(&v).unwrap());
    let summary = &v["summary"];
    assert_eq!(summary["perLevelTruncated"], serde_json::Value::Bool(true),
        "expected perLevelTruncated=true; got summary: {summary}");
    // The interface-vias advisory may still fire (it's about class= filter
    // shape, not result count) — here OrderService has no interfaces, so
    // there should be NO advisories at all.
    let advisories = v.get("advisories").and_then(|a| a.as_array());
    if let Some(arr) = advisories {
        let combined: String = arr.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n");
        assert!(!combined.contains("countOnly=true"),
            "low-count advisory must NOT fire under truncation; got: {combined}");
    }
}

#[test]
fn test_advisory_low_count_emitted_in_multi_method_batch() {
    // Multi-method (batch) wiring regression: handle_multi_method_callers has
    // its own copy of the advisory wiring. This guards against single/multi
    // path drift — same fixture, batched query.
    let ctx = build_callers_fixture_with_n_callers(2);
    let result = handle_xray_callers(&ctx, &serde_json::json!({
        "method": ["process","run0"], // batch path
        "depth": 1
    }));
    assert!(!result.is_error, "batch handler should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let results = v["results"].as_array().expect("batch should return results array");
    let process_result = results.iter()
        .find(|r| r["method"].as_str() == Some("process"))
        .expect("expected per-method result for 'process'");
    let tree = process_result["callTree"].as_array().expect("expected callTree array");
    assert!(!tree.is_empty() && tree.len() <= 3,
        "fixture must produce 1..=3 callers; got: {}",
        serde_json::to_string_pretty(process_result).unwrap());
    let advisories = process_result.get("advisories")
        .and_then(|a| a.as_array())
        .unwrap_or_else(|| panic!(
            "expected advisories on per-method result in batch path; got: {}",
            serde_json::to_string_pretty(process_result).unwrap()));
    let combined: String = advisories.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n");
    assert!(combined.contains("xray_grep") && combined.contains("countOnly=true"),
        "batch path low-count advisory should match single-method format; got: {combined}");
}



// ─── impactAnalysis bounded-collection: starvation/truncation contract ───
// Story: docs/user-stories/todo_approved_2026-04-24_bounded-impact-analysis-test-starvation-and-truncation-contract.md
//
// The bounded-collection cap (max_callers_per_level * 20, capped at 5000)
// guards against latency blow-up on popular method tokens, but it can
// silently starve test callers that appear LATER in posting order than the
// cap allows. These tests pin the degraded-path contract:
//
//   1. when the cap is hit during impact analysis, `impact_analysis_truncated`
//      MUST be set so the response surfaces `impactAnalysisTruncated: true`
//      (a "no tests found" without this signal is a definitive answer; with
//      this signal it's a "may be incomplete" answer);
//   2. the bounded path actually CAN starve late test callers — a query that
//      looks successful (200 OK, results array populated) can return zero
//      tests not because they don't exist but because they were ordered after
//      the cap was filled with production callers. This documents the failure
//      mode so any future fairness fix updates the test together with the code;
//   3. with a `class=` filter, `parent_file_ids` pre-filtering shrinks the
//      candidate set BEFORE the cap is checked — tests survive and the
//      truncation flag stays clear (the recommended path per the story).

/// Build a fixture with `prod_count` production caller files (file_ids 1..=prod_count)
/// followed by `test_count` test caller files (file_ids prod_count+1 ..= prod_count+test_count).
/// Each caller is a class with one method `DoWork` whose body (line 5) calls `Process`
/// on the target class `ClassA` (defined in file 0). Postings are emitted in
/// file_id order, so production callers come first — the exact ordering the
/// starvation story describes.
fn build_impact_starvation_fixture(prod_count: usize, test_count: usize)
    -> (crate::ContentIndex, crate::definitions::DefinitionIndex)
{
    use crate::{ContentIndex, Posting};
    use crate::definitions::CallSite;
    use std::path::PathBuf;

    let mut definitions = vec![
        class_def(0, "ClassA", vec![]),
        method_def(0, "Process", "ClassA", 1, 5),
    ];
    let mut files_list: Vec<String> = vec!["src/ClassA.cs".to_string()];
    // method_calls: caller_di -> [CallSite{Process on ClassA at line 5}]
    // Required by `verify_call_site_target` when a class= filter is active —
    // without these entries every caller is rejected as "no call-site data".
    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    let process_call = || CallSite {
        method_name: "Process".to_string(),
        receiver_type: Some("ClassA".to_string()),
        line: 5,
        call_kind: Default::default(),
        receiver_is_generic: false,
    };

    for i in 0..prod_count {
        let fid = (i as u32) + 1;
        let cls = format!("Prod{}", i);
        files_list.push(format!("src/{}.cs", cls));
        definitions.push(class_def(fid, &cls, vec![]));
        let dowork_di = definitions.len() as u32;
        definitions.push(method_def(fid, "DoWork", &cls, 1, 10));
        method_calls.insert(dowork_di, vec![process_call()]);
    }
    // Test callers: tests/TestCallerN.cs / class TestCallerN { [Fact] DoWork() }
    // Use the `Fact` attribute (xUnit) so `is_test_method` returns true based on
    // the attribute strategy (the path-substring heuristic only fires for files
    // ending with .test.ts / .spec.ts / etc., not for `tests/` segment).
    for i in 0..test_count {
        let fid = (prod_count as u32) + 1 + (i as u32);
        let cls = format!("TestCaller{}", i);
        files_list.push(format!("tests/{}.cs", cls));
        definitions.push(class_def(fid, &cls, vec![]));
        let dowork_di = definitions.len() as u32;
        definitions.push(crate::definitions::DefinitionEntry {
            file_id: fid,
            name: "DoWork".to_string(),
            kind: crate::definitions::DefinitionKind::Method,
            line_start: 1,
            line_end: 10,
            parent: Some(cls.clone()),
            signature: None,
            modifiers: vec![],
            attributes: vec!["Fact".to_string()],
            base_types: vec![],
        });
        method_calls.insert(dowork_di, vec![process_call()]);
    }

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    for (i, def) in definitions.iter().enumerate() {
        let idx = i as u32;
        name_index.entry(def.name.to_lowercase()).or_default().push(idx);
        kind_index.entry(def.kind).or_default().push(idx);
        file_index.entry(def.file_id).or_default().push(idx);
    }
    let mut path_to_id = HashMap::new();
    for (i, f) in files_list.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(f)), i as u32);
    }

    let def_idx = crate::definitions::DefinitionIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        files: files_list.clone(),
        definitions,
        name_index,
        kind_index,
        file_index,
        path_to_id,
        method_calls,
        ..Default::default()
    };

    let mut process_postings = vec![Posting { file_id: 0, lines: vec![1] }];
    for fid in 1..=(prod_count as u32) {
        process_postings.push(Posting { file_id: fid, lines: vec![5] });
    }
    for fid in (prod_count as u32 + 1)..=(prod_count as u32 + test_count as u32) {
        process_postings.push(Posting { file_id: fid, lines: vec![5] });
    }
    let mut classa_postings = vec![Posting { file_id: 0, lines: vec![1] }];
    for fid in 1..=(prod_count as u32 + test_count as u32) {
        classa_postings.push(Posting { file_id: fid, lines: vec![5] });
    }

    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    index.insert("process".to_string(), process_postings);
    index.insert("classa".to_string(), classa_postings);

    let n_files = files_list.len();
    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50; n_files],
        ..Default::default()
    };
    (content_index, def_idx)
}

#[test]
fn test_impact_analysis_cap_sets_truncation_flag_when_collection_capped() {
    // 50 production callers + 5 test callers; max_callers_per_level=2 -> cap=40.
    // Cap fills with the first 40 prod callers -> collection_capped=true ->
    // impact_analysis_truncated MUST be set to true so the response surfaces
    // `impactAnalysisTruncated`.
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::collections::HashSet;

    let (content_index, def_idx) = build_impact_starvation_fixture(50, 5);

    let limits = CallerLimits { max_callers_per_level: 2, max_total_nodes: 10_000 };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::DirectOnly,
        impact_analysis: true,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 1,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let _ = builder.build("Process", None, 0, &[]);

    assert!(impact_truncated.load(Ordering::Relaxed),
        "impact_analysis_truncated MUST be set when collection cap is hit during impactAnalysis. \
         Without this flag, an empty/short testsCovering result is indistinguishable from a definitive \
         'no tests cover this method' answer.");
}

#[test]
fn test_impact_analysis_bounded_collection_starves_late_test_callers() {
    // Documents the current degraded behavior: with production callers ordered
    // BEFORE test callers in postings (the common case for popular helpers /
    // logging utilities), the cap can fill before tests are even visited —
    // tests_found stays empty.
    //
    // If/when a fairness fix lands (e.g. a separate test-caller budget, or a
    // second pass over remaining postings), this test must be updated alongside
    // it: change `tests_found` expectation from empty-but-truncated to
    // populated-and-truncated. Until then, the truncation flag is the ONLY
    // honest signal and consumers MUST gate "no tests found" conclusions on it.
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::collections::HashSet;

    let (content_index, def_idx) = build_impact_starvation_fixture(50, 5);

    let limits = CallerLimits { max_callers_per_level: 2, max_total_nodes: 10_000 };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::DirectOnly,
        impact_analysis: true,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 1,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let _ = builder.build("Process", None, 0, &[]);

    assert!(impact_truncated.load(Ordering::Relaxed),
        "truncation flag must be set so the empty test result below is gated by it");
    assert!(builder.tests_found.is_empty(),
        "DEGRADED PATH (current behavior): late test callers are starved by the cap. \
         tests_found should be empty here — if this assertion now FAILS because tests_found is \
         populated, a fairness fix landed and this test needs to assert the new contract \
         (truncated AND tests visible). Got: {:?}",
        builder.tests_found);
}

#[test]
fn test_impact_analysis_with_class_filter_avoids_starvation() {
    // The recommended path per the story: with a `class=` filter,
    // `parent_file_ids` pre-filtering shrinks the candidate set so the cap
    // is never hit and ALL test callers are visited. To force the
    // pre-filter to actually narrow, we override the "classa" postings to
    // include only a small subset of files (here: 5 prod + 5 tests = 10
    // files, well under the cap=40).
    use crate::Posting;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::collections::HashSet;

    let (mut content_index, def_idx) = build_impact_starvation_fixture(50, 5);

    let mut narrowed = vec![Posting { file_id: 0, lines: vec![1] }];
    for fid in 1..=5u32 {
        narrowed.push(Posting { file_id: fid, lines: vec![5] });
    }
    for fid in 51..=55u32 {
        narrowed.push(Posting { file_id: fid, lines: vec![5] });
    }
    content_index.index.insert("classa".to_string(), narrowed);

    let limits = CallerLimits { max_callers_per_level: 2, max_total_nodes: 10_000 };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::DirectOnly,
        impact_analysis: true,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 1,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let _ = builder.build("Process", Some("ClassA"), 0, &[]);

    assert!(!impact_truncated.load(Ordering::Relaxed),
        "class= filter must narrow the candidate set BEFORE the cap is checked, so the truncation flag stays clear");
    assert!(!builder.tests_found.is_empty(),
        "with class= filter, all test callers must be visible (got: {:?})",
        builder.tests_found);
    assert_eq!(builder.tests_found.len(), 5,
        "all 5 test callers must surface (not capped, not starved)");
}


// ─── Mid-tree interface expansion regression ──────────────────────
// User story:
//   user-stories/user-story_xray-callers-per-node-interface-advisory_2026-05-15.md
// Pre-fix, expand_interface_callers ran ONLY at current_depth == 0, so
// callers reachable through interfaces of intermediate (depth > 0) nodes
// were silently dropped even with resolveInterfaces=true.

#[test]
fn test_mid_tree_iface_expansion_finds_caller_through_sibling_impl() {
    use crate::{ContentIndex, Posting};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::path::PathBuf;

    // Code chain we are simulating:
    //   Worker.Foo()  ←  Impl1.Mid()  ─(interface walk via IMid)→  Impl2.Mid()  ←  Consumer.Run()
    //
    //   * Worker.Foo is the search target (depth 0).
    //   * Impl1.Mid is the only direct text caller of Worker.Foo (depth 1).
    //   * Impl2.Mid does NOT call Worker.Foo, but it implements the same
    //     interface (IMid) as Impl1, and Consumer.Run calls Impl2.Mid.
    //
    // Pre-fix tree (resolveInterfaces=true, depth=0 expansion only):
    //   Worker.Foo
    //     └─ Impl1.Mid     (Consumer.Run NEVER appears — depth-1 node had no
    //                       interface walk)
    //
    // Post-fix tree (mid-tree expansion at depth 1 walks IMid→Impl2):
    //   Worker.Foo
    //     └─ Impl1.Mid
    //          └─ Consumer.Run   (recovered via sibling-impl walk)

    let definitions = vec![
        // 0: Worker class (file 0)
        class_def(0, "Worker", vec![]),
        // 1: Worker.Foo
        method_def(0, "Foo", "Worker", 5, 8),
        // 2: IMid interface (file 1)
        DefinitionEntry {
            file_id: 1, name: "IMid".to_string(),
            kind: DefinitionKind::Interface, line_start: 1, line_end: 5,
            parent: None, signature: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        // 3: IMid.Mid (declares the method on the interface — required by
        //    interfaces_declaring_method gate)
        method_def(1, "Mid", "IMid", 3, 3),
        // 4: Impl1 class : IMid (file 2)
        class_def(2, "Impl1", vec!["IMid"]),
        // 5: Impl1.Mid — calls Worker.Foo()
        method_def(2, "Mid", "Impl1", 50, 60),
        // 6: Impl2 class : IMid (file 3)
        class_def(3, "Impl2", vec!["IMid"]),
        // 7: Impl2.Mid — does NOT call Worker.Foo, but is invoked by Consumer
        method_def(3, "Mid", "Impl2", 50, 60),
        // 8: Consumer class (file 4)
        class_def(4, "Consumer", vec![]),
        // 9: Consumer.Run — calls Impl2.Mid()
        method_def(4, "Run", "Consumer", 60, 70),
    ];

    // Wire concrete (AST-resolved) call sites.
    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(5, vec![CallSite {
        method_name: "Foo".to_string(),
        receiver_type: Some("Worker".to_string()),
        line: 55,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);
    method_calls.insert(9, vec![CallSite {
        method_name: "Mid".to_string(),
        receiver_type: Some("Impl2".to_string()),
        line: 65,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);

    let mut def_idx = make_def_index(definitions, method_calls);
    // make_def_index defaults files to 2 entries — replace with our 5.
    def_idx.files = vec![
        "src/Worker.cs".to_string(),
        "src/IMid.cs".to_string(),
        "src/Impl1.cs".to_string(),
        "src/Impl2.cs".to_string(),
        "src/Consumer.cs".to_string(),
    ];
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, p) in def_idx.files.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(p)), i as u32);
    }
    def_idx.path_to_id = path_to_id;
    // Wire base_type_index so expand_interface_callers' impl walk finds
    // Impl1 (idx 4) and Impl2 (idx 6) under "imid".
    def_idx.base_type_index
        .entry("imid".to_string())
        .or_default()
        .extend([4u32, 6u32]);

    // --- Content index (token postings) ---
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    // "foo": def in Worker.cs (line 5) + call from Impl1.Mid (Impl1.cs line 55)
    index.insert("foo".to_string(), vec![
        Posting { file_id: 0, lines: vec![5] },
        Posting { file_id: 2, lines: vec![55] },
    ]);
    // "mid": def in IMid.cs (3), Impl1.cs (50), Impl2.cs (50) + call in Consumer.cs (65)
    index.insert("mid".to_string(), vec![
        Posting { file_id: 1, lines: vec![3] },
        Posting { file_id: 2, lines: vec![50] },
        Posting { file_id: 3, lines: vec![50] },
        Posting { file_id: 4, lines: vec![65] },
    ]);
    // Class-name tokens needed by parent_file_ids resolution.
    index.insert("worker".to_string(), vec![
        Posting { file_id: 0, lines: vec![1] },
        Posting { file_id: 2, lines: vec![55] },
    ]);
    index.insert("impl2".to_string(), vec![
        Posting { file_id: 3, lines: vec![1] },
        Posting { file_id: 4, lines: vec![65] },
    ]);

    let files_list = def_idx.files.clone();
    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50; 5],
        ..Default::default()
    };

    // --- Run with resolve_interfaces=true: mid-tree expansion ON ---
    //
    // max_depth=2 is intentional: it pins the depth-budget contract.
    // Visible tree shape we expect:
    //   Worker.Foo  (root, depth 0)
    //     └─ Impl1.Mid              (depth 1, direct caller)
    //          └─ Consumer.Run      (depth 2, recovered via mid-tree IMid walk)
    //
    // The interface walk is a *sibling search*: the recurse into Impl2 must
    // happen at `current_depth` (not `current_depth + 1`), otherwise the
    // recurse runs at depth 2, hits `current_depth >= max_depth` immediately,
    // and silently drops Consumer.Run. This test fails if that off-by-one is
    // reintroduced.
    let limits = CallerLimits { max_callers_per_level: 50, max_total_nodes: 200 };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::ExpandInterfaceImplementations,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 2,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let tree = builder.build("Foo", Some("Worker"), 0, &[]);

    // Depth 1: exactly Impl1.Mid (Impl2 does not directly call Worker.Foo).
    assert_eq!(tree.len(), 1, "expected exactly 1 direct caller, got: {:?}", tree);
    let depth1 = &tree[0];
    assert_eq!(depth1["method"].as_str().unwrap(), "Mid");
    assert_eq!(depth1["class"].as_str().unwrap(), "Impl1");

    // Depth 2: Consumer.Run must surface via the IMid→Impl2 mid-tree expansion.
    let depth2 = depth1["callers"].as_array()
        .expect("Impl1.Mid must have callers populated by mid-tree iface expansion");
    let consumer_run = depth2.iter().find(|c| {
        c["method"].as_str() == Some("Run") && c["class"].as_str() == Some("Consumer")
    });
    assert!(
        consumer_run.is_some(),
        "Consumer.Run must appear at depth 2 via IMid→Impl2 mid-tree expansion; got: {:?}",
        depth2
    );

    // --- Negative control 1: resolve_interfaces=false → expansion OFF ---
    // Without interface walk (root or mid-tree), Consumer.Run is unreachable.
    let node_count2 = AtomicUsize::new(0);
    let impact_truncated2 = AtomicBool::new(false);
    let caller_ctx_off = CallerTreeContext {
        resolution_policy: ResolutionPolicy::DirectOnly,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count2, &impact_truncated2)
    };
    let mut builder_off = CallerTreeBuilder {
        ctx: &caller_ctx_off,
        max_depth: 2,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let tree_off = builder_off.build("Foo", Some("Worker"), 0, &[]);
    let consumer_run_off = tree_off.first()
        .and_then(|n| n["callers"].as_array())
        .map(|cs| cs.iter().any(|c| c["method"].as_str() == Some("Run")))
        .unwrap_or(false);
    assert!(
        !consumer_run_off,
        "Consumer.Run must NOT surface when resolveInterfaces=false (no interface walk). \
         Tree: {:?}", tree_off
    );

    // --- Negative control 2: max_depth=1 → mid-tree expand never runs ---
    // The depth-1 build hits `current_depth >= max_depth` at entry and returns
    // empty before reaching the expansion site, so Consumer.Run is absent for
    // a trivial reason (budget exhausted). Pinned so a future regression that
    // hoists the expansion above the early-return would be caught.
    let node_count3 = AtomicUsize::new(0);
    let impact_truncated3 = AtomicBool::new(false);
    let caller_ctx_d1 = CallerTreeContext {
        resolution_policy: ResolutionPolicy::ExpandInterfaceImplementations,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count3, &impact_truncated3)
    };
    let mut builder_d1 = CallerTreeBuilder {
        ctx: &caller_ctx_d1,
        max_depth: 1,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let tree_d1 = builder_d1.build("Foo", Some("Worker"), 0, &[]);
    let depth1_d1 = &tree_d1[0];
    assert!(
        depth1_d1.get("callers").is_none()
            || depth1_d1["callers"].as_array().map(|a| a.is_empty()).unwrap_or(true),
        "max_depth=1 must leave Impl1.Mid without sub-callers (expansion skipped at entry); \
         got: {:?}", depth1_d1
    );
}
#[test]
fn test_root_iface_expansion_honors_visible_depth_budget() {
    // Regression for the pre-existing root-level depth-0 off-by-one in
    // expand_interface_callers. Pre-fix the recurse was hardcoded `1`
    // (== current_depth + 1 for current_depth=0), so the interface-walk
    // branch consumed one MORE depth level than direct-caller branches —
    // visible depth-N nodes on interface-receiver chains were silently
    // dropped at max_depth boundaries.
    //
    // Chain we are simulating (root targets ConcreteImpl1.Method;
    // ConcreteImpl1 has no direct callers but Caller.Run calls
    // _impl2.Method via the IFoo-typed field):
    //   ConcreteImpl1.Method  ←(root iface walk via IFoo→ConcreteImpl2)
    //     └─ Caller.Run         (visible depth 1)
    //          └─ RootCaller.Top  (visible depth 2)
    //
    // With max_depth=2 and post-fix `current_depth` recurse:
    //   Caller.Run is visible at depth 1, RootCaller.Top at depth 2. ✓
    // With max_depth=2 and pre-fix `current_depth + 1` recurse:
    //   build("Method", "ConcreteImpl2", 1) → finds Caller.Run, recurses
    //   build("Run", "Caller", 2) → 2 >= 2 → returns empty → RootCaller.Top
    //   silently absent. ✗
    //
    // So the assertion `tree[0]["callers"][_] contains RootCaller.Top`
    // fails if the root recurse is reverted to `current_depth + 1`.

    use crate::{ContentIndex, Posting};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::path::PathBuf;

    let definitions = vec![
        // 0: IFoo interface (file 0)
        DefinitionEntry {
            file_id: 0, name: "IFoo".to_string(),
            kind: DefinitionKind::Interface, line_start: 1, line_end: 5,
            parent: None, signature: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        // 1: IFoo.Method (declares the method on the interface)
        method_def(0, "Method", "IFoo", 3, 3),
        // 2: ConcreteImpl1 : IFoo (file 1) — root search target
        class_def(1, "ConcreteImpl1", vec!["IFoo"]),
        // 3: ConcreteImpl1.Method
        method_def(1, "Method", "ConcreteImpl1", 50, 60),
        // 4: ConcreteImpl2 : IFoo (file 2) — sibling impl reached via root iface walk
        class_def(2, "ConcreteImpl2", vec!["IFoo"]),
        // 5: ConcreteImpl2.Method
        method_def(2, "Method", "ConcreteImpl2", 50, 60),
        // 6: Caller (file 3)
        class_def(3, "Caller", vec![]),
        // 7: Caller.Run — calls _impl2.Method() via IFoo-typed field
        method_def(3, "Run", "Caller", 50, 60),
        // 8: RootCaller (file 4)
        class_def(4, "RootCaller", vec![]),
        // 9: RootCaller.Top — calls _caller.Run()
        method_def(4, "Top", "RootCaller", 50, 60),
    ];

    let mut method_calls: HashMap<u32, Vec<CallSite>> = HashMap::new();
    method_calls.insert(7, vec![CallSite {
        method_name: "Method".to_string(),
        receiver_type: Some("ConcreteImpl2".to_string()),
        line: 55,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);
    method_calls.insert(9, vec![CallSite {
        method_name: "Run".to_string(),
        receiver_type: Some("Caller".to_string()),
        line: 55,
        call_kind: Default::default(),
        receiver_is_generic: false,
    }]);

    let mut def_idx = make_def_index(definitions, method_calls);
    def_idx.files = vec![
        "src/IFoo.cs".to_string(),
        "src/ConcreteImpl1.cs".to_string(),
        "src/ConcreteImpl2.cs".to_string(),
        "src/Caller.cs".to_string(),
        "src/RootCaller.cs".to_string(),
    ];
    let mut path_to_id: HashMap<PathBuf, u32> = HashMap::new();
    for (i, p) in def_idx.files.iter().enumerate() {
        path_to_id.insert(crate::path_identity_key(&PathBuf::from(p)), i as u32);
    }
    def_idx.path_to_id = path_to_id;
    // Wire base_type_index so root iface walk's impl scan finds both impls.
    def_idx.base_type_index
        .entry("ifoo".to_string())
        .or_default()
        .extend([2u32, 4u32]);

    // Content index: token postings used by parent_file_ids and posting scan.
    let mut index: HashMap<String, Vec<Posting>> = HashMap::new();
    // "method": defs in IFoo.cs (3), ConcreteImpl1.cs (50), ConcreteImpl2.cs (50),
    //          + call from Caller.Run (Caller.cs line 55).
    index.insert("method".to_string(), vec![
        Posting { file_id: 0, lines: vec![3] },
        Posting { file_id: 1, lines: vec![50] },
        Posting { file_id: 2, lines: vec![50] },
        Posting { file_id: 3, lines: vec![55] },
    ]);
    // "run": def in Caller.cs (50), call from RootCaller.Top (RootCaller.cs line 55).
    index.insert("run".to_string(), vec![
        Posting { file_id: 3, lines: vec![50] },
        Posting { file_id: 4, lines: vec![55] },
    ]);
    // Class-name tokens for parent_file_ids resolution.
    index.insert("concreteimpl1".to_string(), vec![Posting { file_id: 1, lines: vec![1] }]);
    index.insert("concreteimpl2".to_string(), vec![
        Posting { file_id: 2, lines: vec![1] },
        Posting { file_id: 3, lines: vec![55] },
    ]);
    index.insert("caller".to_string(), vec![
        Posting { file_id: 3, lines: vec![1] },
        Posting { file_id: 4, lines: vec![55] },
    ]);

    let files_list = def_idx.files.clone();
    let content_index = ContentIndex {
        root: ".".to_string(),
        files: files_list,
        index,
        total_tokens: 100,
        extensions: vec!["cs".to_string()],
        file_token_counts: vec![50; 5],
        ..Default::default()
    };

    let limits = CallerLimits { max_callers_per_level: 50, max_total_nodes: 200 };
    let node_count = AtomicUsize::new(0);
    let impact_truncated = AtomicBool::new(false);
    let caller_ctx = CallerTreeContext {
        resolution_policy: ResolutionPolicy::ExpandInterfaceImplementations,
        ..CallerTreeContext::test_default(&content_index, &def_idx, &limits, &node_count, &impact_truncated)
    };
    let mut builder = CallerTreeBuilder {
        ctx: &caller_ctx,
        max_depth: 2,
        visited: VisitedMethods::default(),
        file_cache: HashMap::new(),
        total_body_lines_emitted: 0,
        root_accounted_callers: HashSet::new(),
        total_limit_hit: false,
        tests_found: Vec::new(),
        per_level_dropped: 0,
        root_page_offset: 0,
        root_page_size: 0,
        root_total_candidates: 0,
        interface_lookup_cache: HashMap::new(),
        unresolved_call_reasons: std::collections::BTreeMap::new(),
        unverified_member_sites: HashSet::new(),
    };
    let tree = builder.build("Method", Some("ConcreteImpl1"), 0, &[]);

    // Visible depth 1: Caller.Run (recovered via root IFoo→ConcreteImpl2 walk).
    assert_eq!(
        tree.len(), 1,
        "expected exactly 1 caller via root iface walk, got: {:?}", tree
    );
    let depth1 = &tree[0];
    assert_eq!(depth1["method"].as_str().unwrap(), "Run");
    assert_eq!(depth1["class"].as_str().unwrap(), "Caller");

    // Visible depth 2: RootCaller.Top — the discriminating assertion.
    let depth2 = depth1["callers"].as_array()
        .expect("Caller.Run must have sub-callers when root iface walk honors depth budget");
    let root_top = depth2.iter().find(|c| {
        c["method"].as_str() == Some("Top") && c["class"].as_str() == Some("RootCaller")
    });
    assert!(
        root_top.is_some(),
        "RootCaller.Top must appear at visible depth 2 — root iface walk must \
         recurse at `current_depth` (NOT `current_depth + 1`); got: {:?}",
        depth2
    );
}

#[test]
#[cfg(feature = "lang-csharp")]
fn test_csharp_by_value_preference_keeps_overloads_of_other_types() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("Binding.cs");
    std::fs::write(&file, r#"class First {
    public void Target(int value) {}
    public void Target(in int value) {}
}
class Second {
    public void Target(in int value) {}
}
class Binder {
    public void Caller() { int local = 1; Unknown().Target(local); }
}
"#).unwrap();
    let mut index = DefinitionIndex {
        root: temp.path().to_string_lossy().to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    crate::definitions::update_file_definitions(&mut index, &file);
    let caller = index.name_index["caller"][0];
    let calls = &index.method_calls[&caller];
    let ordinal = calls.iter().position(|call| call.method_name == "Target").unwrap();

    let (resolution, _) = resolve_call_site_for_graph_with_evidence(
        &calls[ordinal], &index, caller, ordinal, Some("Binder"),
        ResolutionPolicy::DirectOnly, false, None,
    );

    let CSharpCallResolution::Ambiguous(candidates) = resolution else {
        panic!("a call with an unknown receiver must stay ambiguous");
    };
    let mut lines: Vec<_> = candidates.iter()
        .map(|&candidate| index.definitions[candidate as usize].line_start)
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, [2, 6]);
}
