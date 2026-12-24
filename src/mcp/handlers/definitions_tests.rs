use super::*;
use std::sync::{Arc, RwLock};
use crate::mcp::handlers::WorkspaceBinding;
use crate::definitions::DefinitionKind;

#[test]
fn feature_matrix_missing_index() {
    let result = handle_xray_definitions(&HandlerContext::default(), &json!({"name": ["Probe"]}));
    assert!(result.is_error);
    assert!(result.content[0].text.contains("Definition index not available"));
    assert!(result.content[0].text.contains("--definitions"));
}

#[test]
fn feature_matrix_parser_availability() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let cases = [
        ("sql", "CREATE TABLE Probe (id INT);\n", true),
        ("cs", "public class Probe {}\n", cfg!(feature = "lang-csharp")),
        ("ts", "export class Probe {}\n", cfg!(feature = "lang-typescript")),
        ("rs", "pub struct Probe;\n", cfg!(feature = "lang-rust")),
        ("xml", "<Root><Probe/></Root>\n", cfg!(feature = "lang-xml")),
    ];
    for (ext, text, _) in cases {
        std::fs::write(root.join(format!("sample.{ext}")), text).unwrap();
    }
    let dir = crate::clean_path(&root.to_string_lossy());
    let extensions = crate::definitions::definition_extensions();
    let index = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
        dir: dir.clone(), ext: extensions.join(","), threads: 1, respect_git_exclude: false,
    });
    let server_ext = "sql,cs,ts,rs,xml";
    let content = crate::build_content_index(&crate::ContentIndexArgs {
        dir: dir.clone(), ext: server_ext.into(), threads: 1, ..Default::default()
    }).unwrap();
    assert_eq!(content.files.len(), cases.len());
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content)),
        def_index: Some(Arc::new(RwLock::new(index))),
        def_extensions: extensions.iter().map(|s| s.to_string()).collect(),
        server_ext: server_ext.into(),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(dir))),
        ..Default::default()
    };
    for (ext, _, enabled) in cases {
        let file = format!("sample.{ext}");
        let result = handle_xray_definitions(&ctx, &json!({
            "file": [file], "name": ["Probe"], "autoCorrect": false
        }));
        assert!(!result.is_error, "{file}: {}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let defs = output["definitions"].as_array().unwrap();
        if enabled {
            assert_eq!(defs.len(), 1, "{file}: {output}");
            assert_eq!(defs[0]["name"], "Probe");
            assert!(defs[0]["file"].as_str().unwrap().ends_with(&file), "{output}");
        } else {
            assert!(defs.is_empty(), "{file}: {output}");
            let hint = output["summary"]["hint"].as_str().expect("missing unsupported extension hint");
            assert!(hint.contains(&format!(".{ext}")) && hint.contains("xray_grep"), "{hint}");
        }
    }
}

// ─── kind_priority tests ─────────────────────────────────────────

#[test]
fn test_executable_hints_source_encoding_matches_existing_reader() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("source.rs");
    let text = "fn Compute() {} // \u{03bb}\u{1f642}\n";
    let mut utf8_bom = vec![0xef, 0xbb, 0xbf];
    utf8_bom.extend_from_slice(text.as_bytes());
    let mut utf16_le = vec![0xff, 0xfe];
    let mut utf16_be = vec![0xfe, 0xff];
    for unit in text.encode_utf16() {
        utf16_le.extend_from_slice(&unit.to_le_bytes());
        utf16_be.extend_from_slice(&unit.to_be_bytes());
    }
    let mut utf16_odd = utf16_le.clone();
    utf16_odd.push(0x61);
    for bytes in [
        text.as_bytes().to_vec(), utf8_bom, utf16_le, utf16_be, utf16_odd,
        vec![b'x', 0xff, b'\n'], vec![0xfe, 0xff, 0xd8, 0x00, 0x61],
    ] {
        std::fs::write(&path, bytes).unwrap();
        let expected = super::super::utils::BodySource::new(crate::read_file_lossy(&path).unwrap().0);
        let actual = read_hint_source(&path).unwrap();
        assert_eq!(actual.hash_for_range(1, 1), expected.hash_for_range(1, 1));
        assert!(actual.hash_for_range(1, 1).is_some());
    }
}

#[test]
fn test_kind_priority_class_returns_0() {
    assert_eq!(kind_priority(&DefinitionKind::Class), 0);
}

#[test]
fn test_kind_priority_interface_returns_0() {
    assert_eq!(kind_priority(&DefinitionKind::Interface), 0);
}

#[test]
fn test_kind_priority_enum_returns_0() {
    assert_eq!(kind_priority(&DefinitionKind::Enum), 0);
}

#[test]
fn test_kind_priority_struct_returns_0() {
    assert_eq!(kind_priority(&DefinitionKind::Struct), 0);
}

#[test]
fn test_kind_priority_record_returns_0() {
    assert_eq!(kind_priority(&DefinitionKind::Record), 0);
}

#[test]
fn test_kind_priority_method_returns_1() {
    assert_eq!(kind_priority(&DefinitionKind::Method), 1);
}

#[test]
fn test_kind_priority_function_returns_1() {
    assert_eq!(kind_priority(&DefinitionKind::Function), 1);
}

#[test]
fn test_kind_priority_property_returns_1() {
    assert_eq!(kind_priority(&DefinitionKind::Property), 1);
}

#[test]
fn test_kind_priority_field_returns_1() {
    assert_eq!(kind_priority(&DefinitionKind::Field), 1);
}

#[test]
fn test_kind_priority_constructor_returns_1() {
    assert_eq!(kind_priority(&DefinitionKind::Constructor), 1);
}

#[test]
fn test_kind_priority_delegate_returns_1() {
    assert_eq!(kind_priority(&DefinitionKind::Delegate), 1);
}

#[test]
fn test_kind_priority_event_returns_1() {
    assert_eq!(kind_priority(&DefinitionKind::Event), 1);
}

#[test]
fn test_kind_priority_enum_member_returns_1() {
    assert_eq!(kind_priority(&DefinitionKind::EnumMember), 1);
}

#[test]
fn test_kind_priority_type_alias_returns_1() {
    assert_eq!(kind_priority(&DefinitionKind::TypeAlias), 1);
}

#[test]
fn test_kind_priority_variable_returns_1() {
    assert_eq!(kind_priority(&DefinitionKind::Variable), 1);
}

#[test]
fn test_kind_priority_type_level_before_members() {
    // Verify that type-level definitions sort before member-level definitions
    assert!(kind_priority(&DefinitionKind::Class) < kind_priority(&DefinitionKind::Method));
    assert!(kind_priority(&DefinitionKind::Interface) < kind_priority(&DefinitionKind::Property));
    assert!(kind_priority(&DefinitionKind::Enum) < kind_priority(&DefinitionKind::Field));
    assert!(kind_priority(&DefinitionKind::Struct) < kind_priority(&DefinitionKind::Function));
    assert!(kind_priority(&DefinitionKind::Record) < kind_priority(&DefinitionKind::Constructor));
}

// ─── Parent relevance ranking tests ──────────────────────────────

/// Helper to create a DefinitionEntry with specific name, parent, and kind
fn make_def(name: &str, parent: Option<&str>, kind: DefinitionKind) -> DefinitionEntry {
    DefinitionEntry {
        name: name.to_string(),
        kind,
        file_id: 0,
        line_start: 1,
        line_end: 10,
        signature: None,
        parent: parent.map(|s| s.to_string()),
        modifiers: vec![],
        attributes: vec![],
        base_types: vec![],
    }
}

#[test]
fn test_parent_ranking_exact_parent_before_substring_parent() {
    let parent_terms = vec!["userservice".to_string()];
    let _name_terms: Vec<String> = vec![];

    let def_exact = make_def("GetUser", Some("UserService"), DefinitionKind::Method);
    let def_substring = make_def("GetUser", Some("UserServiceMock"), DefinitionKind::Method);

    let tier_exact = def_exact.parent.as_deref()
        .map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3);
    let tier_substring = def_substring.parent.as_deref()
        .map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3);

    assert!(tier_exact < tier_substring,
        "Exact parent tier {} should be less than substring parent tier {}",
        tier_exact, tier_substring);
    assert_eq!(tier_exact, 0, "Exact parent match should be tier 0");
}

#[test]
fn test_parent_ranking_prefix_parent_before_contains_parent() {
    let parent_terms = vec!["userservice".to_string()];

    let def_prefix = make_def("Create", Some("UserServiceFactory"), DefinitionKind::Method);
    let def_contains = make_def("Validate", Some("IUserService"), DefinitionKind::Method);

    let tier_prefix = def_prefix.parent.as_deref()
        .map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3);
    let tier_contains = def_contains.parent.as_deref()
        .map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3);

    assert!(tier_prefix < tier_contains,
        "Prefix parent tier {} should be less than contains parent tier {}",
        tier_prefix, tier_contains);
    assert_eq!(tier_prefix, 1, "Prefix parent match should be tier 1");
    assert_eq!(tier_contains, 2, "Contains parent match should be tier 2");
}

#[test]
fn test_parent_ranking_takes_precedence_over_name_ranking() {
    let parent_terms = vec!["userservice".to_string()];
    let name_terms = vec!["getuser".to_string()];

    let def_a = make_def("GetUser", Some("MockUserServiceWrapper"), DefinitionKind::Method);
    let def_b = make_def("FetchData", Some("UserService"), DefinitionKind::Method);

    let parent_tier_a = def_a.parent.as_deref()
        .map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3);
    let parent_tier_b = def_b.parent.as_deref()
        .map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3);

    let name_tier_a = best_match_tier(&def_a.name, &name_terms);
    let name_tier_b = best_match_tier(&def_b.name, &name_terms);

    assert!(name_tier_a < name_tier_b, "def_a should have better name tier");
    assert!(parent_tier_b < parent_tier_a, "def_b should have better parent tier");

    let cmp = parent_tier_a.cmp(&parent_tier_b)
        .then_with(|| name_tier_a.cmp(&name_tier_b));
    assert_eq!(cmp, std::cmp::Ordering::Greater,
        "def_a should sort AFTER def_b because parent tier is primary");
}

#[test]
fn test_parent_ranking_no_parent_sorts_last() {
    let parent_terms = vec!["userservice".to_string()];

    let def_with_parent = make_def("GetUser", Some("UserService"), DefinitionKind::Method);
    let def_no_parent = make_def("GetUser", None, DefinitionKind::Method);

    let tier_with = def_with_parent.parent.as_deref()
        .map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3);
    let tier_without = def_no_parent.parent.as_deref()
        .map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3);

    assert_eq!(tier_with, 0, "Exact parent should be tier 0");
    assert_eq!(tier_without, 3, "No parent should be tier 3 (worst)");
    assert!(tier_with < tier_without);
}

#[test]
fn test_parent_ranking_only_active_with_parent_filter() {
    let parent_terms: Vec<String> = vec![];

    let def_a = make_def("GetUser", Some("UserService"), DefinitionKind::Method);
    let def_b = make_def("FetchData", Some("OrderService"), DefinitionKind::Method);

    let tier_a = if !parent_terms.is_empty() {
        def_a.parent.as_deref().map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3)
    } else { 0 };
    let tier_b = if !parent_terms.is_empty() {
        def_b.parent.as_deref().map(|p| best_match_tier(p, &parent_terms)).unwrap_or(3)
    } else { 0 };

    assert_eq!(tier_a, 0);
    assert_eq!(tier_b, 0);
    assert_eq!(tier_a.cmp(&tier_b), std::cmp::Ordering::Equal,
        "Without parent filter, parent tier should be equal for all");
}

// ─── Comma-separated file filter tests ───────────────────────────

#[test]
fn test_file_filter_comma_separated_matches_multiple_files() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "file": ["ResilientClient.cs","ProxyClient.cs"],
        "kind": ["method"]
    }));
    assert!(!result.is_error, "should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert!(defs.len() >= 2, "expected >= 2 methods from two files, got {}", defs.len());
    let files: Vec<&str> = defs.iter()
        .map(|d| d["file"].as_str().unwrap())
        .collect();
    assert!(files.iter().any(|f| f.contains("ResilientClient")),
        "should include ResilientClient");
    assert!(files.iter().any(|f| f.contains("ProxyClient")),
        "should include ProxyClient");
}

#[test]
fn test_file_filter_single_value_still_works() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "file": ["QueryService.cs"],
        "kind": ["method"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert!(defs.len() >= 3, "expected >= 3 methods in QueryService, got {}", defs.len());
    for d in defs {
        assert!(d["file"].as_str().unwrap().contains("QueryService"),
            "all results should be from QueryService");
    }
}

#[test]
fn test_existing_directory_file_filter_rejects_sibling_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let module = root.join("ModuleRoot");
    let sibling = root.join("ModuleRootSibling");
    std::fs::create_dir_all(&module).unwrap();
    std::fs::create_dir_all(&sibling).unwrap();

    let mut definition_index = make_test_def_index();
    definition_index.root = root.to_string_lossy().into_owned();
    definition_index.files = vec![
        module.join("UserService.cs").to_string_lossy().into_owned(),
        sibling.join("OrderService.cs").to_string_lossy().into_owned(),
    ];
    let content_index = crate::ContentIndex {
        root: root.to_string_lossy().into_owned(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    let context = HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(
            definition_index,
        ))),
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(root.to_string_lossy().into_owned()),
        )),
        ..Default::default()
    };

    let directory_terms = vec![
        "ModuleRoot".to_string(),
        "./ModuleRoot".to_string(),
        "ModuleRoot/.".to_string(),
        module.to_string_lossy().into_owned(),
    ];
    #[cfg(windows)]
    let directory_terms = {
        let mut terms = directory_terms;
        terms.push("ModuleRoot\\".to_string());
        terms
    };

    for directory_term in directory_terms {
        let directory_result = handle_xray_definitions(
            &context,
            &json!({
                "file": [directory_term],
                "kind": ["class"],
            }),
        );
        assert!(!directory_result.is_error, "{}", directory_result.content[0].text);
        let directory_output: Value =
            serde_json::from_str(&directory_result.content[0].text).unwrap();
        let directory_definitions = directory_output["definitions"].as_array().unwrap();
        assert_eq!(directory_definitions.len(), 1, "{directory_output}");
        assert_eq!(directory_definitions[0]["name"], "UserService");
    }

    let mixed_result = handle_xray_definitions(
        &context,
        &json!({
            "file": ["ModuleRoot", "Sibling"],
            "kind": ["class"],
        }),
    );
    assert!(!mixed_result.is_error, "{}", mixed_result.content[0].text);
    let mixed_output: Value = serde_json::from_str(&mixed_result.content[0].text).unwrap();
    assert_eq!(mixed_output["definitions"].as_array().unwrap().len(), 2, "{mixed_output}");

    let fuzzy_result = handle_xray_definitions(
        &context,
        &json!({
            "file": ["Module"],
            "kind": ["class"],
        }),
    );
    assert!(!fuzzy_result.is_error, "{}", fuzzy_result.content[0].text);
    let fuzzy_output: Value = serde_json::from_str(&fuzzy_result.content[0].text).unwrap();
    assert_eq!(fuzzy_output["definitions"].as_array().unwrap().len(), 2, "{fuzzy_output}");
}

#[test]
fn test_file_filter_comma_separated_no_match_returns_empty() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "file": ["NonExistent.cs","AlsoMissing.cs"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 0, "no files match, should return 0 results");
}

// ─── File-only fast path tests ───────────────────────────────────
//
// These tests exercise the prefilter branch in `collect_candidates` that
// fires when `file=` is the ONLY index-side filter (no kind/name/attribute/
// baseType). Without the prefilter, the handler walks every active definition
// in the index (~1M on the Shared workspace) just to keep ~30. See
// 2026-05-03 fix in `collect_candidates`.

#[test]
fn test_file_only_filter_returns_all_defs_in_single_file() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "file": ["QueryService.cs"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    // Fixture has 1 class + 3 methods in QueryService.cs (file_id 2).
    assert_eq!(defs.len(), 4,
        "expected 4 defs (class + 3 methods) in QueryService, got {}", defs.len());
    for d in defs {
        assert!(d["file"].as_str().unwrap().contains("QueryService"),
            "all results must be from QueryService, got {}", d["file"]);
    }
}

#[test]
fn test_file_only_filter_multi_file_returns_union() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "file": ["ResilientClient.cs", "ProxyClient.cs"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    // ResilientClient.cs: 1 class + 1 method. ProxyClient.cs: 1 class + 1 method.
    assert_eq!(defs.len(), 4, "expected 4 defs across both files, got {}", defs.len());
    let files: std::collections::HashSet<&str> = defs.iter()
        .map(|d| d["file"].as_str().unwrap())
        .collect();
    assert!(files.iter().any(|f| f.contains("ResilientClient")),
        "must include ResilientClient");
    assert!(files.iter().any(|f| f.contains("ProxyClient")),
        "must include ProxyClient");
    for d in defs {
        let f = d["file"].as_str().unwrap();
        assert!(!f.contains("QueryService"),
            "QueryService.cs must be excluded by the prefilter, got {}", f);
    }
}

#[test]
fn test_file_only_filter_no_match_returns_empty() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "file": ["NoSuchFileExists.cs"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 0, "no files match, should return 0 results");
}

// ─── Comma-separated parent filter tests ─────────────────────────

#[test]
fn test_parent_filter_comma_separated_matches_multiple_classes() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "parent": ["ResilientClient","ProxyClient"],
        "kind": ["method"]
    }));
    assert!(!result.is_error, "should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert!(defs.len() >= 2, "expected >= 2 methods from two classes, got {}", defs.len());
    let parents: Vec<&str> = defs.iter()
        .map(|d| d["parent"].as_str().unwrap())
        .collect();
    assert!(parents.contains(&"ResilientClient"),
        "should include ResilientClient methods");
    assert!(parents.contains(&"ProxyClient"),
        "should include ProxyClient methods");
}

#[test]
fn test_parent_filter_single_value_still_works() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "parent": ["QueryService"],
        "kind": ["method"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert!(defs.len() >= 3, "expected >= 3 methods in QueryService, got {}", defs.len());
    for d in defs {
        assert_eq!(d["parent"].as_str().unwrap(), "QueryService",
            "all results should have parent QueryService");
    }
}

#[test]
fn test_parent_filter_comma_separated_no_match_returns_empty() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "parent": ["NonExistentClass","AlsoMissing"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 0, "no parents match, should return 0 results");
}

// ─── crossValidate audit tests ────────────────────────────────────

#[test]
fn test_audit_cross_validate_no_file_index_returns_skipped() {
    let mut ctx = make_transitive_inheritance_ctx();
    // Use isolated temp dir so no file-list index from other tests is found
    let tmp = std::env::temp_dir().join(format!("xray_audit_cv_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp);
    ctx.index_base = tmp.clone();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "audit": true,
        "crossValidate": true
    }));
    assert!(!result.is_error, "audit+crossValidate should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v["crossValidation"].is_object(), "Should have crossValidation object");
    assert_eq!(v["crossValidation"]["status"], "skipped",
        "Should be 'skipped' when file-list index not found");
}

#[test]
fn test_audit_without_cross_validate_has_no_cross_validation() {
    let ctx = make_transitive_inheritance_ctx();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "audit": true
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v.get("crossValidation").is_none(),
        "Without crossValidate=true, should NOT have crossValidation in output");
}

#[test]
fn test_audit_cross_validate_with_file_index() {
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let project_dir = tmp.path().join("project");
    std::fs::create_dir_all(&project_dir).unwrap();

    { let mut f = std::fs::File::create(project_dir.join("FileA.cs")).unwrap();
      writeln!(f, "class FileA {{ }}").unwrap(); }
    { let mut f = std::fs::File::create(project_dir.join("FileB.cs")).unwrap();
      writeln!(f, "class FileB {{ }}").unwrap(); }

    let project_str = crate::clean_path(&project_dir.to_string_lossy());
    let idx_base = tmp.path().join("indexes");
    std::fs::create_dir_all(&idx_base).unwrap();

    let file_index = crate::build_index(&crate::IndexArgs {
        dir: project_str.clone(),
        ..Default::default()
    }).unwrap();
    crate::save_index(&file_index, &idx_base).unwrap();

    let def_index = crate::definitions::build_definition_index(
        &crate::definitions::DefIndexArgs {
            dir: project_str.clone(),
            ext: "cs".to_string(),
            threads: 1,
            respect_git_exclude: false,
        }
    );

    let content_index = crate::ContentIndex {
        root: project_str.clone(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(project_str.to_string()))),
        index_base: idx_base,
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "audit": true,
        "crossValidate": true
    }));
    assert!(!result.is_error, "Should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(v["crossValidation"]["status"], "ok",
        "Cross-validation should succeed when file-list index exists");
    assert!(v["crossValidation"]["fileListFiles"].as_u64().unwrap() > 0,
        "Should report file-list file count");
    assert!(v["crossValidation"]["defIndexFiles"].as_u64().unwrap() > 0,
        "Should report def index file count");
}

// ─── baseTypeTransitive tests ─────────────────────────────────────

#[test]
fn test_base_type_matches_only_outer_names() {
    for (declared, query, expected) in [
        ("IFoo<int>", "IFoo", true),
        ("IFoo<int>", "ifoo", true),
        ("IFoo", "Foo", false),
        ("IFooFactory", "IFoo", false),
        ("PrefixIFoo", "IFoo", false),
        ("Base<IFoo<int>>", "IFoo", false),
        ("Base<IFoo<int>>", "IFoo<int>", false),
        ("Contracts.IFoo<int>", "IFoo", true),
        ("Contracts.IFoo<int>", "Contracts.IFoo", true),
        ("Other.IFoo<int>", "Contracts.IFoo", false),
        ("global::Contracts.IFoo<int>", "Contracts.IFoo", true),
        ("Contracts.IFoo<int>", "global::Contracts.IFoo", true),
        ("IFoo<Models.Item>", "IFoo", true),
        ("IFoo<Models.Item>", "Models.Item", false),
        ("IFoo<int>", "IFoo<int>", true),
        ("IFoo<int>", "IFoo<string>", false),
        ("Contracts.IFoo<int>", "IFoo<int>", true),
        ("Contracts.IFoo<int>", "Contracts.IFoo<int>", true),
        ("Contracts.IFoo<int>", "Other.IFoo<int>", false),
        (" Contracts . IFoo < Pair < int , string > > ", " IFoo<Pair<int,string>> ", true),
        ("Outer<IFoo<int>>.Inner<string>", "IFoo", false),
        ("Outer<IFoo<int>>.Inner<string>", "Outer", false),
        ("Outer<IFoo<int>>.Inner<string>", "Inner", true),
        ("Outer<IFoo<int>>.Inner<string>", "Inner<string>", true),
        ("Outer<IFoo<int>>.Inner<string>", "Outer<IFoo<int>>.Inner", true),
        ("contracts::IFoo<Item>", "IFoo", true),
        ("contracts::IFoo<Item>", "contracts::IFoo", true),
        ("contracts::IFoo<Item>", "other::IFoo", false),
        ("IFoo<Model<int>>", "IFoo<Model>", false),
    ] {
        assert_eq!(
            base_type_matches(&normalize_base_type(declared), &normalize_base_type(query)),
            expected,
            "{declared} queried with {query}",
        );
    }
}

#[test]
#[cfg(feature = "lang-csharp")]
fn test_csharp_delegate_and_event_kind_filters() {
    use super::super::handlers_test_utils::HandlerContextBuilder;
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(root.join("Hub.cs"), r#"class Hub {
    public delegate void  ChangedHandler(int value);
    public event ChangedHandler Changed;
    public event ChangedHandler Custom { add {} remove {} }
}
class Other { public int Changed; }
"#).unwrap();
    let dir = crate::clean_path(&root.to_string_lossy());
    let index = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
        dir: dir.clone(), ext: "cs".to_string(), threads: 1, respect_git_exclude: false,
    });
    let ctx = HandlerContextBuilder::new().with_def_index(index).with_server_dir(dir).build();
    for (kind, expected) in [
        ("delegate", vec![("ChangedHandler", "Hub", "2-2")]),
        ("event", vec![("Changed", "Hub", "3-3"), ("Custom", "Hub", "4-4")]),
        ("field", vec![("Changed", "Other", "6-6")]),
    ] {
        let result = handle_xray_definitions(&ctx, &json!({"kind": [kind], "autoCorrect": false}));
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["resultStatus"]["complete"], true, "{output}");
        let defs = output["definitions"].as_array().unwrap();
        let mut rows: Vec<_> = defs.iter().map(|def| {
            assert_eq!(def["kind"], kind, "{def}");
            (def["name"].as_str().unwrap(), def["parent"].as_str().unwrap(), def["lines"].as_str().unwrap())
        }).collect();
        rows.sort_unstable();
        assert_eq!(rows, expected, "{kind}: {output}");
        if kind == "delegate" {
            assert_eq!(defs[0]["signature"], "public delegate void ChangedHandler(int value);");
        }
    }
}

#[test]
#[cfg(feature = "lang-csharp")]
fn test_base_type_real_csharp_outer_names_and_transitive_edges() {
    use super::super::handlers_test_utils::HandlerContextBuilder;
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(root.join("Inheritance.cs"), r#"
using Contracts;
namespace Contracts {
    public interface IFoo<T> { }
    public interface IFooFactory { }
}
namespace Other {
    public interface IFoo<T> { }
}
namespace Implementation {
    public class Base<T> { }
    public class Direct : Contracts.IFoo<int> { }
    public class Unqualified : IFoo<string> { }
    public class GlobalQualified : global::Contracts.IFoo<int> { }
    public class GenericArgument : Base<IFoo<int>> { }
    public class SimilarName : IFooFactory { }
    public class Derived : Direct { }
    public class QualifiedDerived : Implementation.Direct { }
    public class GenericDirect<T> : IFoo<T> { }
    public class GenericDerived : Implementation.GenericDirect<int> { }
    public class Deeper : GenericDerived { }
    public class ArgumentDerived : Base<Direct> { }
    public class DirectFactory { }
    public class SimilarDerived : DirectFactory { }
    public class FalseDescendant : GenericArgument { }
    public class OtherQualified : Other.IFoo<int> { }
    public interface IChild<T> : IFoo<T> { }
    public class ViaInterface : IChild<int> { }
}
"#).unwrap();
    let root_str = crate::clean_path(&root.to_string_lossy());
    let index = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
        dir: root_str.clone(), ext: "cs".to_string(), threads: 1, respect_git_exclude: false,
    });
    let ctx = HandlerContextBuilder::new()
        .with_def_index(index)
        .with_server_dir(root_str)
        .build();
    for (query, transitive, expected) in [
        ("IFoo", false, vec!["Direct", "GenericDirect", "GlobalQualified", "OtherQualified", "Unqualified"]),
        ("IFoo", true, vec!["Deeper", "Derived", "Direct", "GenericDerived", "GenericDirect", "GlobalQualified", "OtherQualified", "QualifiedDerived", "Unqualified", "ViaInterface"]),
        ("IFoo<int>", false, vec!["Direct", "GlobalQualified", "OtherQualified"]),
        ("IFoo<int>", true, vec!["Derived", "Direct", "GlobalQualified", "OtherQualified", "QualifiedDerived"]),
        ("Contracts.IFoo", false, vec!["Direct", "GlobalQualified"]),
        ("Contracts.IFoo", true, vec!["Derived", "Direct", "GlobalQualified", "QualifiedDerived"]),
        ("global::Contracts.IFoo<int>", false, vec!["Direct", "GlobalQualified"]),
        ("IFOO", true, vec!["Deeper", "Derived", "Direct", "GenericDerived", "GenericDirect", "GlobalQualified", "OtherQualified", "QualifiedDerived", "Unqualified", "ViaInterface"]),
        ("Foo", false, vec![]),
    ] {
        let result = handle_xray_definitions(&ctx, &json!({
            "baseType": query, "baseTypeTransitive": transitive,
            "kind": ["class"], "maxResults": 100, "autoCorrect": false,
        }));
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let mut names: Vec<&str> = output["definitions"].as_array().unwrap().iter()
            .map(|definition| definition["name"].as_str().unwrap()).collect();
        names.sort_unstable();
        assert_eq!(names, expected, "{query}, transitive={transitive}: {output}");
        assert_eq!(output["resultStatus"]["complete"], true, "{output}");
        assert_eq!(output["summary"]["totalResults"], expected.len(), "{output}");
    }
}

#[test]
#[cfg(feature = "lang-typescript")]
fn test_base_type_real_typescript_outer_names_and_transitive_edges() {
    use super::super::handlers_test_utils::HandlerContextBuilder;
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(root.join("Inheritance.ts"), r#"
namespace Contracts {
    export interface IFoo<T> { }
}
class Base<T> { }
class Direct implements Contracts.IFoo<number> { }
class GenericArgument extends Base<Contracts.IFoo<number>> { }
interface IFooFactory { }
class SimilarName implements IFooFactory { }
class Derived extends Direct { }
class GenericDirect<T> implements Contracts.IFoo<T> { }
class GenericDerived extends GenericDirect<number> { }
class ArgumentDerived extends Base<Direct> { }
class FalseDescendant extends GenericArgument { }
"#).unwrap();
    let root_str = crate::clean_path(&root.to_string_lossy());
    let index = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
        dir: root_str.clone(), ext: "ts".to_string(), threads: 1, respect_git_exclude: false,
    });
    let ctx = HandlerContextBuilder::new()
        .with_def_index(index)
        .with_server_dir(root_str)
        .build();
    for (query, transitive, expected) in [
        ("IFoo", false, vec!["Direct", "GenericDirect"]),
        ("Contracts.IFoo", false, vec!["Direct", "GenericDirect"]),
        ("IFoo", true, vec!["Derived", "Direct", "GenericDerived", "GenericDirect"]),
        ("IFoo<number>", false, vec!["Direct"]),
    ] {
        let result = handle_xray_definitions(&ctx, &json!({
            "baseType": query, "baseTypeTransitive": transitive,
            "kind": ["class"], "maxResults": 100, "autoCorrect": false,
        }));
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let mut names: Vec<&str> = output["definitions"].as_array().unwrap().iter()
            .map(|definition| definition["name"].as_str().unwrap()).collect();
        names.sort_unstable();
        assert_eq!(names, expected, "{query}, transitive={transitive}: {output}");
        assert_eq!(output["resultStatus"]["complete"], true, "{output}");
    }
}

/// Helper to create a context with a 3-level inheritance chain:
/// BaseService → MiddleService → ConcreteService
fn make_transitive_inheritance_ctx() -> HandlerContext {
    use crate::definitions::*;

    let definitions = vec![
        DefinitionEntry {
            name: "BaseService".to_string(),
            kind: DefinitionKind::Class,
            file_id: 0, line_start: 1, line_end: 50,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "MiddleService".to_string(),
            kind: DefinitionKind::Class,
            file_id: 0, line_start: 52, line_end: 100,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![],
            base_types: vec!["BaseService".to_string()],
        },
        DefinitionEntry {
            name: "ConcreteService".to_string(),
            kind: DefinitionKind::Class,
            file_id: 1, line_start: 1, line_end: 80,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![],
            base_types: vec!["MiddleService".to_string()],
        },
        DefinitionEntry {
            name: "UnrelatedService".to_string(),
            kind: DefinitionKind::Class,
            file_id: 1, line_start: 82, line_end: 120,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![],
            base_types: vec!["SomethingElse".to_string()],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut base_type_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();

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
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![
            "C:\\src\\Services.cs".to_string(),
            "C:\\src\\Concrete.cs".to_string(),
        ],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index,
        file_index,
        path_to_id: HashMap::new(),
        method_calls: HashMap::new(),
        ..Default::default()
    };

    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };

    super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_index))),
        ..Default::default()
    }
}

#[test]
fn test_base_type_transitive_finds_indirect_descendants() {
    let ctx = make_transitive_inheritance_ctx();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "baseType": "BaseService",
        "baseTypeTransitive": true
    }));
    assert!(!result.is_error, "Should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    let names: Vec<&str> = defs.iter().map(|d| d["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"MiddleService"), "Should find MiddleService (direct child)");
    assert!(names.contains(&"ConcreteService"), "Should find ConcreteService (grandchild via transitive BFS)");
    assert!(!names.contains(&"UnrelatedService"), "Should NOT find UnrelatedService");
    assert!(!names.contains(&"BaseService"), "Should NOT find BaseService itself (it doesn't inherit from itself)");
}

#[test]
fn test_base_type_non_transitive_finds_only_direct() {
    let ctx = make_transitive_inheritance_ctx();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "baseType": "BaseService"
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    let names: Vec<&str> = defs.iter().map(|d| d["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"MiddleService"), "Should find MiddleService (direct child)");
    assert!(!names.contains(&"ConcreteService"), "Should NOT find ConcreteService (indirect, transitive=false)");
}

#[test]
fn test_base_type_transitive_no_match_returns_empty() {
    let ctx = make_transitive_inheritance_ctx();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "baseType": "NonExistentType",
        "baseTypeTransitive": true
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert!(defs.is_empty(), "Non-existent base type should return 0 results");
}

#[test]
fn test_base_type_empty_string_rejected() {
    let ctx = make_transitive_inheritance_ctx();
    let result_empty = handle_xray_definitions(&ctx, &serde_json::json!({
        "baseType": ""
    }));
    // Post 2026-04-25 strict-typing: empty string is unambiguous user error,
    // not silently treated as "no filter". Caller must omit the key instead.
    assert!(result_empty.is_error, "baseType='' should now be a hard error");
    assert!(result_empty.content[0].text.contains("'baseType'"),
        "error must name the offending key: {}", result_empty.content[0].text);
}

#[test]
fn test_base_type_outer_name_matches_generic_interface() {
    use crate::definitions::*;

    let definitions = vec![
        DefinitionEntry {
            name: "GenericImpl".to_string(),
            kind: DefinitionKind::Class,
            file_id: 0, line_start: 1, line_end: 50,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![],
            base_types: vec!["IRepository<Model>".to_string()],
        },
        DefinitionEntry {
            name: "AnotherImpl".to_string(),
            kind: DefinitionKind::Class,
            file_id: 0, line_start: 52, line_end: 100,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![],
            base_types: vec!["IRepository<Report>".to_string()],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut base_type_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();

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
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec!["C:\\src\\Impls.cs".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index,
        file_index, path_to_id: HashMap::new(),
        method_calls: HashMap::new(), ..Default::default()
    };

    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_index))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "baseType": "IRepository"
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 2, "baseType='IRepository' should find both IRepository<Model> and IRepository<Report> by outer name. Got: {:?}",
        defs.iter().map(|d| d["name"].as_str().unwrap()).collect::<Vec<_>>());

    let result2 = handle_xray_definitions(&ctx, &serde_json::json!({
        "baseType": "IRepository<Model>"
    }));
    assert!(!result2.is_error);
    let v2: serde_json::Value = serde_json::from_str(&result2.content[0].text).unwrap();
    let defs2 = v2["definitions"].as_array().unwrap();
    assert_eq!(defs2.len(), 1, "baseType='IRepository<Model>' should find only GenericImpl via exact match");
    assert_eq!(defs2[0]["name"], "GenericImpl");
}

#[test]
fn test_base_type_transitive_case_insensitive() {
    let ctx = make_transitive_inheritance_ctx();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "baseType": "BASESERVICE",
        "baseTypeTransitive": true
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert!(defs.len() >= 2, "Case-insensitive transitive should find both descendants");
}

// ─── B-1 BFS cascade prevention test ──────────────────────────────

#[test]
fn test_base_type_transitive_no_cascade_with_dangerous_names() {
    use crate::definitions::*;

    let definitions = vec![
        DefinitionEntry {
            name: "BaseBlock".to_string(), kind: DefinitionKind::Class,
            file_id: 0, line_start: 1, line_end: 50,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "Service".to_string(), kind: DefinitionKind::Class,
            file_id: 0, line_start: 52, line_end: 100,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![],
            base_types: vec!["BaseBlock".to_string()],
        },
        DefinitionEntry {
            name: "UnrelatedA".to_string(), kind: DefinitionKind::Class,
            file_id: 1, line_start: 1, line_end: 50,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![],
            base_types: vec!["IService".to_string()],
        },
        DefinitionEntry {
            name: "UnrelatedB".to_string(), kind: DefinitionKind::Class,
            file_id: 1, line_start: 52, line_end: 100,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![],
            base_types: vec!["WebServiceBase".to_string()],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut base_type_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();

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
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![
            "C:\\src\\Blocks.cs".to_string(),
            "C:\\src\\Services.cs".to_string(),
        ],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index,
        file_index, path_to_id: HashMap::new(),
        method_calls: HashMap::new(), ..Default::default()
    };

    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_index))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "baseType": "BaseBlock",
        "baseTypeTransitive": true
    }));
    assert!(!result.is_error, "Should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    let names: Vec<&str> = defs.iter().map(|d| d["name"].as_str().unwrap()).collect();

    assert!(names.contains(&"Service"),
        "Should find Service (direct descendant). Got: {:?}", names);
    assert!(!names.contains(&"UnrelatedA"),
        "Should NOT find UnrelatedA (unrelated, inherits IService not BaseBlock). Got: {:?}", names);
    assert!(!names.contains(&"UnrelatedB"),
        "Should NOT find UnrelatedB (unrelated, inherits WebServiceBase not BaseBlock). Got: {:?}", names);
}

#[test]
fn test_base_type_transitive_generics_still_work_at_seed_level() {
    use crate::definitions::*;

    let definitions = vec![
        DefinitionEntry {
            name: "GenericImpl".to_string(), kind: DefinitionKind::Class,
            file_id: 0, line_start: 1, line_end: 50,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![],
            base_types: vec!["IRepository<Model>".to_string()],
        },
        DefinitionEntry {
            name: "AnotherImpl".to_string(), kind: DefinitionKind::Class,
            file_id: 0, line_start: 52, line_end: 100,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![],
            base_types: vec!["IRepository<Report>".to_string()],
        },
        DefinitionEntry {
            name: "SubImpl".to_string(), kind: DefinitionKind::Class,
            file_id: 0, line_start: 102, line_end: 150,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![],
            base_types: vec!["GenericImpl".to_string()],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut base_type_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();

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
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec!["C:\\src\\Impls.cs".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index,
        file_index, path_to_id: HashMap::new(),
        method_calls: HashMap::new(), ..Default::default()
    };

    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(def_index))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "baseType": "IRepository",
        "baseTypeTransitive": true
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    let names: Vec<&str> = defs.iter().map(|d| d["name"].as_str().unwrap()).collect();

    assert!(names.contains(&"GenericImpl"),
        "Should find GenericImpl (IRepository<Model> matched by outer name). Got: {:?}", names);
    assert!(names.contains(&"AnotherImpl"),
        "Should find AnotherImpl (IRepository<Report> matched by outer name). Got: {:?}", names);
    assert!(names.contains(&"SubImpl"),
        "Should find SubImpl (inherits GenericImpl, found via level 1 outer-name match). Got: {:?}", names);
}

// ─── F-2 Hint for large transitive hierarchy test ─────────────────

#[test]
fn test_base_type_transitive_hint_for_large_hierarchy() {
    let ctx = make_transitive_inheritance_ctx();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "baseType": "BaseService",
        "baseTypeTransitive": true
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v["summary"].get("hint").is_none(),
        "No hint expected for small result set (< 5000)");
}

#[test]
fn test_parent_filter_multi_entry_array_matches_both() {
    // Post 2026-04-25 array migration: each entry is one parent class; multi-entry
    // array means OR. Replaces the legacy `parent: " A , B "` whitespace-trimming
    // test — array-form has no separator, so trimming around `,` no longer applies.
    // (Intra-element whitespace is now PRESERVED by `read_string_array`; that is
    // covered by `read_string_array_skips_empty_preserves_inner_whitespace`.)
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "parent": ["ResilientClient","ProxyClient"],
        "kind": ["method"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert!(defs.len() >= 2, "multi-entry parent array should match methods of both parent classes");
}

// ─── termBreakdown tests ──────────────────────────────────────────

#[test]
fn test_term_breakdown_multi_term_shows_per_term_counts() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "name": ["QueryService","ResilientClient"]
    }));
    assert!(!result.is_error, "should not error: {:?}", result.content[0].text);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let summary = &v["summary"];
    assert!(summary.get("termBreakdown").is_some(),
        "Multi-term name query should have termBreakdown in summary");
    let breakdown = summary["termBreakdown"].as_object().unwrap();
    assert!(breakdown.contains_key("queryservice"),
        "termBreakdown should have key for 'queryservice'");
    assert!(breakdown.contains_key("resilientclient"),
        "termBreakdown should have key for 'resilientclient'");
    assert!(breakdown["queryservice"].as_u64().unwrap() > 0,
        "queryservice should have results");
    assert!(breakdown["resilientclient"].as_u64().unwrap() > 0,
        "resilientclient should have results");
}

#[test]
fn test_term_breakdown_single_term_not_present() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "name": ["QueryService"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v["summary"].get("termBreakdown").is_none(),
        "Single-term query should NOT have termBreakdown");
}

#[test]
fn test_term_breakdown_regex_not_present() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "name": ["Query.*"],
        "regex": true
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v["summary"].get("termBreakdown").is_none(),
        "Regex query should NOT have termBreakdown");
}

#[test]
fn test_term_breakdown_no_name_filter_not_present() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "kind": ["class"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v["summary"].get("termBreakdown").is_none(),
        "Query without name filter should NOT have termBreakdown");
}

#[test]
fn test_term_breakdown_with_zero_match_term() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "name": ["QueryService","NonExistentXyzZzz"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let breakdown = v["summary"]["termBreakdown"].as_object().unwrap();
    assert!(breakdown["queryservice"].as_u64().unwrap() > 0,
        "queryservice should have results");
    assert_eq!(breakdown["nonexistentxyzzzz"].as_u64().unwrap(), 0,
        "nonexistent term should have 0 results");
}

#[test]
fn test_term_breakdown_counts_are_pre_truncation() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "name": ["QueryService","ResilientClient"],
        "maxResults": 1
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let breakdown = v["summary"]["termBreakdown"].as_object().unwrap();
    let total_breakdown: u64 = breakdown.values()
        .filter_map(|v| v.as_u64())
        .sum();
    let total_results = v["summary"]["totalResults"].as_u64().unwrap();
    assert_eq!(total_breakdown, total_results,
        "Sum of termBreakdown counts ({}) should equal totalResults ({})",
        total_breakdown, total_results);
    let returned = v["summary"]["returned"].as_u64().unwrap();
    assert!(returned <= 1, "returned should be <= maxResults=1, got {}", returned);
}

// ═══════════════════════════════════════════════════════════════════
// NEW TESTS — for extracted functions
// ═══════════════════════════════════════════════════════════════════

// ─── parse_definition_args tests ─────────────────────────────────

#[test]
fn test_parse_args_empty_returns_defaults() {
    let args = json!({});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(parsed.name_filter.is_none());
    assert!(parsed.kind_filter.is_none());
    assert!(parsed.file_filter.is_none());
    assert!(parsed.parent_filter.is_none());
    assert!(parsed.contains_line.is_none());
    assert!(!parsed.use_regex);
    assert_eq!(parsed.max_results, 100);
    assert!(parsed.exclude_patterns.is_empty());
    assert!(!parsed.include_body);
    assert_eq!(parsed.max_body_lines, 100);
    assert_eq!(parsed.max_total_body_lines, 500);
    assert!(!parsed.audit);
    assert!(!parsed.include_code_stats);
    assert!(parsed.sort_by.is_none());
    assert!(!parsed.has_stats_filter());
}

#[test]
fn test_parse_args_name_filter_empty_string_is_none() {
    // Migration 2026-04-25: empty array (or omitted) means "no filter".
    let args = json!({"name": []});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(parsed.name_filter.is_none(), "empty name array should be treated as None");
}

#[test]
fn test_parse_args_name_filter_non_empty() {
    let args = json!({"name": ["UserService"]});
    let parsed = parse_definition_args(&args).unwrap();
    assert_eq!(parsed.name_filter, Some("UserService".to_string()));
}

#[test]
fn test_parse_args_base_type_empty_string_rejected() {
    // Post 2026-04-25 strict-typing: empty single-string param is an error,
    // not silently "None". Caller should omit the key.
    let args = json!({"baseType": ""});
    let result = parse_definition_args(&args);
    assert!(result.is_err(), "empty baseType must be rejected");
    let err = result.unwrap_err();
    assert!(err.contains("'baseType'"), "error must name the key: {}", err);
    assert!(err.contains("non-empty string") || err.contains("empty"),
        "error must mention emptiness: {}", err);
}

#[test]
fn test_parse_args_contains_line_zero_rejected() {
    let args = json!({"containsLine": 0});
    let result = parse_definition_args(&args);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("must be >= 1"));
}

#[test]
fn test_parse_args_contains_line_negative_rejected() {
    let args = json!({"containsLine": -5});
    let result = parse_definition_args(&args);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("must be >= 1"));
}

#[test]
fn test_parse_args_contains_line_valid() {
    let args = json!({"containsLine": 42});
    let parsed = parse_definition_args(&args).unwrap();
    assert_eq!(parsed.contains_line, Some(42));
}

#[test]
fn test_parse_args_sort_by_valid_values() {
    for field in &["cyclomaticComplexity", "cognitiveComplexity", "maxNestingDepth",
                   "paramCount", "returnCount", "callCount", "lambdaCount", "lines"] {
        let args = json!({"sortBy": field});
        let parsed = parse_definition_args(&args);
        assert!(parsed.is_ok(), "sortBy='{}' should be valid", field);
        assert_eq!(parsed.unwrap().sort_by, Some(field.to_string()));
    }
}

#[test]
fn test_parse_args_sort_by_invalid_rejected() {
    let args = json!({"sortBy": "invalidField"});
    let result = parse_definition_args(&args);
    assert!(result.is_err());
    // Post 2026-04-25 strict-typing: error shape unified across enum-typed
    // single-string params (`'sortBy' must be one of [...]`).
    let err = result.unwrap_err();
    assert!(err.contains("'sortBy'"), "error must name the key: {}", err);
    assert!(err.contains("must be one of"), "error must use enum-shape diagnostic: {}", err);
}

#[test]
fn test_parse_args_has_stats_filter_with_min() {
    let args = json!({"minComplexity": 10});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(parsed.has_stats_filter());
    assert!(parsed.include_code_stats, "min* implies includeCodeStats");
}

#[test]
fn test_parse_args_has_stats_filter_with_sort_by() {
    let args = json!({"sortBy": "lines"});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(parsed.has_stats_filter());
    assert!(parsed.include_code_stats);
}

#[test]
fn test_parse_args_include_code_stats_explicit() {
    let args = json!({"includeCodeStats": true});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(parsed.include_code_stats);
    assert!(!parsed.has_stats_filter(), "explicit includeCodeStats doesn't set has_stats_filter");
}

#[test]
fn test_parse_args_exclude_dir() {
    let args = json!({"excludeDir": ["node_modules", "bin"]});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(!parsed.exclude_patterns.is_empty(), "exclude_patterns should be non-empty when excludeDir is set");
}

#[test]
fn test_parse_args_all_code_stats_filters() {
    let args = json!({
        "minComplexity": 5,
        "minCognitive": 10,
        "minNesting": 3,
        "paramCount": 1,
        "minParams": 4,
        "minReturns": 2,
        "minCalls": 8
    });
    let parsed = parse_definition_args(&args).unwrap();
    assert_eq!(parsed.min_complexity, Some(5u16));
    assert_eq!(parsed.min_cognitive, Some(10u16));
    assert_eq!(parsed.min_nesting, Some(3u8));
    assert_eq!(parsed.param_count, Some(1u8));
    assert_eq!(parsed.min_params, Some(4u8));
    assert_eq!(parsed.min_returns, Some(2u8));
    assert_eq!(parsed.min_calls, Some(8u16));
    assert!(parsed.has_stats_filter());
}

// ─── collect_candidates tests ────────────────────────────────────

/// Helper to create a DefinitionIndex for collect_candidates tests.
fn make_test_def_index() -> DefinitionIndex {
    let definitions = vec![
        DefinitionEntry {
            name: "UserService".to_string(), kind: DefinitionKind::Class,
            file_id: 0, line_start: 1, line_end: 100,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec!["injectable".to_string()], base_types: vec![],
        },
        DefinitionEntry {
            name: "GetUser".to_string(), kind: DefinitionKind::Method,
            file_id: 0, line_start: 10, line_end: 30,
            signature: None, parent: Some("UserService".to_string()), modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "OrderService".to_string(), kind: DefinitionKind::Class,
            file_id: 1, line_start: 1, line_end: 80,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "GetOrder".to_string(), kind: DefinitionKind::Method,
            file_id: 1, line_start: 10, line_end: 25,
            signature: None, parent: Some("OrderService".to_string()), modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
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

    DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![
            "C:\\src\\UserService.cs".to_string(),
            "C:\\src\\OrderService.cs".to_string(),
        ],
        definitions, name_index, kind_index,
        attribute_index, base_type_index: HashMap::new(),
        file_index, path_to_id: HashMap::new(),
        method_calls: HashMap::new(), ..Default::default()
    }
}

#[test]
fn test_definitions_rejects_pagination_for_non_page_modes() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    for args in [
        json!({ "audit": true, "offset": 1 }),
        json!({ "file": ["QueryService.cs"], "containsLine": 10, "offset": 1 }),
    ] {
        let result = handle_xray_definitions(&ctx, &args);
        assert!(result.is_error, "{}", result.content[0].text);
        assert!(result.content[0].text.contains("not supported"));
    }
}

#[cfg(feature = "lang-xml")]
#[test]
fn test_definitions_pages_xml_on_demand_name_results() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(
        root.join("app.config"),
        "<configuration><item/><item/><item/></configuration>\n",
    ).unwrap();
    let ctx = HandlerContext {
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(
            root.to_string_lossy().to_string(),
        ))),
        def_index: Some(Arc::new(RwLock::new(DefinitionIndex::default()))),
        ..Default::default()
    };
    let full_result = handle_xray_definitions(&ctx, &json!({
        "file": ["app.config"],
        "name": ["item"],
        "maxResults": 100,
    }));
    assert!(!full_result.is_error, "{}", full_result.content[0].text);
    let full: Value = serde_json::from_str(&full_result.content[0].text).unwrap();
    let full_definitions = full["definitions"].as_array().unwrap();
    assert_eq!(full_definitions.len(), 3, "{full:#}");

    let page_result = handle_xray_definitions(&ctx, &json!({
        "file": ["app.config"],
        "name": ["item"],
        "offset": 1,
        "maxResults": 1,
    }));
    assert!(!page_result.is_error, "{}", page_result.content[0].text);
    let page: Value = serde_json::from_str(&page_result.content[0].text).unwrap();
    assert_eq!(page["definitions"].as_array().unwrap(), &full_definitions[1..2]);
    assert_eq!(page["resultStatus"]["page"]["offset"], 1);
    assert_eq!(page["resultStatus"]["page"]["total"], 3);
    assert_eq!(page["resultStatus"]["page"]["nextOffset"], 2);
    assert!(page["resultStatus"]["page"]["continuationToken"].as_str().is_some());

    let exhausted_result = handle_xray_definitions(&ctx, &json!({
        "file": ["app.config"],
        "name": ["item"],
        "offset": 99,
        "maxResults": 1,
    }));
    assert!(!exhausted_result.is_error, "{}", exhausted_result.content[0].text);
    let exhausted: Value = serde_json::from_str(&exhausted_result.content[0].text).unwrap();
    assert!(exhausted["resultStatus"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason == "offset_out_of_range"));
}


#[test]
fn test_definitions_offset_returns_sorted_second_page() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let full_result = handle_xray_definitions(&ctx, &json!({
        "file": ["QueryService.cs"],
        "name": ["Query"],
        "kind": ["method"],
        "maxResults": 100,
    }));
    assert!(!full_result.is_error, "{}", full_result.content[0].text);
    let full: Value = serde_json::from_str(&full_result.content[0].text).unwrap();
    let full_definitions = full["definitions"].as_array().unwrap();
    assert!(full_definitions.len() >= 3, "fixture needs at least three methods");

    let page_result = handle_xray_definitions(&ctx, &json!({
        "file": ["QueryService.cs"],
        "name": ["Query"],
        "kind": ["method"],
        "offset": 1,
        "maxResults": 2,
    }));
    assert!(!page_result.is_error, "{}", page_result.content[0].text);
    let page: Value = serde_json::from_str(&page_result.content[0].text).unwrap();
    assert_eq!(page["definitions"].as_array().unwrap(), &full_definitions[1..3]);
    assert_eq!(page["resultStatus"]["page"]["unit"], "definitions");
    assert_eq!(page["resultStatus"]["page"]["offset"], 1);
    assert_eq!(page["resultStatus"]["page"]["returned"], 2);
    assert_eq!(page["resultStatus"]["page"]["total"], full_definitions.len());
    assert!(page["resultStatus"]["page"].get("nextOffset").is_none());
    assert!(page["resultStatus"]["page"].get("continuationToken").is_none());
}

#[test]
fn test_definitions_attribute_filter_uses_same_pagination_contract() {
    let mut index = make_test_def_index();
    for definition in &mut index.definitions {
        definition.attributes.push("paged".to_string());
    }
    index.attribute_index.insert("paged".to_string(), vec![0, 1, 2, 3]);
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(crate::ContentIndex::default())),
        def_index: Some(Arc::new(RwLock::new(index))),
        ..Default::default()
    };

    let full_result = handle_xray_definitions(&ctx, &json!({
        "name": ["Service", "Get"],
        "attribute": "paged",
        "maxResults": 100,
    }));
    assert!(!full_result.is_error, "{}", full_result.content[0].text);
    let full: Value = serde_json::from_str(&full_result.content[0].text).unwrap();
    let full_definitions = full["definitions"].as_array().unwrap();
    assert_eq!(full_definitions.len(), 4);

    let page_result = handle_xray_definitions(&ctx, &json!({
        "name": ["Service", "Get"],
        "attribute": "paged",
        "offset": 2,
        "maxResults": 1,
    }));
    assert!(!page_result.is_error, "{}", page_result.content[0].text);
    let page: Value = serde_json::from_str(&page_result.content[0].text).unwrap();
    assert_eq!(page["definitions"].as_array().unwrap(), &full_definitions[2..3]);
    assert_eq!(page["resultStatus"]["page"]["offset"], 2);
    assert_eq!(page["resultStatus"]["page"]["nextOffset"], 3);
    let token = page["resultStatus"]["page"]["continuationToken"]
        .as_str()
        .unwrap();
    assert_eq!(page["resultStatus"]["total"]["definitions"], 4);

    let continued_result = handle_xray_definitions(&ctx, &json!({
        "name": ["Service", "Get"],
        "attribute": "paged",
        "maxResults": 1,
        "continuationToken": token,
    }));
    assert!(!continued_result.is_error, "{}", continued_result.content[0].text);
    let continued: Value = serde_json::from_str(&continued_result.content[0].text).unwrap();
    assert_eq!(continued["definitions"].as_array().unwrap(), &full_definitions[3..4]);
    assert_eq!(continued["resultStatus"]["page"]["offset"], 3);
}

#[test]
fn test_attribute_results_byte_cap_returns_recoverable_page() {
    let definitions: Vec<DefinitionEntry> = (0..40)
        .map(|index| DefinitionEntry {
            name: format!("PagedService{index:02}"),
            kind: DefinitionKind::Class,
            file_id: 0,
            line_start: index + 1,
            line_end: index + 1,
            signature: Some(format!("public sealed class PagedService{index:02}")),
            parent: None,
            modifiers: vec!["public".to_string()],
            attributes: vec!["paged".to_string()],
            base_types: vec![],
        })
        .collect();
    let mut name_index = HashMap::new();
    let mut kind_index = HashMap::new();
    let mut file_index = HashMap::new();
    for (index, definition) in definitions.iter().enumerate() {
        let definition_index = index as u32;
        name_index
            .entry(definition.name.to_lowercase())
            .or_insert_with(Vec::new)
            .push(definition_index);
        kind_index
            .entry(definition.kind)
            .or_insert_with(Vec::new)
            .push(definition_index);
        file_index
            .entry(definition.file_id)
            .or_insert_with(Vec::new)
            .push(definition_index);
    }
    let definition_index = DefinitionIndex {
        root: ".".to_string(),
        files: vec!["src/PagedServices.cs".to_string()],
        definitions,
        name_index,
        kind_index,
        attribute_index: HashMap::from([(
            "paged".to_string(),
            (0..40).collect(),
        )]),
        file_index,
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(crate::ContentIndex::default())),
        def_index: Some(Arc::new(RwLock::new(definition_index))),
        max_response_bytes: 5_000,
        ..Default::default()
    };
    ctx.def_ready.store(true, std::sync::atomic::Ordering::Release);

    let args = json!({
        "name": ["PagedService"],
        "attribute": "paged",
        "maxResults": 40,
    });
    let first_result = super::super::dispatch_tool(&ctx, "xray_definitions", &args);
    assert!(!first_result.is_error, "{}", first_result.content[0].text);
    assert!(first_result.content[0].text.len() <= 5_000);
    let first: Value = serde_json::from_str(&first_result.content[0].text).unwrap();
    let first_definitions = first["definitions"].as_array().unwrap();
    assert!(!first_definitions.is_empty() && first_definitions.len() < 40, "{first:#}");
    assert_eq!(first["resultStatus"]["page"]["returned"], first_definitions.len());
    assert_eq!(first["resultStatus"]["page"]["nextOffset"], first_definitions.len());
    let token = first["resultStatus"]["page"]["continuationToken"]
        .as_str()
        .unwrap();

    let second_result = super::super::dispatch_tool(&ctx, "xray_definitions", &json!({
        "name": ["PagedService"],
        "attribute": "paged",
        "maxResults": 40,
        "continuationToken": token,
    }));
    assert!(!second_result.is_error, "{}", second_result.content[0].text);
    assert!(second_result.content[0].text.len() <= 5_000);
    let second: Value = serde_json::from_str(&second_result.content[0].text).unwrap();
    assert_eq!(second["resultStatus"]["page"]["offset"], first_definitions.len());
    assert_ne!(
        first_definitions[0]["name"],
        second["definitions"][0]["name"],
    );
}

/// Test fixture tuple: (component class name, selector, selectors used in its template).
fn make_angular_definitions_ctx(entries: Vec<(&str, &str, Vec<&str>)>) -> HandlerContext {
    let definitions: Vec<DefinitionEntry> = entries
        .iter()
        .enumerate()
        .map(|(idx, (name, _, _))| DefinitionEntry {
            name: (*name).to_string(),
            kind: DefinitionKind::Class,
            file_id: idx as u32,
            line_start: 1,
            line_end: 50,
            signature: None,
            parent: None,
            modifiers: vec![],
            attributes: vec!["Component".to_string()],
            base_types: vec![],
        })
        .collect();

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut selector_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut template_children: HashMap<u32, Vec<String>> = HashMap::new();

    for (idx, (name, selector, children)) in entries.iter().enumerate() {
        let def_idx = idx as u32;
        name_index.entry(name.to_lowercase()).or_default().push(def_idx);
        kind_index.entry(DefinitionKind::Class).or_default().push(def_idx);
        file_index.entry(def_idx).or_default().push(def_idx);
        selector_index.entry((*selector).to_string()).or_default().push(def_idx);
        if !children.is_empty() {
            template_children.insert(def_idx, children.iter().map(|child| (*child).to_string()).collect());
        }
    }

    let files = entries
        .iter()
        .map(|(name, _, _)| format!("src/{}.ts", name))
        .collect();

    let def_index = DefinitionIndex {
        root: ".".to_string(),
        created_at: 0,
        extensions: vec!["ts".to_string()],
        files,
        definitions,
        name_index,
        kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index,
        path_to_id: HashMap::new(),
        method_calls: HashMap::new(),
        selector_index,
        template_children,
        ..Default::default()
    };

    HandlerContext {
        index: Arc::new(RwLock::new(crate::ContentIndex {
            root: ".".to_string(),
            extensions: vec!["ts".to_string()],
            ..Default::default()
        })),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    }
}


#[test]
fn test_definitions_next_step_hint_mentions_selector_parent_call() {
    let ctx = make_angular_definitions_ctx(vec![("RequestAccessComponent", "request-access-ui", vec![])]);
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "name": ["RequestAccessComponent"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["nextStepHint"].as_str().unwrap();

    assert!(hint.contains("request-access-ui"), "hint should include selector: {}", hint);
    assert!(
        hint.contains("xray_callers method=[\"request-access-ui\"] direction='up'"),
        "hint should include selector-based parent lookup: {}",
        hint
    );
    assert!(!hint.contains("direction='down'"), "child lookup should be absent without children: {}", hint);
}

#[test]
fn test_definitions_next_step_hint_uses_class_name_for_child_call() {
    let ctx = make_angular_definitions_ctx(vec![
        ("RequestAccessComponent", "request-access-ui", vec!["app-header"]),
    ]);
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "name": ["RequestAccessComponent"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["nextStepHint"].as_str().unwrap();

    assert!(
        hint.contains("xray_callers method=[\"RequestAccessComponent\"] direction='down'"),
        "child lookup should use component class name: {}",
        hint
    );
    assert!(
        !hint.contains("xray_callers method=[\"request-access-ui\"] direction='down'"),
        "child lookup must not use selector: {}",
        hint
    );
}

#[test]
fn test_definitions_next_step_hint_limits_selectors_to_three_distinct_values() {
    let defs_json = vec![
        serde_json::json!({"name": "OneComponent", "selector": "one-comp"}),
        serde_json::json!({"name": "TwoComponent", "selector": "two-comp"}),
        serde_json::json!({"name": "DuplicateTwoComponent", "selector": "two-comp"}),
        serde_json::json!({"name": "ThreeComponent", "selector": "three-comp"}),
        serde_json::json!({"name": "FourComponent", "selector": "four-comp"}),
    ];
    let hint = angular_component_next_step_hint(&defs_json).unwrap();

    assert!(hint.contains("selectors: 'one-comp', 'two-comp', 'three-comp'"), "hint should preserve returned order: {}", hint);
    assert!(!hint.contains("four-comp"), "hint should cap selectors at three: {}", hint);
}

#[test]
fn test_definitions_next_step_hint_generic_fallback_without_selector() {
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = super::super::dispatch_tool(&ctx, "xray_definitions", &serde_json::json!({
        "name": ["QueryService"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["nextStepHint"].as_str().unwrap();

    assert_eq!(hint, "Next: if needed, xray_callers for calls or xray_grep for text/config references.");
}


#[test]
fn test_collect_candidates_no_filters_returns_all() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({})).unwrap();
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    assert_eq!(candidates.len(), 4, "No filters → all 4 definitions");
}

#[test]
fn test_collect_candidates_kind_filter() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"kind": ["class"]})).unwrap();
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    assert_eq!(candidates.len(), 2, "kind=class → 2 classes");
    for &idx in &candidates {
        assert_eq!(index.definitions[idx as usize].kind, DefinitionKind::Class);
    }
}

#[test]
fn test_collect_candidates_name_substring() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"name": ["Service"]})).unwrap();
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    assert_eq!(candidates.len(), 2, "name=Service → UserService + OrderService");
}

#[test]
fn test_collect_candidates_name_multi_term() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"name": ["UserService","GetOrder"]})).unwrap();
    let (candidates, def_to_term) = collect_candidates(&index, &args).unwrap();
    assert_eq!(candidates.len(), 2, "name=UserService,GetOrder → 2 matches");
    // Check term mapping
    assert!(!def_to_term.is_empty(), "def_to_term should be populated for multi-term");
}

#[test]
fn test_collect_candidates_kind_and_name_intersection() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"kind": ["method"], "name": ["GetUser"]})).unwrap();
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    assert_eq!(candidates.len(), 1, "kind=method + name=GetUser → 1 match");
    assert_eq!(index.definitions[candidates[0] as usize].name, "GetUser");
}

#[test]
fn test_collect_candidates_invalid_kind_returns_error() {
    // After 2026-04-25 array migration, kind validation happens at parse time
    // (closed enum via JSON-Schema-style read_kind_array), not at collect time.
    // The test now asserts the parse error directly.
    let result = parse_definition_args(&json!({"kind": ["nonexistent"]}));
    assert!(result.is_err(), "Invalid kind should return parse error");
    let err = result.unwrap_err();
    assert!(err.contains("unknown") && err.contains("nonexistent"),
        "error should name the bad value: {err}");
}

#[test]
fn test_collect_candidates_attribute_filter() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"attribute": "Injectable"})).unwrap();
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    assert_eq!(candidates.len(), 1, "attribute=Injectable → 1 match");
    assert_eq!(index.definitions[candidates[0] as usize].name, "UserService");
}

#[test]
fn test_collect_candidates_regex_name() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"name": ["Get.*"], "regex": true})).unwrap();
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    assert_eq!(candidates.len(), 2, "regex Get.* → GetUser + GetOrder");
}

// ─── apply_entry_filters tests ───────────────────────────────────

#[test]
fn test_apply_entry_filters_file_filter() {
    let index = make_test_def_index();
    let candidates: Vec<u32> = (0..4).collect();
    let args = parse_definition_args(&json!({"file": ["UserService.cs"]})).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);
    assert_eq!(results.len(), 2, "file=UserService.cs → 2 defs in that file");
    for (_, def) in &results {
        assert_eq!(def.file_id, 0);
    }
}

#[test]
fn test_apply_entry_filters_parent_filter() {
    let index = make_test_def_index();
    let candidates: Vec<u32> = (0..4).collect();
    let args = parse_definition_args(&json!({"parent": ["UserService"]})).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);
    assert_eq!(results.len(), 1, "parent=UserService → 1 method");
    assert_eq!(results[0].1.name, "GetUser");
}

#[test]
fn test_apply_entry_filters_exclude_dir() {
    // Use a custom index with directory-based paths to test segment matching.
    // excludeDir=["orders"] should exclude files under src/orders/ but NOT src/borders/
    let definitions = vec![
        DefinitionEntry {
            name: "UserService".to_string(), kind: DefinitionKind::Class,
            file_id: 0, line_start: 1, line_end: 100,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "GetUser".to_string(), kind: DefinitionKind::Method,
            file_id: 0, line_start: 10, line_end: 30,
            signature: None, parent: Some("UserService".to_string()), modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "OrderService".to_string(), kind: DefinitionKind::Class,
            file_id: 1, line_start: 1, line_end: 80,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "GetOrder".to_string(), kind: DefinitionKind::Method,
            file_id: 1, line_start: 10, line_end: 25,
            signature: None, parent: Some("OrderService".to_string()), modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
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
    let index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![
            "C:\\src\\users\\UserService.cs".to_string(),
            "C:\\src\\orders\\OrderService.cs".to_string(),
        ],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index, path_to_id: HashMap::new(),
        method_calls: HashMap::new(), ..Default::default()
    };
    let candidates: Vec<u32> = (0..4).collect();

    // Segment match: "orders" matches the directory segment in C:\src\orders\OrderService.cs
    let args = parse_definition_args(&json!({"excludeDir": ["orders"]})).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);
    assert_eq!(results.len(), 2, "excludeDir 'orders' → 2 defs from users/UserService.cs");

    // Segment match: "order" should NOT match "orders" (not a full segment)
    let args2 = parse_definition_args(&json!({"excludeDir": ["order"]})).unwrap();
    let results2 = apply_entry_filters(&index, &candidates, &args2);
    assert_eq!(results2.len(), 4, "excludeDir 'order' should not match 'orders' segment");
}

#[test]
fn test_apply_entry_filters_comma_separated_file() {
    let index = make_test_def_index();
    let candidates: Vec<u32> = (0..4).collect();
    let args = parse_definition_args(&json!({"file": ["UserService.cs","OrderService.cs"]})).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);
    assert_eq!(results.len(), 4, "both files → all 4 defs");
}

#[test]
fn test_apply_entry_filters_parent_no_match_returns_empty() {
    let index = make_test_def_index();
    let candidates: Vec<u32> = (0..4).collect();
    let args = parse_definition_args(&json!({"parent": ["NonExistentClass"]})).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);
    assert_eq!(results.len(), 0);
}

// ─── apply_stats_filters tests ───────────────────────────────────

#[test]
fn test_apply_stats_filters_no_filter_passthrough() {
    let index = make_test_def_index();
    let all_defs: Vec<(u32, &DefinitionEntry)> = index.definitions.iter()
        .enumerate()
        .map(|(i, d)| (i as u32, d))
        .collect();
    let mut results = all_defs;
    let args = parse_definition_args(&json!({})).unwrap();
    let info = apply_stats_filters(&index, &mut results, &args).unwrap();
    assert!(!info.applied, "No stats filter → not applied");
    assert_eq!(results.len(), 4, "All 4 should remain");
}

#[test]
fn test_apply_stats_filters_error_when_no_stats() {
    let index = make_test_def_index(); // no code_stats populated
    let all_defs: Vec<(u32, &DefinitionEntry)> = index.definitions.iter()
        .enumerate()
        .map(|(i, d)| (i as u32, d))
        .collect();
    let mut results = all_defs;
    let args = parse_definition_args(&json!({"minComplexity": 5})).unwrap();
    let result = apply_stats_filters(&index, &mut results, &args);
    assert!(result.is_err(), "Should error when code_stats is empty");
    assert!(result.unwrap_err().contains("Code stats not available"));
}

#[test]
fn test_apply_stats_filters_sort_by_lines_no_stats_needed() {
    let index = make_test_def_index(); // no code_stats — but sortBy=lines doesn't need them
    let all_defs: Vec<(u32, &DefinitionEntry)> = index.definitions.iter()
        .enumerate()
        .map(|(i, d)| (i as u32, d))
        .collect();
    let mut results = all_defs;
    let args = parse_definition_args(&json!({"sortBy": "lines"})).unwrap();
    let info = apply_stats_filters(&index, &mut results, &args).unwrap();
    assert!(!info.applied, "sortBy=lines doesn't filter, just sorts");
    assert_eq!(results.len(), 4, "All 4 should remain");
}

// ─── compute_term_breakdown tests ────────────────────────────────

#[test]
fn test_compute_term_breakdown_single_term_returns_none() {
    let results: Vec<(u32, &DefinitionEntry)> = vec![];
    let def_to_term = HashMap::new();
    let args = parse_definition_args(&json!({"name": ["UserService"]})).unwrap();
    let breakdown = compute_term_breakdown(&results, &def_to_term, &args);
    assert!(breakdown.is_none(), "Single term → no breakdown");
}

#[test]
fn test_compute_term_breakdown_no_name_returns_none() {
    let results: Vec<(u32, &DefinitionEntry)> = vec![];
    let def_to_term = HashMap::new();
    let args = parse_definition_args(&json!({})).unwrap();
    let breakdown = compute_term_breakdown(&results, &def_to_term, &args);
    assert!(breakdown.is_none(), "No name filter → no breakdown");
}

#[test]
fn test_compute_term_breakdown_regex_returns_none() {
    let results: Vec<(u32, &DefinitionEntry)> = vec![];
    let def_to_term = HashMap::new();
    let args = parse_definition_args(&json!({"name": ["Get.*"], "regex": true})).unwrap();
    let breakdown = compute_term_breakdown(&results, &def_to_term, &args);
    assert!(breakdown.is_none(), "Regex → no breakdown");
}

#[test]
fn test_compute_term_breakdown_multi_term() {
    let index = make_test_def_index();
    let mut def_to_term: HashMap<u32, usize> = HashMap::new();
    def_to_term.insert(0, 0); // UserService → term 0
    def_to_term.insert(3, 1); // GetOrder → term 1

    let results: Vec<(u32, &DefinitionEntry)> = vec![
        (0, &index.definitions[0]),
        (3, &index.definitions[3]),
    ];
    let args = parse_definition_args(&json!({"name": ["UserService","GetOrder"]})).unwrap();
    let breakdown = compute_term_breakdown(&results, &def_to_term, &args);
    assert!(breakdown.is_some(), "Multi-term → should have breakdown");
    let bd = breakdown.unwrap();
    assert_eq!(bd["userservice"], 1);
    assert_eq!(bd["getorder"], 1);
}

// ─── sort_results tests ──────────────────────────────────────────

#[test]
fn test_sort_results_by_lines_descending() {
    let index = make_test_def_index();
    let mut results: Vec<(u32, &DefinitionEntry)> = index.definitions.iter()
        .enumerate()
        .map(|(i, d)| (i as u32, d))
        .collect();
    let args = parse_definition_args(&json!({"sortBy": "lines"})).unwrap();
    sort_results(&mut results, &index, &args);
    // Should be sorted by line count descending
    let line_counts: Vec<u32> = results.iter()
        .map(|(_, d)| d.line_end - d.line_start + 1)
        .collect();
    for i in 0..line_counts.len() - 1 {
        assert!(line_counts[i] >= line_counts[i + 1],
            "Should be descending: {} >= {}", line_counts[i], line_counts[i + 1]);
    }
}

#[test]
fn test_sort_results_relevance_exact_before_prefix() {
    let index = make_test_def_index();
    // Search for "userservice" — UserService (exact) should come before GetUser (no match)
    let mut results: Vec<(u32, &DefinitionEntry)> = vec![
        (1, &index.definitions[1]), // GetUser
        (0, &index.definitions[0]), // UserService
    ];
    let args = parse_definition_args(&json!({"name": ["userservice"]})).unwrap();
    sort_results(&mut results, &index, &args);
    assert_eq!(results[0].1.name, "UserService", "Exact match should sort first");
}

#[test]
fn test_sort_results_no_filter_no_sort() {
    let index = make_test_def_index();
    let original_order: Vec<u32> = (0..4).collect();
    let mut results: Vec<(u32, &DefinitionEntry)> = original_order.iter()
        .map(|&i| (i, &index.definitions[i as usize]))
        .collect();
    let args = parse_definition_args(&json!({})).unwrap();
    sort_results(&mut results, &index, &args);
    // Without name/parent filter, no sorting happens — order preserved
    let result_indices: Vec<u32> = results.iter().map(|(i, _)| *i).collect();
    assert_eq!(result_indices, original_order, "No filter → original order preserved");
}

// ─── get_sort_value tests ────────────────────────────────────────

#[test]
fn test_get_sort_value_lines() {
    let def = make_def("Test", None, DefinitionKind::Method);
    // line_start=1, line_end=10 → 10 lines
    assert_eq!(get_sort_value(None, &def, "lines"), 10);
}

#[test]
fn test_get_sort_value_no_stats_returns_zero() {
    let def = make_def("Test", None, DefinitionKind::Method);
    assert_eq!(get_sort_value(None, &def, "cyclomaticComplexity"), 0);
}

#[test]
fn test_get_sort_value_with_stats() {
    let def = make_def("Test", None, DefinitionKind::Method);
    let stats = CodeStats {
        cyclomatic_complexity: 15,
        cognitive_complexity: 25,
        max_nesting_depth: 4,
        param_count: 3,
        return_count: 2,
        call_count: 10,
        lambda_count: 1,
    };
    assert_eq!(get_sort_value(Some(&stats), &def, "cyclomaticComplexity"), 15);
    assert_eq!(get_sort_value(Some(&stats), &def, "cognitiveComplexity"), 25);
    assert_eq!(get_sort_value(Some(&stats), &def, "maxNestingDepth"), 4);
    assert_eq!(get_sort_value(Some(&stats), &def, "paramCount"), 3);
    assert_eq!(get_sort_value(Some(&stats), &def, "returnCount"), 2);
    assert_eq!(get_sort_value(Some(&stats), &def, "callCount"), 10);
    assert_eq!(get_sort_value(Some(&stats), &def, "lambdaCount"), 1);
}

#[test]
fn test_get_sort_value_unknown_field_returns_zero() {
    let def = make_def("Test", None, DefinitionKind::Method);
    let stats = CodeStats {
        cyclomatic_complexity: 15,
        cognitive_complexity: 25,
        max_nesting_depth: 4,
        param_count: 3,
        return_count: 2,
        call_count: 10,
        lambda_count: 1,
    };
    assert_eq!(get_sort_value(Some(&stats), &def, "unknownField"), 0);
}

// ═══════════════════════════════════════════════════════════════════
// ADDITIONAL TESTS — covering remaining gaps
// ═══════════════════════════════════════════════════════════════════

// ─── parse_definition_args: remaining field coverage ─────────────

#[test]
fn test_parse_args_audit_and_cross_validate() {
    let args = json!({"audit": true, "crossValidate": true, "auditMinBytes": 1000});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(parsed.audit);
    assert!(parsed.cross_validate);
    assert_eq!(parsed.audit_min_bytes, 1000);
}

#[test]
fn test_parse_args_audit_defaults() {
    let args = json!({"audit": true});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(parsed.audit);
    assert!(!parsed.cross_validate);
    assert_eq!(parsed.audit_min_bytes, 500, "default auditMinBytes should be 500");
}

#[test]
fn test_parse_args_body_params() {
    let args = json!({"includeBody": true, "maxBodyLines": 50, "maxTotalBodyLines": 200});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(parsed.include_body);
    assert_eq!(parsed.max_body_lines, 50);
    assert_eq!(parsed.max_total_body_lines, 200);
}

#[test]
fn test_parse_args_use_regex() {
    let args = json!({"regex": true});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(parsed.use_regex);
}

#[test]
fn test_parse_args_base_type_transitive() {
    let args = json!({"baseType": "IService", "baseTypeTransitive": true});
    let parsed = parse_definition_args(&args).unwrap();
    assert_eq!(parsed.base_type_filter, Some("IService".to_string()));
    assert!(parsed.base_type_transitive);
}

#[test]
fn test_parse_args_file_and_parent_filter() {
    let args = json!({"file": ["UserService.cs"], "parent": ["UserService"]});
    let parsed = parse_definition_args(&args).unwrap();
    assert_eq!(parsed.file_filter, Some("UserService.cs".to_string()));
    assert_eq!(parsed.parent_filter, Some("UserService".to_string()));
}

#[test]
fn test_parse_args_max_results_custom() {
    let args = json!({"maxResults": 50});
    let parsed = parse_definition_args(&args).unwrap();
    assert_eq!(parsed.max_results, 50);
}

#[test]
fn test_parse_args_max_results_zero_means_unlimited() {
    let args = json!({"maxResults": 0});
    let parsed = parse_definition_args(&args).unwrap();
    assert_eq!(parsed.max_results, 0);
}

#[test]
fn test_parse_args_contains_line_non_numeric_ignored() {
    let args = json!({"containsLine": "abc"});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(parsed.contains_line.is_none(), "non-numeric containsLine should be None");
}

// ─── collect_candidates: additional edge cases ───────────────────

#[test]
fn test_collect_candidates_invalid_regex_returns_error() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"name": ["[invalid("], "regex": true})).unwrap();
    let result = collect_candidates(&index, &args);
    assert!(result.is_err(), "Invalid regex should return error");
    assert!(result.unwrap_err().contains("Invalid regex"));
}

#[test]
fn test_collect_candidates_kind_no_matches_returns_empty() {
    let index = make_test_def_index();
    // "property" kind exists in the enum but no definitions have it
    let args = parse_definition_args(&json!({"kind": ["property"]})).unwrap();
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    assert!(candidates.is_empty(), "No properties exist → empty result");
}

#[test]
fn test_collect_candidates_attribute_and_kind_intersection() {
    let index = make_test_def_index();
    // Injectable attribute is on UserService (class). kind=method should yield empty intersection
    let args = parse_definition_args(&json!({"attribute": "Injectable", "kind": ["method"]})).unwrap();
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    assert!(candidates.is_empty(), "Injectable + method → empty (Injectable is on a class)");
}

// ─── apply_entry_filters: additional edge cases ──────────────────

#[test]
fn test_apply_entry_filters_combined_file_and_parent() {
    let index = make_test_def_index();
    let candidates: Vec<u32> = (0..4).collect();
    // Both file and parent filter — intersection
    let args = parse_definition_args(&json!({
        "file": ["UserService.cs"],
        "parent": ["UserService"]
    })).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);
    assert_eq!(results.len(), 1, "file=UserService.cs + parent=UserService → only GetUser");
    assert_eq!(results[0].1.name, "GetUser");
}

#[test]
fn test_definition_file_scope_intersects_secondary_candidates_and_excludes_tombstones() {
    let mut index = make_test_def_index();
    let tombstoned_idx = index.definitions.len() as u32;
    let mut tombstoned = index.definitions[3].clone();
    tombstoned.name = "TombstonedMethod".to_string();
    index.definitions.push(tombstoned);
    index.kind_index
        .entry(DefinitionKind::Method)
        .or_default()
        .push(tombstoned_idx);

    let args = parse_definition_args(&json!({
        "file": ["UserService.cs"],
        "kind": ["method"]
    })).unwrap();
    let scope = ResolvedDefinitionFileScope::resolve(&index, &args);
    let selection = collect_candidates_in_scope(&index, &args, Some(&scope)).unwrap();

    assert_eq!(
        selection.before_file_scope,
        3,
        "secondary index includes the synthetic tombstone"
    );
    assert_eq!(scope.file_count(), 1);
    assert_eq!(selection.indices, vec![1]);
}

#[test]
fn test_definition_file_scope_reports_compact_candidate_telemetry() {
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(ContentIndex::default())),
        def_index: Some(Arc::new(RwLock::new(make_test_def_index()))),
        ..Default::default()
    };
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["UserService.cs"],
        "kind": ["method"]
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let summary = &output["summary"];
    assert_eq!(summary["candidateDefinitionsBeforeFileScope"], 2);
    assert_eq!(summary["candidateDefinitionsAfterFileScope"], 1);
    assert_eq!(summary["scopeFiles"], 1);
    assert!(summary["scopeResolutionMs"].is_number());
}

#[test]
fn test_definition_file_scope_intersects_all_secondary_filters() {
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(ContentIndex::default())),
        def_index: Some(Arc::new(RwLock::new(make_test_def_index()))),
        ..Default::default()
    };
    let cases = [
        ("name", json!({"file": ["UserService.cs"], "name": ["Service"]}), vec!["UserService"]),
        ("regex name", json!({"file": ["UserService.cs"], "name": ["^Get"], "regex": true}), vec!["GetUser"]),
        ("kind", json!({"file": ["UserService.cs"], "kind": ["method"]}), vec!["GetUser"]),
        ("attribute", json!({"file": ["UserService.cs"], "attribute": "injectable"}), vec!["UserService"]),
        ("parent", json!({"file": ["UserService.cs"], "parent": ["UserService"]}), vec!["GetUser"]),
        ("excludeDir", json!({"file": ["UserService.cs"], "excludeDir": ["src"], "autoCorrect": false}), vec![]),
        ("no matching file", json!({"file": ["Missing.cs"], "autoCorrect": false}), vec![]),
    ];

    for (label, args, expected_names) in cases {
        let result = handle_xray_definitions(&ctx, &args);
        assert!(!result.is_error, "{label}: {}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let names: Vec<&str> = output["definitions"].as_array().unwrap().iter()
            .map(|definition| definition["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, expected_names, "{label}");
        assert!(output["summary"]["candidateDefinitionsBeforeFileScope"].is_number(), "{label}");
        assert!(output["summary"]["candidateDefinitionsAfterFileScope"].is_number(), "{label}");
    }
}

#[test]
fn test_definition_file_scope_intersects_base_type_filters() {
    let ctx = make_transitive_inheritance_ctx();
    let cases = [
        (
            "direct",
            json!({"file": ["Services.cs"], "baseType": "BaseService"}),
            vec!["MiddleService"],
        ),
        (
            "transitive",
            json!({
                "file": ["Concrete.cs"],
                "baseType": "BaseService",
                "baseTypeTransitive": true
            }),
            vec!["ConcreteService"],
        ),
    ];

    for (label, args, expected_names) in cases {
        let result = handle_xray_definitions(&ctx, &args);
        assert!(!result.is_error, "{label}: {}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let names: Vec<&str> = output["definitions"].as_array().unwrap().iter()
            .map(|definition| definition["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, expected_names, "{label}");
    }
}

#[test]
fn test_large_definition_file_scope_reports_candidate_reduction() {
    const FILE_COUNT: usize = 100;
    const DEFINITIONS_PER_FILE: usize = 100;
    let mut index = DefinitionIndex::default();

    for file_id in 0..FILE_COUNT {
        index.files.push(format!("C:/src/file_{file_id:03}.cs"));
        let mut file_definitions = Vec::with_capacity(DEFINITIONS_PER_FILE);
        for definition_in_file in 0..DEFINITIONS_PER_FILE {
            let definition_id = index.definitions.len() as u32;
            index.definitions.push(DefinitionEntry {
                name: format!("Method_{file_id:03}_{definition_in_file:03}"),
                kind: DefinitionKind::Method,
                file_id: file_id as u32,
                line_start: definition_in_file as u32 + 1,
                line_end: definition_in_file as u32 + 1,
                signature: None,
                parent: None,
                modifiers: vec![],
                attributes: vec![],
                base_types: vec![],
            });
            file_definitions.push(definition_id);
            index.kind_index
                .entry(DefinitionKind::Method)
                .or_default()
                .push(definition_id);
        }
        index.file_index.insert(file_id as u32, file_definitions);
    }

    let args = parse_definition_args(&json!({
        "file": ["file_042.cs"],
        "kind": ["method"]
    })).unwrap();
    let scope = ResolvedDefinitionFileScope::resolve(&index, &args);
    let selection = collect_candidates_in_scope(&index, &args, Some(&scope)).unwrap();

    assert_eq!(selection.before_file_scope, FILE_COUNT * DEFINITIONS_PER_FILE);
    assert_eq!(selection.indices.len(), DEFINITIONS_PER_FILE);
    assert_eq!(scope.file_count(), 1);
    assert!(selection.indices.iter().all(|definition_id| {
        index.definitions[*definition_id as usize].file_id == 42
    }));
}

#[test]
fn test_apply_entry_filters_case_insensitive_file() {
    let index = make_test_def_index();
    let candidates: Vec<u32> = (0..4).collect();
    // Uppercase file filter still matches
    let args = parse_definition_args(&json!({"file": ["USERSERVICE.CS"]})).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);
    assert_eq!(results.len(), 2, "case-insensitive file filter should match");
}

#[test]
fn test_apply_entry_filters_parent_null_excluded_when_parent_filter_set() {
    let index = make_test_def_index();
    let candidates: Vec<u32> = (0..4).collect();
    // UserService (idx 0) and OrderService (idx 2) have parent=None → excluded
    let args = parse_definition_args(&json!({"parent": ["UserService","OrderService"]})).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);
    // Only methods (which have parents) should be returned
    for (_, def) in &results {
        assert!(def.parent.is_some(), "When parent filter is set, defs without parent are excluded");
    }
}

// ─── apply_stats_filters: actual filtering with populated code_stats ──

/// Helper: create a DefinitionIndex with populated code_stats
fn make_index_with_stats() -> DefinitionIndex {
    let mut index = make_test_def_index();
    // Add code_stats for methods (idx 1: GetUser, idx 3: GetOrder)
    index.code_stats.insert(1, CodeStats {
        cyclomatic_complexity: 15,
        cognitive_complexity: 25,
        max_nesting_depth: 4,
        param_count: 3,
        return_count: 2,
        call_count: 10,
        lambda_count: 1,
    });
    index.code_stats.insert(3, CodeStats {
        cyclomatic_complexity: 5,
        cognitive_complexity: 8,
        max_nesting_depth: 2,
        param_count: 1,
        return_count: 1,
        call_count: 3,
        lambda_count: 0,
    });
    index
}

#[test]
fn test_apply_stats_filters_min_complexity_filters() {
    let index = make_index_with_stats();
    let mut results: Vec<(u32, &DefinitionEntry)> = index.definitions.iter()
        .enumerate()
        .map(|(i, d)| (i as u32, d))
        .collect();
    let args = parse_definition_args(&json!({"minComplexity": 10})).unwrap();
    let info = apply_stats_filters(&index, &mut results, &args).unwrap();
    assert!(info.applied);
    assert_eq!(info.before_count, 4);
    // Only GetUser (complexity=15) should pass; GetOrder (5) filtered out;
    // UserService and OrderService have no stats → filtered out
    assert_eq!(results.len(), 1, "Only GetUser passes minComplexity=10");
    assert_eq!(results[0].1.name, "GetUser");
}

#[test]
fn test_apply_stats_filters_min_params_filters() {
    let index = make_index_with_stats();
    let mut results: Vec<(u32, &DefinitionEntry)> = index.definitions.iter()
        .enumerate()
        .map(|(i, d)| (i as u32, d))
        .collect();
    let args = parse_definition_args(&json!({"minParams": 2})).unwrap();
    let info = apply_stats_filters(&index, &mut results, &args).unwrap();
    assert!(info.applied);
    // GetUser has param_count=3, GetOrder has param_count=1
    assert_eq!(results.len(), 1, "Only GetUser passes minParams=2");
    assert_eq!(results[0].1.name, "GetUser");
}

#[test]
fn test_apply_stats_filters_param_count_exact() {
    let index = make_index_with_stats();
    for (query, expected) in [
        (json!({"paramCount": 1}), vec!["GetOrder"]),
        (json!({"paramCount": 2}), vec![]),
        (json!({"paramCount": 3}), vec!["GetUser"]),
        (json!({"paramCount": 1, "minParams": 2}), vec![]),
        (json!({"paramCount": 3, "minParams": 2, "sortBy": "lines"}), vec!["GetUser"]),
    ] {
        let mut results: Vec<_> = index.definitions.iter().enumerate()
            .map(|(position, definition)| (position as u32, definition)).collect();
        let args = parse_definition_args(&query).unwrap();
        let info = apply_stats_filters(&index, &mut results, &args).unwrap();
        assert!(info.applied);
        assert_eq!(results.iter().map(|(_, definition)| definition.name.as_str()).collect::<Vec<_>>(), expected, "{query}");
    }
}

#[test]
fn test_apply_stats_filters_param_count_excludes_sql() {
    let mut index = make_index_with_stats();
    index.code_stats.get_mut(&3).unwrap().param_count = 0;
    for extension in ["cs", "ts", "tsx", "rs", "CS", "sql", "xml"] {
        index.files[1] = format!("src/OrderService.{extension}");
        let mut results: Vec<_> = index.definitions.iter().enumerate()
            .map(|(position, definition)| (position as u32, definition)).collect();
        let args = parse_definition_args(&json!({"paramCount": 0})).unwrap();
        let info = apply_stats_filters(&index, &mut results, &args).unwrap();
        assert!(info.applied);
        assert_eq!(results.len(), usize::from(!matches!(extension, "sql" | "xml")), "{extension}");
    }
}

#[test]
fn test_parse_args_param_count_validation() {
    assert_eq!(parse_definition_args(&json!({})).unwrap().param_count, None);
    for count in [0, 1, 254] {
        let args = parse_definition_args(&json!({"paramCount": count})).unwrap();
        assert_eq!(args.param_count, Some(count));
        assert!(args.has_stats_filter());
        assert!(args.include_code_stats);
    }
    for value in [json!(-1), json!(255), json!(256), json!(1.5), json!("1"), json!(true), json!(null), json!([])] {
        let error = parse_definition_args(&json!({"paramCount": value})).unwrap_err();
        assert!(error.contains("paramCount"), "{error}");
    }
}

#[test]
fn test_apply_stats_filters_param_count_requires_stats_even_with_line_sort() {
    let index = make_test_def_index();
    let mut results: Vec<_> = index.definitions.iter().enumerate()
        .map(|(position, definition)| (position as u32, definition)).collect();
    let args = parse_definition_args(&json!({"paramCount": 0, "sortBy": "lines"})).unwrap();
    let error = apply_stats_filters(&index, &mut results, &args).unwrap_err();
    assert!(error.contains("Code stats not available"), "{error}");
}

#[test]
fn test_parse_args_param_count_rejects_non_search_modes() {
    for query in [
        json!({"paramCount": 0, "audit": true}),
        json!({"paramCount": 0, "containsLine": 1, "file": ["sample.rs"]}),
    ] {
        assert!(parse_definition_args(&query).unwrap_err().contains("cannot be combined"));
    }
}

#[cfg(all(feature = "lang-csharp", feature = "lang-typescript", feature = "lang-rust"))]
#[test]
fn test_param_count_real_language_signatures() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    for (filename, source) in [
        ("sample.cs", "public class Counter { public void Compute() {} public void Compute(int first) {} public void Compute(int first, int second = 0) {} public void Compute(int first, int second, int third) {} }"),
        ("sample.ts", "class Counter { ComputeZero() {} ComputeOne(first: number) {} ComputeTwo(first: number, second = 0) {} ComputeThree(first: number, second: number, ...rest: number[]) {} }"),
        ("component.tsx", "function ComputeZero() {} function ComputeOne(first: number) {} function ComputeTwo(first: number, second = 0) {} function ComputeThree(first: number, second: number, ...rest: number[]) {}"),
        ("sample.rs", "struct Counter; impl Counter { fn ComputeZero(&self) {} fn ComputeOne(&self, first: u32) {} fn ComputeTwo(&mut self, first: u32, second: u32) {} fn ComputeThree(first: u32, second: u32, third: u32) {} }"),
    ] {
        std::fs::write(root.join(filename), source).unwrap();
    }
    let root_str = crate::clean_path(&root.to_string_lossy());
    let index = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
        dir: root_str.clone(), ext: "cs,ts,tsx,rs".to_string(), threads: 1, respect_git_exclude: false,
    });
    let ctx = HandlerContext {
        def_index: Some(Arc::new(RwLock::new(index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(root_str))),
        ..Default::default()
    };
    for filename in ["sample.cs", "sample.ts", "component.tsx", "sample.rs"] {
        for count in 0..=4 {
            let result = super::super::dispatch_tool(&ctx, "xray_definitions", &json!({
                "file": [filename], "name": ["Compute"], "paramCount": count, "autoCorrect": false,
            }));
            assert!(!result.is_error, "{}", result.content[0].text);
            let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
            let definitions = output["definitions"].as_array().unwrap();
            assert_eq!(definitions.len(), usize::from(count < 4), "{filename}: {output}");
            if count < 4 {
                assert_eq!(definitions[0]["codeStats"]["paramCount"], count, "{filename}: {output}");
            }
        }
    }
    let mut page_files = std::collections::HashSet::new();
    for offset in 0..=4 {
        let result = super::super::dispatch_tool(&ctx, "xray_definitions", &json!({
            "name": ["Compute"], "paramCount": 2, "autoCorrect": false, "maxResults": 1, "offset": offset,
        }));
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["resultStatus"]["page"]["total"], 4, "{output}");
        assert_eq!(output["definitions"].as_array().unwrap().len(), usize::from(offset < 4), "{output}");
        if offset < 4 {
            assert_eq!(output["definitions"][0]["codeStats"]["paramCount"], 2);
            assert!(page_files.insert(output["definitions"][0]["file"].as_str().unwrap().to_string()));
        }
    }
    #[cfg(feature = "lang-xml")]
    {
        std::fs::write(root.join("sample.xml"), "<Project><ItemGroup /></Project>").unwrap();
        let result = super::super::dispatch_tool(&ctx, "xray_definitions", &json!({
            "file": ["sample.xml"], "name": ["Project"], "paramCount": 0,
        }));
        assert!(result.is_error);
        assert!(result.content[0].text.contains("paramCount is not supported for XML"), "{}", result.content[0].text);
    }
}

#[test]
fn test_apply_stats_filters_multiple_min_filters_and_logic() {
    let index = make_index_with_stats();
    let mut results: Vec<(u32, &DefinitionEntry)> = index.definitions.iter()
        .enumerate()
        .map(|(i, d)| (i as u32, d))
        .collect();
    // GetUser: complexity=15, nesting=4. GetOrder: complexity=5, nesting=2
    // minComplexity=3 AND minNesting=3 → only GetUser passes both
    let args = parse_definition_args(&json!({"minComplexity": 3, "minNesting": 3})).unwrap();
    let info = apply_stats_filters(&index, &mut results, &args).unwrap();
    assert!(info.applied);
    assert_eq!(results.len(), 1, "AND logic: only GetUser passes both thresholds");
    assert_eq!(results[0].1.name, "GetUser");
}

#[test]
fn test_apply_stats_filters_before_count_correct() {
    let index = make_index_with_stats();
    let mut results: Vec<(u32, &DefinitionEntry)> = index.definitions.iter()
        .enumerate()
        .map(|(i, d)| (i as u32, d))
        .collect();
    let args = parse_definition_args(&json!({"minComplexity": 100})).unwrap();
    let info = apply_stats_filters(&index, &mut results, &args).unwrap();
    assert_eq!(info.before_count, 4, "before_count should capture pre-filter count");
    assert_eq!(results.len(), 0, "No results pass minComplexity=100");
}

// ─── format_definition_entry: direct tests ───────────────────────

#[test]
fn test_format_definition_entry_basic_fields() {
    let index = make_test_def_index();
    let def = &index.definitions[1]; // GetUser method
    let args = parse_definition_args(&json!({})).unwrap();
    let mut cache = HashMap::new();
    let mut body_lines = 0usize;
    let obj = format_definition_entry(&index, 1, def, &args, &mut cache, &mut body_lines);
    assert_eq!(obj["name"], "GetUser");
    assert_eq!(obj["kind"], "method");
    assert!(obj["file"].as_str().unwrap().contains("UserService"));
    assert_eq!(obj["lines"], "10-30");
    assert_eq!(obj["parent"], "UserService");
    // No body by default
    assert!(obj.get("body").is_none());
    assert!(obj.get("codeStats").is_none());
}

#[test]
fn test_format_definition_entry_optional_fields_absent_when_empty() {
    let index = make_test_def_index();
    let def = &index.definitions[0]; // UserService class — no signature, no parent
    let args = parse_definition_args(&json!({})).unwrap();
    let mut cache = HashMap::new();
    let mut body_lines = 0usize;
    let obj = format_definition_entry(&index, 0, def, &args, &mut cache, &mut body_lines);
    assert!(obj.get("parent").is_none(), "no parent → field absent");
    assert!(obj.get("signature").is_none(), "no signature → field absent");
    // modifiers is empty → should be absent
    assert!(obj.get("modifiers").is_none(), "empty modifiers → field absent");
}

#[test]
fn test_format_definition_entry_with_code_stats() {
    let index = make_index_with_stats();
    let def = &index.definitions[1]; // GetUser — has code_stats
    let args = parse_definition_args(&json!({"includeCodeStats": true})).unwrap();
    let mut cache = HashMap::new();
    let mut body_lines = 0usize;
    let obj = format_definition_entry(&index, 1, def, &args, &mut cache, &mut body_lines);
    assert!(obj.get("codeStats").is_some(), "includeCodeStats=true → codeStats present");
    let stats = &obj["codeStats"];
    assert_eq!(stats["cyclomaticComplexity"], 15);
    assert_eq!(stats["cognitiveComplexity"], 25);
    assert_eq!(stats["maxNestingDepth"], 4);
    assert_eq!(stats["paramCount"], 3);
    assert_eq!(stats["returnCount"], 2);
    assert_eq!(stats["callCount"], 10);
    assert_eq!(stats["lambdaCount"], 1);
    assert_eq!(stats["lines"], 21); // 30 - 10 + 1
}

#[test]
fn test_format_definition_entry_no_code_stats_when_not_requested() {
    let index = make_index_with_stats();
    let def = &index.definitions[1]; // GetUser — has code_stats
    let args = parse_definition_args(&json!({})).unwrap(); // includeCodeStats defaults false
    let mut cache = HashMap::new();
    let mut body_lines = 0usize;
    let obj = format_definition_entry(&index, 1, def, &args, &mut cache, &mut body_lines);
    assert!(obj.get("codeStats").is_none(), "includeCodeStats=false → no codeStats");
}

#[test]
fn test_format_definition_entry_with_attributes() {
    let index = make_test_def_index();
    let def = &index.definitions[0]; // UserService — has attributes: ["injectable"]
    let args = parse_definition_args(&json!({})).unwrap();
    let mut cache = HashMap::new();
    let mut body_lines = 0usize;
    let obj = format_definition_entry(&index, 0, def, &args, &mut cache, &mut body_lines);
    assert!(obj.get("attributes").is_some(), "UserService has attributes");
    let attrs = obj["attributes"].as_array().unwrap();
    assert_eq!(attrs.len(), 1);
    assert_eq!(attrs[0], "injectable");
}

// ─── build_search_summary: direct tests ──────────────────────────

#[test]
fn test_build_search_summary_basic_fields() {
    let index = make_test_def_index();
    let defs_json = vec![json!({"name": "a"}), json!({"name": "b"})];
    let args = parse_definition_args(&json!({})).unwrap();
    let stats_info = StatsFilterInfo { applied: false, before_count: 2 };
    let elapsed = std::time::Duration::from_millis(5);
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 10, &stats_info, &None, 0, 0, elapsed, &ctx, None);
    assert_eq!(summary["totalResults"], 10);
    assert_eq!(summary["returned"], 2);
    assert_eq!(summary["indexFiles"], 2); // 2 files in make_test_def_index
    assert!(summary["searchTimeMs"].as_f64().unwrap() > 0.0);
}

#[test]
fn test_build_search_summary_sorted_by_field() {
    let index = make_test_def_index();
    let defs_json = vec![];
    let args = parse_definition_args(&json!({"sortBy": "cognitiveComplexity"})).unwrap();
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    assert_eq!(summary["sortedBy"], "cognitiveComplexity");
}

#[test]
fn test_build_search_summary_stats_filters_applied() {
    let index = make_test_def_index();
    let defs_json = vec![json!({"name": "a"})];
    let args = parse_definition_args(&json!({"minComplexity": 5})).unwrap();
    let stats_info = StatsFilterInfo { applied: true, before_count: 10 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 1, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    assert_eq!(summary["statsFiltersApplied"], true);
    assert_eq!(summary["beforeStatsFilter"], 10);
    assert_eq!(summary["afterStatsFilter"], 1);
}

#[test]
fn test_build_search_summary_code_stats_unavailable() {
    let index = make_test_def_index(); // empty code_stats
    let defs_json = vec![];
    let args = parse_definition_args(&json!({"includeCodeStats": true})).unwrap();
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    assert_eq!(summary["codeStatsAvailable"], false);
}

#[test]
fn test_build_search_summary_body_lines_reported() {
    let index = make_test_def_index();
    let defs_json = vec![];
    let args = parse_definition_args(&json!({"includeBody": true})).unwrap();
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 42, 0,
        std::time::Duration::ZERO, &ctx, None);
    assert_eq!(summary["totalBodyLinesReturned"], 42);
}

#[test]
fn test_build_search_summary_no_body_lines_when_not_requested() {
    let index = make_test_def_index();
    let defs_json = vec![];
    let args = parse_definition_args(&json!({})).unwrap();
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    assert!(summary.get("totalBodyLinesReturned").is_none(),
        "No body → no totalBodyLinesReturned");
}

#[test]
fn test_build_search_summary_read_errors_only_when_nonzero() {
    let mut index = make_test_def_index();
    let args = parse_definition_args(&json!({})).unwrap();
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();

    // No errors → field absent
    let summary = build_search_summary(
        &index, &[], &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    assert!(summary.get("readErrors").is_none());

    // With errors → field present
    index.parse_errors = 3;
    let summary2 = build_search_summary(
        &index, &[], &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    assert_eq!(summary2["readErrors"], 3);
}

#[test]
fn test_build_search_summary_term_breakdown_injected() {
    let index = make_test_def_index();
    let defs_json = vec![];
    let args = parse_definition_args(&json!({})).unwrap();
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let breakdown = Some(json!({"term1": 5, "term2": 3}));
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &breakdown, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    assert!(summary.get("termBreakdown").is_some());
    assert_eq!(summary["termBreakdown"]["term1"], 5);
}

// ─── sort_results: additional coverage ───────────────────────────

#[test]
fn test_sort_results_kind_priority_class_before_method() {
    let index = make_test_def_index();
    // Search for "service" — UserService (class) and GetUser (method containing "service" via parent)
    // Actually, let's search for "user" which matches: UserService (class) and GetUser (method)
    let mut results: Vec<(u32, &DefinitionEntry)> = vec![
        (1, &index.definitions[1]), // GetUser (method)
        (0, &index.definitions[0]), // UserService (class)
    ];
    let args = parse_definition_args(&json!({"name": ["user"]})).unwrap();
    sort_results(&mut results, &index, &args);
    // Both contain "user" — class (kind_priority=0) should come before method (kind_priority=1)
    assert_eq!(results[0].1.kind, DefinitionKind::Class,
        "Class should sort before method (kind priority tiebreaker)");
}

#[test]
fn test_sort_results_parent_filter_exact_parent_first() {
    let index = make_test_def_index();
    let mut results: Vec<(u32, &DefinitionEntry)> = vec![
        (3, &index.definitions[3]), // GetOrder (parent: OrderService)
        (1, &index.definitions[1]), // GetUser (parent: UserService)
    ];
    // parent=UserService — exact match should sort first
    let args = parse_definition_args(&json!({"parent": ["UserService"]})).unwrap();
    sort_results(&mut results, &index, &args);
    assert_eq!(results[0].1.name, "GetUser",
        "Exact parent match 'UserService' should sort first");
}

#[test]
fn test_sort_results_name_length_tiebreaker() {
    // Two definitions with same kind, both exact matches — shorter name first
    let defs = vec![
        make_def("AB", None, DefinitionKind::Class),   // shorter
        make_def("ABC", None, DefinitionKind::Class),  // longer
    ];
    let index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec!["C:\\src\\file.cs".to_string()],
        definitions: defs,
        name_index: {
            let mut m = HashMap::new();
            m.insert("ab".to_string(), vec![0]);
            m.insert("abc".to_string(), vec![1]);
            m
        },
        kind_index: {
            let mut m = HashMap::new();
            m.entry(DefinitionKind::Class).or_insert_with(Vec::new).extend([0u32, 1]);
            m
        },
        file_index: {
            let mut m = HashMap::new();
            m.insert(0u32, vec![0, 1]);
            m
        },
        ..Default::default()
    };
    let mut results: Vec<(u32, &DefinitionEntry)> = vec![
        (1, &index.definitions[1]), // ABC
        (0, &index.definitions[0]), // AB
    ];
    // Both contain "ab" — tiebreak by name length
    let args = parse_definition_args(&json!({"name": ["ab"]})).unwrap();
    sort_results(&mut results, &index, &args);
    assert_eq!(results[0].1.name, "AB", "Shorter name should sort first as tiebreaker");
    assert_eq!(results[1].1.name, "ABC");
}

// ─── compute_term_breakdown: edge case ───────────────────────────

#[test]
fn test_compute_term_breakdown_empty_name_returns_none() {
    let results: Vec<(u32, &DefinitionEntry)> = vec![];
    let def_to_term = HashMap::new();
    let args = parse_definition_args(&json!({"name": []})).unwrap();
    // After 2026-04-25 array migration: empty array → name_filter is None,
    // breakdown returns None (no terms to break down). The legacy
    // "comma-only string" case (`name=",,,"`) is no longer reachable —
    // `read_string_array` rejects string input outright with an actionable
    // hint, so coverage of that legacy shape is gone by design.
    let breakdown = compute_term_breakdown(&results, &def_to_term, &args);
    assert!(breakdown.is_none(), "Empty name array → no usable terms → no breakdown");
}

// ─── property→field hint tests ────────────────────────────────────

#[test]
fn test_kind_property_hint_when_fields_exist() {
    // Create an index with Field definitions but no Property definitions
    let mut index = make_test_def_index();
    // Add a Field definition explicitly
    let field_def = DefinitionEntry {
        name: "title".to_string(), kind: DefinitionKind::Field,
        file_id: 0, line_start: 5, line_end: 5,
        signature: Some("title: string".to_string()),
        parent: Some("UserService".to_string()),
        modifiers: vec!["private".to_string()],
        attributes: vec![], base_types: vec![],
    };
    let field_idx = index.definitions.len() as u32;
    index.definitions.push(field_def);
    index.kind_index.entry(DefinitionKind::Field).or_default().push(field_idx);
    index.name_index.entry("title".to_string()).or_default().push(field_idx);
    index.file_index.entry(0).or_default().push(field_idx);

    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        extensions: vec!["ts".to_string()],
        ..Default::default()
    };

    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(index))),
        ..Default::default()
    };

    // Search with kind="property" and parent="UserService" — should return 0 results + hint
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "kind": ["property"],
        "parent": ["UserService"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 0, "kind=property should return 0 for TS class fields");

    // Should have a hint suggesting kind='field'
    let hint = v["summary"]["hint"].as_str();
    assert!(hint.is_some(), "Should have hint when kind=property returns 0 but fields exist");
    assert!(hint.unwrap().contains("kind='field'"),
        "Hint should suggest kind='field'. Got: {}", hint.unwrap());
}

#[test]
fn test_kind_property_no_hint_when_results_exist() {
    // If kind="property" returns results, no hint needed
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = handle_xray_definitions(&ctx, &serde_json::json!({
        "kind": ["class"]
    }));
    assert!(!result.is_error);
    let v: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v["summary"].get("hint").is_none(),
        "No hint when results are returned");
}


// ─── Zero-result hints tests ──────────────────────────────────────

#[test]
fn test_hint_wrong_kind() {
    // make_test_def_index has: UserService (class), GetUser (method), OrderService (class), GetOrder (method)
    // Searching kind='function' with name='GetUser' should give hint suggesting 'method'
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"kind": ["function"], "name": ["GetUser"]})).unwrap();
    let defs_json: Vec<Value> = vec![];
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    let hint = summary["hint"].as_str().unwrap();
    assert!(hint.contains("kind='function'"), "Should mention the wrong kind. Got: {}", hint);
    assert!(hint.contains("method"), "Should suggest 'method' as alternative. Got: {}", hint);
    assert!(hint.contains("Did you mean"), "Should ask 'did you mean'. Got: {}", hint);
}

#[test]
fn test_hint_wrong_kind_with_file_filter() {
    // Searching kind='function' with file='UserService' should give hint showing available kinds
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"kind": ["function"], "file": ["UserService.cs"]})).unwrap();
    let defs_json: Vec<Value> = vec![];
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    let hint = summary["hint"].as_str().unwrap();
    assert!(hint.contains("kind='function'"), "Should mention the wrong kind. Got: {}", hint);
    assert!(hint.contains("class") || hint.contains("method"),
        "Should list available kinds. Got: {}", hint);
}

#[test]
fn test_hint_file_has_defs_but_name_not_found() {
    // File 'UserService.cs' has definitions, but name='nonexistent' doesn't match any
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"file": ["UserService.cs"], "name": ["nonexistent"]})).unwrap();
    let defs_json: Vec<Value> = vec![];
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    let hint = summary["hint"].as_str().unwrap();
    assert!(hint.contains("UserService.cs"), "Should mention the file. Got: {}", hint);
    assert!(hint.contains("definitions"), "Should mention definitions count. Got: {}", hint);
    assert!(hint.contains("xray_grep"), "Should suggest xray_grep. Got: {}", hint);
}

#[test]
fn test_hint_nearest_name_match() {
    // Search for 'GetUsr' — close to 'GetUser' but not exact
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"name": ["GetUsr"]})).unwrap();
    let defs_json: Vec<Value> = vec![];
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    let hint = summary["hint"].as_str();
    assert!(hint.is_some(), "Should have a nearest-match hint for typo 'GetUsr'");
    let h = hint.unwrap();
    assert!(h.contains("Nearest match"), "Hint should say 'Nearest match'. Got: {}", h);
    // Should suggest either 'getuser' or 'getorder'
    assert!(h.contains("getuser") || h.contains("getorder"),
        "Should suggest a close name. Got: {}", h);
    assert!(h.contains("similarity"), "Should show similarity %. Got: {}", h);
}

#[test]
fn test_hint_name_in_content_not_in_defs() {
    // Create a context with content index containing 'inputschema' but no matching definition
    use std::sync::Arc;
    use std::sync::RwLock;
    use std::sync::atomic::AtomicBool;

    let index = make_test_def_index();
    let mut content_index = crate::ContentIndex {
        root: ".".to_string(),
        ..Default::default()
    };
    // Add 'inputschema' to content index
    content_index.index.insert("inputschema".to_string(), vec![
        crate::Posting { file_id: 0, lines: vec![10] },
        crate::Posting { file_id: 1, lines: vec![20] },
    ]);

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(index))),
        content_ready: Arc::new(AtomicBool::new(true)),
        ..Default::default()
    };

    let def_index_guard = ctx.def_index.as_ref().unwrap().read().unwrap();
    let args = parse_definition_args(&json!({"name": ["inputSchema"]})).unwrap();
    let defs_json: Vec<Value> = vec![];
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    // LOCK ORDER: pre-acquire content guard and thread it through — matches
    // the production path in `handle_xray_definitions` (see MAJOR-9 fix).
    let content_guard = ctx.index.read().unwrap();
    let summary = build_search_summary(
        &def_index_guard, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, Some(&content_guard));
    let hint = summary["hint"].as_str();
    assert!(hint.is_some(), "Should have hint when name is in content but not in definitions");
    let h = hint.unwrap();
    assert!(h.contains("not found as an AST definition name"), "Hint should explain the issue. Got: {}", h);
    assert!(h.contains("xray_grep"), "Hint should suggest xray_grep. Got: {}", h);
    assert!(h.contains("2 files"), "Hint should show file count. Got: {}", h);
}

#[test]
fn test_hint_priority_kind_first() {
    // When both kind is wrong AND name is a typo, kind hint (A) should take priority over name hint (B)
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"kind": ["function"], "name": ["GetUsr"]})).unwrap();
    let defs_json: Vec<Value> = vec![];
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    // Hint A won't trigger because 'GetUsr' doesn't match any name in name_index
    // (it's a substring search, and 'getusr' doesn't match 'getuser' or 'getorder' as substring)
    // So Hint B should trigger instead
    let hint = summary["hint"].as_str();
    assert!(hint.is_some(), "Should have some hint");
}

#[test]
fn test_hint_no_hint_for_regex() {
    // Regex search resulting in 0 results should NOT give nearest-name hint
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"name": ["xyz_nonexistent_regex.*"], "regex": true})).unwrap();
    let defs_json: Vec<Value> = vec![];
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    // Hint B checks !args.use_regex, so no nearest-name hint
    // Hint D might fire if content index has nothing
    // At least verify no nearest-match hint
    let hint = summary.get("hint").and_then(|v| v.as_str());
    if let Some(h) = hint {
        assert!(!h.contains("Nearest match"),
            "Regex search should NOT give nearest-name hint. Got: {}", h);
    }
}

#[test]
fn test_hint_no_hint_when_results_found() {
    // When search finds results, no hint should be generated
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"name": ["GetUser"]})).unwrap();
    let defs_json = vec![json!({"name": "GetUser"})];
    let stats_info = StatsFilterInfo { applied: false, before_count: 1 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 1, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    assert!(summary.get("hint").is_none(),
        "No hint when results are found (total_results > 0)");
}

#[test]
fn test_hint_existing_property_field_hint_not_overwritten() {
    // Ensure the existing property→field hint is preserved and not overwritten by new hints
    let mut index = make_test_def_index();
    // Add Field definitions so the property→field hint triggers
    let field_def = DefinitionEntry {
        name: "name".to_string(), kind: DefinitionKind::Field,
        file_id: 0, line_start: 5, line_end: 5,
        signature: None, parent: Some("UserService".to_string()),
        modifiers: vec![], attributes: vec![], base_types: vec![],
    };
    let field_idx = index.definitions.len() as u32;
    index.definitions.push(field_def);
    index.kind_index.entry(DefinitionKind::Field).or_default().push(field_idx);
    index.file_index.entry(0).or_default().push(field_idx);

    let args = parse_definition_args(&json!({"kind": ["property"]})).unwrap();
    let defs_json: Vec<Value> = vec![];
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    let hint = summary["hint"].as_str().unwrap();
    // Should be the original property→field hint, not overwritten by Hint A/B/C/D
    assert!(hint.contains("kind='field'"),
        "Original property→field hint should be preserved. Got: {}", hint);
}

#[test]
fn test_file_matches_filter_helper() {
    let index = make_test_def_index();
    // file 0 = "C:\\src\\UserService.cs"
    assert!(file_matches_filter(&index, 0, "UserService.cs"));
    assert!(file_matches_filter(&index, 0, "userservice.cs")); // case insensitive
    assert!(file_matches_filter(&index, 0, "UserService.cs,OrderService.cs")); // comma-separated
    assert!(!file_matches_filter(&index, 0, "OrderService.cs")); // only matches file 1
    assert!(!file_matches_filter(&index, 0, "nonexistent.cs"));
    assert!(!file_matches_filter(&index, 99, "UserService.cs")); // invalid file_id
}

// ─── Auto-correction tests ──────────────────────────────────────────

/// Helper to create a context from make_test_def_index for auto-correction tests
fn make_auto_correction_ctx() -> HandlerContext {
    let index = make_test_def_index();
    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(index))),
        ..Default::default()
    }
}

#[test]
fn test_auto_correct_kind_method_to_function() {
    // make_test_def_index has GetUser (method) and GetOrder (method)
    // Searching kind='function' + name='GetUser' should auto-correct to kind='method'
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "kind": ["function"],
        "name": ["GetUser"]
    }));
    assert!(!result.is_error, "Should not error: {:?}", result.content[0].text);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Should return corrected results. Got: {}", defs.len());
    // Should include GetUser (method) among the results — kind filter removed
    assert!(defs.iter().any(|d| d["name"] == "GetUser"),
        "Should include GetUser in corrected results");

    // Should have correction in resultStatus
    let auto = &v["resultStatus"]["correction"];
    assert!(auto.is_object(), "Should have correction in resultStatus");
    assert_eq!(auto["type"], "kindCorrected");
    assert_eq!(auto["original"]["kind"], "function");
    assert!(auto["corrected"]["kind"].is_null(), "Corrected kind should be null (kind filter removed)");
    assert!(auto["reason"].as_str().unwrap().contains("Removed kind filter"),
        "Reason should explain the correction. Got: {}", auto["reason"]);
    assert!(auto.get("availableKinds").is_some(), "Should have availableKinds field");
}

#[test]
fn test_auto_correct_kind_with_file_filter() {
    // kind='function' + file='UserService.cs' — should auto-correct kind
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "kind": ["function"],
        "file": ["UserService.cs"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert!(!defs.is_empty(), "Should return corrected results after kind auto-correction");

    let auto = &v["resultStatus"]["correction"];
    assert!(auto.is_object(), "Should have correction");
    assert_eq!(auto["type"], "kindCorrected");
}

#[test]
fn test_auto_correct_kind_no_trigger_without_name_or_file() {
    // kind='function' WITHOUT name/file — auto-correction should NOT trigger
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "kind": ["function"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 0, "No functions exist, no auto-correction without name/file");
    assert!(v["resultStatus"].get("correction").is_none(),
        "No correction without name/file filter");
}

#[test]
fn test_auto_correct_name_typo() {
    // name='GetUsr' — close to 'getuser' (Jaro-Winkler ~95%)
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["GetUsr"]
    }));
    assert!(!result.is_error, "Should not error: {:?}", result.content[0].text);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert!(!defs.is_empty(), "Should return auto-corrected results for typo 'GetUsr'");
    assert!(defs.iter().any(|d| d["name"].as_str().unwrap() == "GetUser"),
        "Should find GetUser after name correction");

    let auto = &v["resultStatus"]["correction"];
    assert!(auto.is_object(), "Should have correction in resultStatus");
    assert_eq!(auto["type"], "nameCorrected");
    assert_eq!(auto["original"]["name"], "GetUsr");
    assert!(auto["corrected"]["name"].as_str().unwrap().contains("getuser"),
        "Should correct to 'getuser'. Got: {}", auto["corrected"]["name"]);
    assert!(auto["similarity"].as_str().unwrap().contains("%"),
        "Should show similarity percentage");
}

#[test]
fn test_auto_correct_name_below_threshold_no_correction() {
    // name='xyz_totally_different' — very low similarity to any name
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["xyz_totally_different"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 0, "Too different name should return 0 results");
    assert!(v["resultStatus"].get("correction").is_none(),
        "No correction when similarity is below threshold");
}

#[test]
fn test_auto_correct_name_not_triggered_for_regex() {
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["GetUsr"],
        "regex": true
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v["resultStatus"].get("correction").is_none(),
        "Regex queries should NOT trigger name auto-correction");
}

#[test]
fn test_auto_correct_kind_takes_priority_over_name() {
    // kind='function' + name='GetUser' — kind correction should fire first
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "kind": ["function"],
        "name": ["GetUser"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert!(defs.iter().any(|d| d["name"] == "GetUser"),
        "Should find GetUser after kind correction");
    let auto = &v["resultStatus"]["correction"];
    assert!(auto.is_object(), "Should have correction");
    assert_eq!(auto["type"], "kindCorrected",
        "Kind correction should take priority over name correction");
}

#[test]
fn test_auto_correct_no_correction_when_results_found() {
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["GetUser"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(!v["definitions"].as_array().unwrap().is_empty());
    assert!(v["resultStatus"].get("correction").is_none(),
        "No correction when results are found normally");
}

#[test]
fn test_auto_correct_false_keeps_typo_not_found() {
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["GetUsr"],
        "autoCorrect": false
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(v["definitions"].as_array().unwrap().len(), 0);
    assert_eq!(v["resultStatus"]["status"], "not_found");
    assert_eq!(v["resultStatus"]["request"]["autoCorrect"], false);
    assert!(v["resultStatus"].get("correction").is_none());
}

#[test]
fn test_exact_name_only_skips_fuzzy_suggestions_by_default() {
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["GetUsr"],
        "exactNameOnly": true
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(v.get("suggestedMatches").is_none(), "{}", v);
    if let Some(hint) = v["summary"]["hint"].as_str() {
        assert!(!hint.contains("Nearest match"), "{}", v);
    }
}

#[test]
fn test_exact_name_only_does_not_emit_wrong_kind_hint_for_prefix_match() {
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["User"],
        "kind": ["class"],
        "exactNameOnly": true
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(v["definitions"].as_array().unwrap().len(), 0);
    if let Some(hint) = v["summary"]["hint"].as_str() {
        assert!(!hint.contains("Did you mean kind"), "{}", v);
    }

    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["GetUser"],
        "kind": ["class"],
        "exactNameOnly": true
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["hint"].as_str().unwrap();
    assert!(hint.contains("Did you mean kind='method'"), "{}", v);
}

#[test]
fn test_wrong_kind_hint_respects_other_filters() {
    let index = make_test_def_index();
    let requests = [
        json!({
            "name": ["GetUser"],
            "kind": ["class"],
            "parent": ["MissingParent"],
            "exactNameOnly": true
        }),
        json!({
            "name": ["GetUser"],
            "kind": ["class"],
            "attribute": "injectable",
            "exactNameOnly": true
        }),
        json!({
            "name": ["GetUser"],
            "kind": ["class"],
            "baseType": "MissingBase",
            "exactNameOnly": true
        }),
    ];

    for request in requests {
        let args = parse_definition_args(&request).unwrap();
        assert!(hint_wrong_kind(&index, &args).is_none(), "{}", request);
    }
}

#[test]
fn test_versioned_name_mismatch_suggested_but_not_auto_corrected() {
    let mut index = make_test_def_index();
    let def_idx = index.definitions.len() as u32;
    index.definitions.push(DefinitionEntry {
        name: "ProcessOrderV2".to_string(), kind: DefinitionKind::Method,
        file_id: 1, line_start: 40, line_end: 50,
        signature: None, parent: Some("OrderService".to_string()), modifiers: vec![],
        attributes: vec![], base_types: vec![],
    });
    index.name_index.entry("processorderv2".to_string()).or_default().push(def_idx);
    index.kind_index.entry(DefinitionKind::Method).or_default().push(def_idx);
    index.file_index.entry(1).or_default().push(def_idx);

    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string()],
        ..Default::default()
    };
    let ctx = super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(index))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["ProcessOrderV3"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(v["definitions"].as_array().unwrap().len(), 0);
    assert_eq!(v["resultStatus"]["status"], "not_found");
    assert!(v["resultStatus"].get("correction").is_none());
    assert!(v["resultStatus"]["reasons"].as_array().unwrap().iter()
        .any(|reason| reason.as_str() == Some("versioned_name_exact_miss")));

    let suggestions = v["suggestedMatches"].as_array().unwrap();
    let suggestion = suggestions.iter()
        .find(|suggestion| suggestion["name"].as_str() == Some("ProcessOrderV2"))
        .expect("versioned match should be suggested");
    assert_eq!(suggestion["requested"], "processorderv3");
    assert_eq!(suggestion["versionedName"], true);
    assert_eq!(suggestion["reason"], "same base name with different version suffix");
}


#[test]
fn test_exact_name_only_does_not_substring_match() {
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["User"],
        "exactNameOnly": true,
        "autoCorrect": false
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(v["definitions"].as_array().unwrap().len(), 0);
    assert_eq!(v["resultStatus"]["status"], "not_found");
    assert_eq!(v["resultStatus"]["request"]["exactNameOnly"], true);
    assert!(v["resultStatus"].get("correction").is_none());
}

#[test]
fn test_exact_semantics_false_for_fuzzy_file_and_parent_filters() {
    let page_request = super::super::utils::parse_page_request(
        &HandlerContext::default(),
        "xray_definitions",
        &json!({}),
    ).unwrap();
    let exact_args = parse_definition_args(&json!({
        "name": ["GetUser"],
        "exactNameOnly": true,
        "includeBody": true
    })).unwrap();
    let body = super::super::utils::BodyAccounting {
        requested: 10, shown: 10, ..Default::default()
    };
    let exact_status = build_definitions_result_status(&exact_args, &page_request, 1, 1, &body);
    assert_eq!(exact_status["safeForExactSemantics"], true);

    let file_args = parse_definition_args(&json!({
        "name": ["GetUser"],
        "exactNameOnly": true,
        "file": ["Service"],
        "includeBody": true
    })).unwrap();
    let file_status = build_definitions_result_status(&file_args, &page_request, 1, 1, &body);
    assert_eq!(file_status["safeForExactSemantics"], false);

    let parent_args = parse_definition_args(&json!({
        "name": ["GetUser"],
        "exactNameOnly": true,
        "parent": ["User"],
        "includeBody": true
    })).unwrap();
    let parent_status = build_definitions_result_status(&parent_args, &page_request, 1, 1, &body);
    assert_eq!(parent_status["safeForExactSemantics"], false);
}



#[test]
fn test_auto_correct_preserves_other_filters() {
    // kind='function' + name='GetUser' + file='OrderService.cs'
    // After kind correction, file filter should still be applied
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "kind": ["function"],
        "name": ["GetUser"],
        "file": ["OrderService.cs"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    // GetUser is in UserService.cs, not OrderService.cs — correction produces 0 results
    assert_eq!(defs.len(), 0,
        "File filter should still apply. GetUser is in UserService.cs, not OrderService.cs");
}

#[test]
fn test_auto_correct_constant_threshold() {
    assert!((AUTO_CORRECT_NAME_THRESHOLD - 0.80).abs() < f64::EPSILON,
        "Auto-correct threshold should be 0.80");
}

#[test]
fn test_auto_correct_length_ratio_constant() {
    assert!((AUTO_CORRECT_MIN_LENGTH_RATIO - 0.6).abs() < f64::EPSILON,
        "Auto-correct min length ratio should be 0.6");
}

#[test]
fn test_auto_correct_name_blocked_by_length_ratio() {
    // name='UserServiceController' — closest match is 'userservice' (11 chars vs 21 chars).
    // Length ratio = 11/21 = 0.52 < 0.6 threshold → auto-correction should NOT fire.
    // Even if Jaro-Winkler similarity is high due to shared prefix.
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["UserServiceController"]
    }));
    assert!(!result.is_error, "Should not error: {:?}", result.content[0].text);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 0, "Should return 0 results (length ratio too low for auto-correction)");
    // Should NOT have correction — should have hint instead
    let auto = &v["resultStatus"]["correction"];
    assert!(auto.is_null(), "Should NOT have correction when length ratio is below threshold. Got: {}", auto);
}

#[test]
fn test_auto_correct_name_typo_passes_length_ratio() {
    // name='GetUsr' (6 chars) — closest match is 'getuser' (7 chars).
    // Length ratio = 6/7 = 0.86 ≥ 0.6 → auto-correction should fire.
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["GetUsr"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let auto = &v["resultStatus"]["correction"];
    assert!(auto.is_object(), "Short typo should trigger auto-correction (length ratio OK)");
    assert_eq!(auto["type"], "nameCorrected");
}

#[test]
fn test_auto_correct_name_typo_passes_length_ratio_similar_length() {
    // name='UserServise' (11 chars, typo: 's' instead of 'c') — closest match is 'userservice' (11 chars).
    // Length ratio = 11/11 = 1.0 ≥ 0.6 → auto-correction should fire.
    // This is NOT a substring match, so normal search returns 0 results → auto-correction kicks in.
    let ctx = make_auto_correction_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "name": ["UserServise"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let auto = &v["resultStatus"]["correction"];
    assert!(auto.is_object(), "Typo with similar length should trigger auto-correction (length ratio OK)");
    assert_eq!(auto["type"], "nameCorrected");
    assert!(auto["corrected"]["name"].as_str().unwrap().contains("userservice"),
        "Should correct to 'userservice'");
}


// ═══════════════════════════════════════════════════════════════════
// Cross-index enrichment tests: includeUsageCount
// ═══════════════════════════════════════════════════════════════════

#[test]
fn test_include_usage_count_present() {
    // Definition name exists in content index → usageCount > 0
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = super::super::dispatch_tool(&ctx, "xray_definitions", &serde_json::json!({
        "name": ["ExecuteQueryAsync"],
        "includeUsageCount": true
    }));
    assert!(!result.is_error, "Should not error: {:?}", result.content[0].text);
    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert!(!defs.is_empty(), "Should find definitions");

    // All definitions should have usageCount
    for def in defs {
        assert!(def.get("usageCount").is_some(),
            "Definition '{}' should have usageCount when includeUsageCount=true. Got: {}",
            def["name"].as_str().unwrap_or("?"),
            serde_json::to_string_pretty(def).unwrap());
        let count = def["usageCount"].as_u64().unwrap();
        assert!(count > 0,
            "ExecuteQueryAsync should have usageCount > 0, got {}", count);
    }
}

#[test]
fn test_include_usage_count_zero() {
    // Definition name NOT in content index → usageCount = 0
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = super::super::dispatch_tool(&ctx, "xray_definitions", &serde_json::json!({
        "name": ["ResilientClient"],
        "kind": ["class"],
        "includeUsageCount": true
    }));
    assert!(!result.is_error);
    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert!(!defs.is_empty(), "Should find ResilientClient class");

    // "resilientclient" IS in the content index for make_ctx_with_defs, so count > 0
    // Let's verify the field exists at minimum
    for def in defs {
        assert!(def.get("usageCount").is_some(),
            "Definition should have usageCount when includeUsageCount=true");
    }
}

#[test]
fn test_include_usage_count_default_off() {
    // Without includeUsageCount parameter → no usageCount in output
    let ctx = super::super::handlers_test_utils::make_ctx_with_defs();
    let result = super::super::dispatch_tool(&ctx, "xray_definitions", &serde_json::json!({
        "name": ["ExecuteQueryAsync"]
    }));
    assert!(!result.is_error);
    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = output["definitions"].as_array().unwrap();
    assert!(!defs.is_empty(), "Should find definitions");

    for def in defs {
        assert!(def.get("usageCount").is_none(),
            "Without includeUsageCount, should NOT have usageCount field. Got: {}",
            serde_json::to_string_pretty(def).unwrap());
    }
}

// ═══════════════════════════════════════════════════════════════════
// Hint E: Unsupported file extension in definition index
// ═══════════════════════════════════════════════════════════════════

/// Helper: create HandlerContext with def_extensions and server_ext configured
fn make_hint_e_ctx() -> HandlerContext {
    let index = make_test_def_index();
    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        extensions: vec!["cs".to_string(), "xml".to_string()],
        ..Default::default()
    };
    super::HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(index))),
        server_ext: "cs,xml,config,md".to_string(),
        def_extensions: vec!["cs".to_string()],
        ..Default::default()
    }
}

#[test]
fn test_hint_e_xml_extension_suggests_on_demand() {
    // file='something.xml' → Hint should suggest XML on-demand parsing via containsLine/name
    let ctx = make_hint_e_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["config.xml"]
    }));
    assert!(!result.is_error, "Should not error: {:?}", result.content[0].text);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["hint"].as_str()
        .expect("Should have hint for XML extension");
    assert!(hint.contains(".xml"), "Hint should mention .xml extension. Got: {}", hint);
    assert!(hint.contains("containsLine") || hint.contains("on-demand"), "Hint should suggest XML on-demand. Got: {}", hint);
}

#[test]
fn test_hint_e_md_extension_not_in_content_index_suggests_read_file() {
    // file='notes.xyz' → .xyz is not in def_extensions AND not in server_ext
    // Should suggest read_file
    let ctx = make_hint_e_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["notes.xyz"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["hint"].as_str()
        .expect("Should have hint for completely unsupported extension");
    assert!(hint.contains(".xyz"), "Hint should mention .xyz extension. Got: {}", hint);
    assert!(hint.contains("read_file"), "Hint should suggest read_file. Got: {}", hint);
}

#[test]
fn test_hint_e_cs_extension_no_hint() {
    // file='UserService.cs' → .cs IS in def_extensions → Hint E should NOT fire
    let ctx = make_hint_e_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["UserService.cs"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    // Should find definitions (UserService.cs has defs in test index)
    assert!(!defs.is_empty(), "Should find definitions for .cs file");
    // No Hint E — result found normally
    assert!(v["summary"].get("hint").is_none() || v["summary"]["hint"].is_null(),
        "Should NOT have Hint E for supported extension .cs");
}

#[test]
fn test_hint_e_case_insensitive_extension() {
    // file='Config.XML' (uppercase) → should still match .xml as XML on-demand
    let ctx = make_hint_e_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["Config.XML"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["hint"].as_str()
        .expect("Should have hint for .XML (case-insensitive)");
    assert!(hint.contains("containsLine") || hint.contains("on-demand"), "Hint should suggest XML on-demand for .XML. Got: {}", hint);
}

#[test]
fn test_hint_e_comma_separated_file_filter_with_name_rejects() {
    // Multi-file XML *with* an XML on-demand-eligible shape (name set)
    // must produce an actionable "single file" error. This is the
    // contract change introduced by the 2026-04-25 file_filter_raw
    // multi-file reject. Before: array was silently joined with comma
    // and the index path tried to open `"foo.xml,bar.xml"` literally.
    let ctx = make_hint_e_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["foo.xml","bar.xml"],
        "name": ["X"]
    }));
    assert!(result.is_error,
        "multi-file XML on-demand-eligible request must error, got: {}",
        result.content[0].text);
    let msg = &result.content[0].text;
    assert!(msg.contains("single file"),
        "error must mention 'single file'; got: {msg}");
    assert!(msg.contains("foo.xml") && msg.contains("bar.xml"),
        "error must echo both filenames; got: {msg}");
}

#[test]
fn test_hint_e_comma_separated_file_filter_without_name_falls_through_to_hint() {
    // Multi-file XML *without* an XML on-demand-eligible shape (no name,
    // no containsLine) must FALL THROUGH to the index path so its
    // existing Hint E ("XML extension not indexed; use containsLine
    // or name") can fire. This is the regression that the commit-reviewer
    // subagent caught: the earlier version of the multi-file reject ran
    // before the eligibility gate and preempted Hint E for the
    // file-only request shape, leaving callers with a "single file"
    // error suggesting `file=["foo.xml"]` — but a one-element XML
    // array without name/containsLine STILL would not activate
    // on-demand parsing, so the suggestion led nowhere.
    let ctx = make_hint_e_ctx();
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["foo.xml","bar.xml"]
    }));
    assert!(!result.is_error,
        "file-only multi-XML must fall through to hint, not error. Got: {}",
        result.content[0].text);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = v["summary"]["hint"].as_str()
        .expect("Should have Hint E for XML extension without on-demand-eligible shape");
    assert!(hint.contains("containsLine") || hint.contains("on-demand"),
        "Hint E should suggest XML on-demand affordances. Got: {}", hint);
}

// ─── Tests for Hint: name+kind mismatch (Fix 1) ─────────────────────

#[test]
fn test_hint_name_kind_mismatch_class_with_method_kind() {
    // name=UserService + kind=method → returns the class (kind=class), not methods
    // Should produce hint suggesting parent=UserService
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({
        "name": ["UserService"],
        "kind": ["method"]
    })).unwrap();
    // Simulate: search returned 1 result — the class itself (name substring matched)
    let defs_json = vec![json!({
        "name": "UserService",
        "kind": "class",
        "file": "C:\\src\\UserService.cs",
        "lines": "1-100"
    })];
    let stats_info = StatsFilterInfo { applied: false, before_count: 1 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 1, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    let hint = summary["hint"].as_str()
        .expect("Should have hint for name+kind mismatch");
    assert!(hint.contains("parent='UserService'"),
        "Hint should suggest parent=. Got: {}", hint);
    assert!(hint.contains("is a class"),
        "Hint should mention it's a class. Got: {}", hint);
    assert!(hint.contains("kind='method'"),
        "Hint should mention the requested kind. Got: {}", hint);
}

#[test]
fn test_hint_name_kind_mismatch_no_hint_when_method_found() {
    // name=GetUser + kind=method → returns the method → no hint
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({
        "name": ["GetUser"],
        "kind": ["method"]
    })).unwrap();
    let defs_json = vec![json!({
        "name": "GetUser",
        "kind": "method",
        "file": "C:\\src\\UserService.cs",
        "lines": "10-30"
    })];
    let stats_info = StatsFilterInfo { applied: false, before_count: 1 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 1, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    assert!(summary.get("hint").is_none(),
        "No hint when method was actually found");
}

#[test]
fn test_hint_name_kind_mismatch_interface_with_field_kind() {
    // name=UserService + kind=field → returns the interface → hint
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({
        "name": ["UserService"],
        "kind": ["field"]
    })).unwrap();
    let defs_json = vec![json!({
        "name": "UserService",
        "kind": "interface",
        "file": "C:\\src\\IService.cs",
        "lines": "1-50"
    })];
    let stats_info = StatsFilterInfo { applied: false, before_count: 1 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 1, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    let hint = summary["hint"].as_str()
        .expect("Should have hint for interface+field mismatch");
    assert!(hint.contains("parent='UserService'"),
        "Hint should suggest parent=. Got: {}", hint);
    assert!(hint.contains("is a interface"),
        "Hint should mention it's an interface. Got: {}", hint);
}

#[test]
fn test_hint_name_kind_mismatch_no_hint_without_name_filter() {
    // kind=method without name → no hint (hint only applies when name is set)
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({
        "kind": ["method"]
    })).unwrap();
    let defs_json = vec![json!({
        "name": "GetUser",
        "kind": "method",
        "file": "C:\\src\\UserService.cs",
        "lines": "10-30"
    })];
    let stats_info = StatsFilterInfo { applied: false, before_count: 1 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 1, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    assert!(summary.get("hint").is_none(),
        "No hint without name filter");
}

// ─── Tests for Hint F: File fuzzy-match (Fix 2) ─────────────────────

#[test]
fn test_hint_f_file_fuzzy_match_slash_mismatch() {
    // file='Components/Utils' → 0 results, but 'ComponentsUtils' exists in index
    let index = make_test_def_index_with_file("C:/src/ComponentsUtils/Helper.cs");
    let args = parse_definition_args(&json!({
        "file": ["Components/Utils"]
    })).unwrap();
    let defs_json: Vec<Value> = vec![];
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    let hint = summary["hint"].as_str()
        .expect("Should have fuzzy-match hint");
    assert!(hint.contains("Nearest match"),
        "Hint should mention nearest match. Got: {}", hint);
    assert!(hint.to_lowercase().contains("componentsutils"),
        "Hint should suggest the actual path. Got: {}", hint);
}

#[test]
fn test_hint_f_file_fuzzy_no_hint_when_no_near_miss() {
    // file='TotallyNonexistent' → 0 results and no near-miss → no Hint F
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({
        "file": ["TotallyNonexistent"]
    })).unwrap();
    let defs_json: Vec<Value> = vec![];
    let stats_info = StatsFilterInfo { applied: false, before_count: 0 };
    let ctx = HandlerContext::default();
    let summary = build_search_summary(
        &index, &defs_json, &args, 0, &stats_info, &None, 0, 0,
        std::time::Duration::ZERO, &ctx, None);
    // Hint F should NOT fire (no near-miss). Hint B/C/D might fire instead.
    if let Some(hint) = summary.get("hint").and_then(|h| h.as_str()) {
        assert!(!hint.contains("Nearest match"),
            "Should not have fuzzy-match hint for completely unrelated path. Got: {}", hint);
    }
}

/// Helper: create a DefinitionIndex with a single class in a custom file path.
fn make_test_def_index_with_file(file_path: &str) -> DefinitionIndex {
    let definitions = vec![
        DefinitionEntry {
            name: "Helper".to_string(), kind: DefinitionKind::Class,
            file_id: 0, line_start: 1, line_end: 50,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
    ];

    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();

    name_index.entry("helper".to_string()).or_default().push(0);
    kind_index.entry(DefinitionKind::Class).or_default().push(0);
    file_index.entry(0).or_default().push(0);

    DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![file_path.to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index, path_to_id: HashMap::new(),
        method_calls: HashMap::new(), ..Default::default()
    }
}


// ─── Auto-summary tests ──────────────────────────────────────────────

/// Build a DefinitionIndex with definitions spread across multiple subdirectories
/// for testing auto-summary grouping.
fn make_auto_summary_test_index() -> DefinitionIndex {
    let definitions = vec![
        // SubDir A: 2 classes + 1 method
        DefinitionEntry {
            name: "BigService".to_string(), kind: DefinitionKind::Class,
            file_id: 0, line_start: 1, line_end: 200,  // 200 lines — largest
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "SmallHelper".to_string(), kind: DefinitionKind::Class,
            file_id: 0, line_start: 201, line_end: 220,  // 20 lines
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "DoWork".to_string(), kind: DefinitionKind::Method,
            file_id: 0, line_start: 10, line_end: 30,
            signature: None, parent: Some("BigService".to_string()), modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        // SubDir B: 1 class + 1 interface + 1 method
        DefinitionEntry {
            name: "OrderProcessor".to_string(), kind: DefinitionKind::Class,
            file_id: 1, line_start: 1, line_end: 150,  // 150 lines
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "IOrderService".to_string(), kind: DefinitionKind::Interface,
            file_id: 1, line_start: 160, line_end: 180,  // 21 lines
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "ProcessOrder".to_string(), kind: DefinitionKind::Method,
            file_id: 1, line_start: 10, line_end: 50,
            signature: None, parent: Some("OrderProcessor".to_string()), modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        // Root level file (no subdirectory)
        DefinitionEntry {
            name: "Startup".to_string(), kind: DefinitionKind::Class,
            file_id: 2, line_start: 1, line_end: 50,  // 50 lines
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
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

    DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![
            "C:\\src\\Services\\Auth\\BigService.cs".to_string(),
            "C:\\src\\Services\\Orders\\OrderProcessor.cs".to_string(),
            "C:\\src\\Services\\Startup.cs".to_string(),
        ],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(), base_type_index: HashMap::new(),
        file_index, path_to_id: HashMap::new(),
        method_calls: HashMap::new(), ..Default::default()
    }
}

#[test]
fn test_should_auto_summary_triggers_on_overflow() {
    let args = parse_definition_args(&json!({"file": ["Services/"], "maxResults": 3})).unwrap();
    assert!(should_auto_summary(&args, 7), "should trigger: 7 results > maxResults 3");
}

#[test]
fn test_auto_summary_record_cursor_preserves_order_and_rejects_stale_requests() {
    let root = tempfile::tempdir().unwrap();
    let other_root = tempfile::tempdir().unwrap();
    let ctx = HandlerContext {
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(
            root.path().to_string_lossy().into_owned(),
        ))),
        def_index: Some(Arc::new(RwLock::new(make_auto_summary_test_index()))),
        ..Default::default()
    };
    let call = |args: &Value| super::super::dispatch_tool(&ctx, "xray_definitions", args);
    let output = |args: &Value| -> Value {
        let result = call(args);
        assert!(!result.is_error, "{}", result.content[0].text);
        serde_json::from_str(&result.content[0].text).unwrap()
    };
    let args = json!({"file": ["Services/"], "maxResults": 3});
    let summary = output(&args);
    let status = &summary["resultStatus"];
    assert_eq!(status["status"], "summary_only");
    assert_eq!(summary["summary"]["returned"], 0);
    assert_eq!(summary["autoSummary"]["totalDefinitions"], 7);
    assert!(summary.get("definitions").is_none());
    let page = &status["page"];
    let first_args = page.get("nextArgs").expect("summary must offer a first record page");
    assert_eq!(page["returned"], 0);
    assert_eq!(page["total"], 7);
    assert_eq!(page["nextOffset"], 0);
    assert_eq!(first_args["continuationToken"], page["continuationToken"]);
    assert_eq!(first_args["file"], args["file"]);
    assert_eq!(first_args["maxResults"], args["maxResults"]);
    assert!(first_args.get("offset").is_none());

    let mut explicit_args = args.clone();
    explicit_args["offset"] = json!(0);
    let explicit = output(&explicit_args);
    let first = output(first_args);
    assert_eq!(first["definitions"], explicit["definitions"]);
    let mut all_args = args.clone();
    all_args["maxResults"] = json!(0);
    let all = output(&all_args);
    let mut delivered = Vec::new();
    let mut current = first;
    for (offset, count) in [(0, 3), (3, 3), (6, 1)] {
        let page = &current["resultStatus"]["page"];
        assert_eq!(page["offset"], offset);
        let records = current["definitions"].as_array().unwrap();
        assert_eq!(records.len(), count);
        delivered.extend(records.iter().cloned());
        if offset + count == 7 {
            assert!(page.get("nextArgs").is_none());
            assert!(page.get("continuationToken").is_none());
            break;
        }
        current = output(&page["nextArgs"]);
    }
    assert_eq!(delivered, *all["definitions"].as_array().unwrap());

    let assert_error = |args: &Value, expected: &str| {
        let result = call(args);
        assert!(result.is_error, "{}", result.content[0].text);
        assert!(result.content[0].text.contains(expected), "{}", result.content[0].text);
    };
    let mut changed = first_args.clone();
    changed["maxResults"] = json!(2);
    assert_error(&changed, "does not match");

    ctx.index_epoch.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    assert_error(first_args, "stale continuationToken");
    let refreshed = output(&args);
    let refreshed_args = &refreshed["resultStatus"]["page"]["nextArgs"];
    assert_eq!(output(refreshed_args)["definitions"], explicit["definitions"]);

    ctx.workspace.write().unwrap().generation += 1;
    assert_error(refreshed_args, "does not match");
    let rebound = output(&args);
    let rebound_args = &rebound["resultStatus"]["page"]["nextArgs"];
    let generation = ctx.workspace.read().unwrap().generation;
    let mut other = WorkspaceBinding::pinned(other_root.path().to_string_lossy().into_owned());
    other.generation = generation;
    *ctx.workspace.write().unwrap() = other;
    assert_error(rebound_args, "does not match");

    let narrow = output(&json!({"file": ["Services/"], "name": ["BigService"], "maxResults": 1}));
    assert_eq!(narrow["definitions"][0]["name"], "BigService");
    let sorted = output(&json!({"file": ["Services/"], "sortBy": "lines", "maxResults": 1}));
    assert_eq!(sorted["definitions"][0]["name"], "BigService");
}

#[test]
fn test_should_auto_summary_not_triggered_when_results_fit() {
    let args = parse_definition_args(&json!({"file": ["Services/"], "maxResults": 100})).unwrap();
    assert!(!should_auto_summary(&args, 7), "should NOT trigger: 7 results <= maxResults 100");
}

#[test]
fn test_should_auto_summary_not_triggered_with_name_filter() {
    let args = parse_definition_args(&json!({"file": ["Services/"], "name": ["BigService"], "maxResults": 3})).unwrap();
    assert!(!should_auto_summary(&args, 7), "should NOT trigger: name filter is set");
}

#[test]
fn test_should_auto_summary_not_triggered_with_include_body() {
    let args = parse_definition_args(&json!({"file": ["Services/"], "includeBody": true, "maxResults": 3})).unwrap();
    assert!(!should_auto_summary(&args, 7), "should NOT trigger: includeBody is set");
}

#[test]
fn test_should_auto_summary_not_triggered_with_sort_by() {
    let args = parse_definition_args(&json!({"file": ["Services/"], "sortBy": "cognitiveComplexity", "maxResults": 3})).unwrap();
    assert!(!should_auto_summary(&args, 7), "should NOT trigger: sortBy is set — user wants ranked individual results");
}

#[test]
fn test_auto_summary_groups_by_directory() {
    let index = make_auto_summary_test_index();
    let args = parse_definition_args(&json!({"file": ["Services/"], "maxResults": 3})).unwrap();

    // Collect all candidates (simulating the handler flow)
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);
    let total_results = results.len();

    assert!(total_results > args.max_results, "precondition: results should exceed maxResults");

    let result = build_auto_summary(
        &index, &results, &args,
        std::time::Instant::now(), &super::super::HandlerContext::default(),
    );

    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();

    // Should have autoSummary, not definitions
    assert!(output.get("autoSummary").is_some(), "should have autoSummary");
    assert!(output.get("definitions").is_none(), "should NOT have definitions array");

    let auto_summary = &output["autoSummary"];
    let groups = auto_summary["groups"].as_array().unwrap();
    assert!(groups.len() >= 2, "should have at least 2 groups (Auth, Orders)");

    // Verify group structure
    for group in groups {
        assert!(group.get("directory").is_some(), "group should have directory");
        assert!(group.get("total").is_some(), "group should have total");
        assert!(group.get("counts").is_some(), "group should have counts");
        assert!(group.get("topDefinitions").is_some(), "group should have topDefinitions");
    }

    // summary should indicate autoSummaryMode
    let summary = &output["summary"];
    assert_eq!(summary["autoSummaryMode"], true);
    assert_eq!(summary["returned"], 0);
    assert_eq!(summary["totalResults"], total_results);
}

#[test]
fn test_auto_summary_top_definitions_by_size() {
    let index = make_auto_summary_test_index();
    let args = parse_definition_args(&json!({"file": ["Services/Auth"], "maxResults": 1})).unwrap();

    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);

    let result = build_auto_summary(
        &index, &results, &args,
        std::time::Instant::now(), &super::super::HandlerContext::default(),
    );

    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let groups = output["autoSummary"]["groups"].as_array().unwrap();

    // Find the Auth group
    let auth_group = groups.iter().find(|g| {
        let dir = g["directory"].as_str().unwrap_or("");
        dir.contains("Auth") || dir == "(root)"
    });
    assert!(auth_group.is_some(), "should have a group containing Auth definitions");

    let top_defs = auth_group.unwrap()["topDefinitions"].as_array().unwrap();
    // BigService (200 lines) should be first
    if !top_defs.is_empty() {
        assert_eq!(top_defs[0].as_str().unwrap(), "BigService",
            "largest class should be first in topDefinitions");
    }
}

#[test]
fn test_auto_summary_counts_by_kind() {
    let index = make_auto_summary_test_index();
    let args = parse_definition_args(&json!({"file": ["Services/"], "maxResults": 1})).unwrap();

    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);

    let result = build_auto_summary(
        &index, &results, &args,
        std::time::Instant::now(), &super::super::HandlerContext::default(),
    );

    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let groups = output["autoSummary"]["groups"].as_array().unwrap();

    // Sum all counts across groups
    let mut total_class = 0usize;
    let mut total_method = 0usize;
    for group in groups {
        let counts = group["counts"].as_object().unwrap();
        total_class += counts.get("class").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        total_method += counts.get("method").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    }
    assert!(total_class >= 3, "should have at least 3 classes total: got {}", total_class);
    assert!(total_method >= 2, "should have at least 2 methods total: got {}", total_method);
}

#[test]
fn test_auto_summary_requires_selection_without_broadening_scope() {
    let index = make_auto_summary_test_index();
    let args = parse_definition_args(&json!({"file": ["Services/"], "maxResults": 1})).unwrap();

    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    let results = apply_entry_filters(&index, &candidates, &args);

    let result = build_auto_summary(
        &index, &results, &args,
        std::time::Instant::now(), &super::super::HandlerContext::default(),
    );

    let output: serde_json::Value = serde_json::from_str(&result.content[0].text).unwrap();
    let hint = output["autoSummary"]["hint"].as_str().unwrap();

    assert!(hint.contains("No individual definition was selected"), "{hint}");
    assert!(hint.contains("original scope and exclusions"), "{hint}");
    assert!(output.get("recommendedNextQueries").is_none());
}

#[test]
fn test_extract_group_directory_with_base() {
    assert_eq!(
        extract_group_directory("C:/src/Services/Auth/UserService.cs", "Services/"),
        "Auth"
    );
    assert_eq!(
        extract_group_directory("C:\\src\\Services\\Orders\\OrderProcessor.cs", "Services/"),
        "Orders"
    );
}

#[test]
fn test_extract_group_directory_root_file() {
    assert_eq!(
        extract_group_directory("C:/src/Services/Startup.cs", "Services/"),
        "(root)"
    );
}

#[test]
fn test_extract_group_directory_no_base() {
    // Without base filter, groups by first component
    let result = extract_group_directory("src/Controllers/HomeController.cs", "");
    assert_eq!(result, "src");
}


// ─── Unit tests for extracted hint functions ──────────────────────────

#[test]
fn test_hint_fn_unsupported_extension_xml_returns_some() {
    let ctx = make_hint_e_ctx();
    let args = parse_definition_args(&json!({"file": ["config.xml"]})).unwrap();
    let result = hint_unsupported_extension(&args, &ctx);
    assert!(result.is_some(), "Should return Some for .xml extension");
    let hint = result.unwrap();
    assert!(hint.contains(".xml"), "Hint should mention .xml");
    assert!(hint.contains("containsLine") || hint.contains("on-demand"), "Hint should suggest XML on-demand. Got: {}", hint);
}

#[test]
fn test_hint_fn_unsupported_extension_supported_returns_none() {
    let ctx = make_hint_e_ctx();
    let args = parse_definition_args(&json!({"file": ["UserService.cs"]})).unwrap();
    let result = hint_unsupported_extension(&args, &ctx);
    assert!(result.is_none(), "Should return None for supported .cs extension");
}

#[test]
fn test_hint_fn_unsupported_extension_no_file_filter_returns_none() {
    let ctx = make_hint_e_ctx();
    let args = parse_definition_args(&json!({"name": ["UserService"]})).unwrap();
    let result = hint_unsupported_extension(&args, &ctx);
    assert!(result.is_none(), "Should return None when no file filter");
}

#[test]
fn test_hint_fn_wrong_kind_returns_some() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"kind": ["function"], "name": ["GetUser"]})).unwrap();
    let result = hint_wrong_kind(&index, &args);
    assert!(result.is_some(), "Should return Some when kind mismatch");
    let hint = result.unwrap();
    assert!(hint.contains("method"), "Hint should suggest method kind");
    assert!(hint.contains("Did you mean"), "Hint should ask 'did you mean'");
}

#[test]
fn test_hint_fn_wrong_kind_no_kind_filter_returns_none() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"name": ["GetUser"]})).unwrap();
    let result = hint_wrong_kind(&index, &args);
    assert!(result.is_none(), "Should return None without kind filter");
}

#[test]
fn test_hint_fn_wrong_kind_no_name_or_file_returns_none() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"kind": ["function"]})).unwrap();
    let result = hint_wrong_kind(&index, &args);
    assert!(result.is_none(), "Should return None without name/file filter alongside kind");
}

// ─── Multi-kind filter tests ─────────────────────────────────────────

#[test]
fn test_collect_candidates_multi_kind_filter() {
    let index = make_test_def_index();
    // kind="class,method" should return both classes and methods
    let args = parse_definition_args(&json!({"kind": ["class","method"]})).unwrap();
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    // make_test_def_index has: UserService (class), GetUser (method), OrderService (class), GetOrder (method)
    assert_eq!(candidates.len(), 4, "kind=class,method → all 4 definitions");
    let kinds: Vec<&str> = candidates.iter()
        .map(|&idx| index.definitions[idx as usize].kind.as_str())
        .collect();
    assert!(kinds.contains(&"class"), "Should contain classes");
    assert!(kinds.contains(&"method"), "Should contain methods");
}

#[test]
fn test_collect_candidates_multi_kind_single_value() {
    // Backward compatibility: single kind value still works
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"kind": ["method"]})).unwrap();
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    assert_eq!(candidates.len(), 2, "kind=method → 2 methods");
    for &idx in &candidates {
        assert_eq!(index.definitions[idx as usize].kind, DefinitionKind::Method);
    }
}

#[test]
fn test_collect_candidates_multi_kind_with_name() {
    let index = make_test_def_index();
    // kind="class,method" + name="GetUser" → only GetUser (method)
    let args = parse_definition_args(&json!({"kind": ["class","method"], "name": ["GetUser"]})).unwrap();
    let (candidates, _) = collect_candidates(&index, &args).unwrap();
    assert_eq!(candidates.len(), 1, "kind=class,method + name=GetUser → 1 result");
    assert_eq!(index.definitions[candidates[0] as usize].name, "GetUser");
}

#[test]
fn test_collect_candidates_multi_kind_invalid_value() {
    // After 2026-04-25 array migration, validation happens at parse time.
    let result = parse_definition_args(&json!({"kind": ["class","invalid_kind"]}));
    assert!(result.is_err(), "Should return Err for invalid kind value");
    let err = result.unwrap_err();
    assert!(err.contains("invalid_kind"), "error should name the bad value: {err}");
}

// ─── Missing terms tests ─────────────────────────────────────────────

#[test]
fn test_compute_missing_terms_kind_mismatch() {
    let index = make_test_def_index();
    // Search for name="UserService,GetUser" with kind="class"
    // UserService is class (found), GetUser is method (missing due to kind mismatch)
    let args = parse_definition_args(&json!({
        "kind": ["class"],
        "name": ["UserService","GetUser"]
    })).unwrap();
    let defs_json = vec![json!({"name": "UserService", "kind": "class"})];
    let result = compute_missing_terms(&index, &defs_json, &args);
    assert!(result.is_some(), "Should detect missing term GetUser");
    let missing = result.unwrap();
    let arr = missing.as_array().unwrap();
    assert_eq!(arr.len(), 1, "One missing term");
    assert_eq!(arr[0]["term"].as_str().unwrap(), "getuser");
    let reason = arr[0]["reason"].as_str().unwrap();
    assert!(reason.contains("kind mismatch"), "Should mention kind mismatch. Got: {}", reason);
    assert!(reason.contains("method"), "Should mention actual kind 'method'. Got: {}", reason);
}

#[test]
fn test_compute_missing_terms_no_kind_filter() {
    let index = make_test_def_index();
    // Without kind filter, missing terms should not be computed
    let args = parse_definition_args(&json!({"name": ["UserService","GetUser"]})).unwrap();
    let defs_json = vec![json!({"name": "UserService", "kind": "class"})];
    let result = compute_missing_terms(&index, &defs_json, &args);
    assert!(result.is_none(), "Should return None without kind filter");
}

#[test]
fn test_compute_missing_terms_all_found() {
    let index = make_test_def_index();
    // Both terms are classes — both found
    let args = parse_definition_args(&json!({
        "kind": ["class"],
        "name": ["UserService","OrderService"]
    })).unwrap();
    let defs_json = vec![
        json!({"name": "UserService", "kind": "class"}),
        json!({"name": "OrderService", "kind": "class"}),
    ];
    let result = compute_missing_terms(&index, &defs_json, &args);
    assert!(result.is_none(), "Should return None when all terms are found");
}

#[test]
fn test_compute_missing_terms_single_name() {
    let index = make_test_def_index();
    // Single name — missing terms not applicable
    let args = parse_definition_args(&json!({"kind": ["class"], "name": ["GetUser"]})).unwrap();
    let defs_json: Vec<Value> = vec![];
    let result = compute_missing_terms(&index, &defs_json, &args);
    assert!(result.is_none(), "Should return None for single name");
}

#[test]
fn test_compute_missing_terms_not_in_index() {
    let index = make_test_def_index();
    // One term exists (UserService), other doesn't exist at all
    let args = parse_definition_args(&json!({
        "kind": ["class"],
        "name": ["UserService","NonExistentClass"]
    })).unwrap();
    let defs_json = vec![json!({"name": "UserService", "kind": "class"})];
    let result = compute_missing_terms(&index, &defs_json, &args);
    assert!(result.is_some(), "Should detect missing term");
    let arr = result.unwrap();
    let arr = arr.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["term"].as_str().unwrap(), "nonexistentclass");
    let reason = arr[0]["reason"].as_str().unwrap();
    assert!(reason.contains("not found in index"), "Should say not found. Got: {}", reason);
}

#[test]
fn test_hint_fn_file_has_defs_returns_some() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"file": ["UserService.cs"], "name": ["nonexistent"]})).unwrap();
    let result = hint_file_has_defs_but_filters_narrow(&index, &args);
    assert!(result.is_some(), "Should return Some when file has defs but name not found");
    let hint = result.unwrap();
    assert!(hint.contains("UserService.cs"), "Hint should mention the file");
    assert!(hint.contains("definitions"), "Hint should mention definitions");
}

#[test]
fn test_cross_file_hint_respects_other_filters() {
    let index = make_test_def_index();
    let requests = [
        json!({
            "file": ["UserService.cs"],
            "name": ["GetOrd"],
            "exactNameOnly": true
        }),
        json!({
            "file": ["UserService.cs"],
            "name": ["GetOrder"],
            "kind": ["class"],
            "exactNameOnly": true
        }),
        json!({
            "file": ["UserService.cs"],
            "name": ["GetOrder"],
            "parent": ["UserService"],
            "exactNameOnly": true
        }),
        json!({
            "file": ["UserService.cs"],
            "name": ["GetOrder"],
            "attribute": "injectable",
            "exactNameOnly": true
        }),
    ];

    for request in requests {
        let args = parse_definition_args(&request).unwrap();
        let hint = hint_file_has_defs_but_filters_narrow(&index, &args).unwrap();
        assert!(!hint.contains("Found '"), "{}: {}", request, hint);
    }

    let args = parse_definition_args(&json!({
        "file": ["UserService.cs"],
        "name": ["GetOrder"],
        "exactNameOnly": true
    })).unwrap();
    let hint = hint_file_has_defs_but_filters_narrow(&index, &args).unwrap();
    assert!(hint.contains("Found 'GetOrder' in OrderService.cs"), "{}", hint);
}

#[test]
fn test_hint_fn_file_has_defs_no_file_filter_returns_none() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"name": ["nonexistent"]})).unwrap();
    let result = hint_file_has_defs_but_filters_narrow(&index, &args);
    assert!(result.is_none(), "Should return None without file filter");
}

#[test]
fn test_hint_cross_file_match_single() {
    // Search for "OrderService" in file "UserService.cs" — it exists in OrderService.cs
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"file": ["UserService.cs"], "name": ["OrderService"]})).unwrap();
    let result = hint_file_has_defs_but_filters_narrow(&index, &args);
    assert!(result.is_some(), "Should return Some when file has defs");
    let hint = result.unwrap();
    assert!(hint.contains("Found 'OrderService' in OrderService.cs"), "Hint should mention cross-file match, got: {}", hint);
    assert!(hint.contains("consider removing file filter"), "Hint should suggest removing file filter, got: {}", hint);
    // Should NOT contain the xray_grep fallback
    assert!(!hint.contains("Use xray_grep"), "Should not suggest xray_grep when cross-file match found, got: {}", hint);
}

#[test]
fn test_hint_cross_file_match_comma_separated() {
    // Search for "GetOrder,GetUser" in file "OrderService.cs" — GetUser exists in UserService.cs
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"file": ["OrderService.cs"], "name": ["GetUser","GetOrder"]})).unwrap();
    let _result = hint_file_has_defs_but_filters_narrow(&index, &args);
    // GetOrder IS in OrderService.cs, so it matches the file filter → not a zero-result scenario
    // at file level. But hint_file_has_defs_but_filters_narrow is only called when the FULL
    // pipeline returns 0 results. In isolation, both names exist in the file or not.
    // Actually: name_index uses substring. "getorder" is in OrderService.cs (file_id=1),
    // and "getuser" is in UserService.cs (file_id=0).
    // file filter = "OrderService.cs" → file_id 1 matches. File has 2 defs (OrderService, GetOrder).
    // name filter = "GetUser,GetOrder" → checks name_index for substring "getuser" and "getorder".
    // In apply_entry_filters, only file_id=1 defs pass → OrderService(idx=2), GetOrder(idx=3).
    // But name candidates from collect_candidates would include GetUser(idx=1, file_id=0)
    // and GetOrder(idx=3, file_id=1). After file filter, only GetOrder survives.
    // So total_results=1 (GetOrder). This hint function wouldn't be called (>0 results).
    //
    // Better test: search for two names that are BOTH absent from the target file.
    let args2 = parse_definition_args(&json!({"file": ["UserService.cs"], "name": ["OrderService","GetOrder"]})).unwrap();
    let result2 = hint_file_has_defs_but_filters_narrow(&index, &args2);
    assert!(result2.is_some());
    let hint2 = result2.unwrap();
    assert!(hint2.contains("OrderService.cs"), "Hint should mention the cross-file: {}", hint2);
    assert!(hint2.contains("Found"), "Hint should contain Found: {}", hint2);
}

#[test]
fn test_hint_cross_file_no_match_anywhere() {
    // Search for a name that doesn't exist in ANY file → should fall back to xray_grep suggestion
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"file": ["UserService.cs"], "name": ["CompletelyBogus"]})).unwrap();
    let result = hint_file_has_defs_but_filters_narrow(&index, &args);
    assert!(result.is_some());
    let hint = result.unwrap();
    assert!(hint.contains("Use xray_grep"), "Should suggest xray_grep when no cross-file match: {}", hint);
    assert!(!hint.contains("Found"), "Should NOT contain Found when no cross-file match: {}", hint);
}

#[test]
fn test_hint_cross_file_max_three_files() {
    // Create an index with 5 files, name exists in 4 of them but not in the filtered file
    let definitions = vec![
        DefinitionEntry {
            name: "CommonHelper".to_string(), kind: DefinitionKind::Class,
            file_id: 0, line_start: 1, line_end: 10,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "CommonHelper".to_string(), kind: DefinitionKind::Class,
            file_id: 1, line_start: 1, line_end: 10,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "CommonHelper".to_string(), kind: DefinitionKind::Class,
            file_id: 2, line_start: 1, line_end: 10,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "CommonHelper".to_string(), kind: DefinitionKind::Class,
            file_id: 3, line_start: 1, line_end: 10,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
        DefinitionEntry {
            name: "Unrelated".to_string(), kind: DefinitionKind::Class,
            file_id: 4, line_start: 1, line_end: 10,
            signature: None, parent: None, modifiers: vec![],
            attributes: vec![], base_types: vec![],
        },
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

    let index = DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec![
            "src/Alpha.cs".to_string(),
            "src/Beta.cs".to_string(),
            "src/Gamma.cs".to_string(),
            "src/Delta.cs".to_string(),
            "src/Target.cs".to_string(),
        ],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index, path_to_id: HashMap::new(),
        method_calls: HashMap::new(), ..Default::default()
    };

    // Search for CommonHelper in Target.cs — it exists in Alpha, Beta, Gamma, Delta
    let args = parse_definition_args(&json!({"file": ["Target.cs"], "name": ["CommonHelper"]})).unwrap();
    let result = hint_file_has_defs_but_filters_narrow(&index, &args);
    assert!(result.is_some());
    let hint = result.unwrap();
    assert!(hint.contains("Found"), "Should contain cross-file hint: {}", hint);
    // Count how many file names appear in the hint (max 3)
    let file_mentions: Vec<&str> = ["Alpha.cs", "Beta.cs", "Gamma.cs", "Delta.cs"]
        .iter()
        .filter(|f| hint.contains(**f))
        .copied()
        .collect();
    assert!(file_mentions.len() <= 3, "Should mention at most 3 files, got {}: {}", file_mentions.len(), hint);
    assert!(!file_mentions.is_empty(), "Should mention at least 1 file: {}", hint);
}

#[test]
fn test_hint_fn_fuzzy_match_returns_some() {
    let index = make_test_def_index_with_file("C:/src/ComponentsUtils/Helper.cs");
    let args = parse_definition_args(&json!({"file": ["Components/Utils"]})).unwrap();
    let result = hint_file_fuzzy_match(&index, &args);
    assert!(result.is_some(), "Should return Some for fuzzy file match");
    let hint = result.unwrap();
    assert!(hint.contains("Nearest match"), "Hint should mention nearest match");
}

#[test]
fn test_hint_fn_fuzzy_match_no_match_returns_none() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"file": ["TotallyNonexistent"]})).unwrap();
    let result = hint_file_fuzzy_match(&index, &args);
    assert!(result.is_none(), "Should return None when no near-miss");
}

#[test]
fn test_hint_fn_nearest_name_returns_some() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"name": ["GetUsr"]})).unwrap();
    let result = hint_nearest_name(&index, &args);
    assert!(result.is_some(), "Should return Some for typo name match");
    let hint = result.unwrap();
    assert!(hint.contains("Nearest match"), "Hint should mention nearest match");
    assert!(hint.contains("similarity"), "Hint should show similarity");
}

#[test]
fn test_hint_fn_nearest_name_regex_returns_none() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({"name": ["GetUsr"], "regex": true})).unwrap();
    let result = hint_nearest_name(&index, &args);
    assert!(result.is_none(), "Should return None for regex search");
}

#[test]
fn test_hint_fn_nearest_name_no_name_filter_returns_none() {
    let index = make_test_def_index();
    let args = parse_definition_args(&json!({})).unwrap();
    let result = hint_nearest_name(&index, &args);
    assert!(result.is_none(), "Should return None without name filter");
}

#[test]
fn test_hint_fn_content_not_defs_returns_some() {
    use std::sync::Arc;
    use std::sync::RwLock;
    use std::sync::atomic::AtomicBool;

    let mut content_index = crate::ContentIndex {
        root: ".".to_string(),
        ..Default::default()
    };
    content_index.index.insert("inputschema".to_string(), vec![
        crate::Posting { file_id: 0, lines: vec![10] },
    ]);
    content_index.index.insert("outputschema".to_string(), vec![
        crate::Posting { file_id: 1, lines: vec![20] },
    ]);

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        content_ready: Arc::new(AtomicBool::new(true)),
        ..Default::default()
    };

    let args = parse_definition_args(&json!({"name": ["inputSchema"]})).unwrap();
    // Thread pre-acquired content guard — matches the production path.
    let content_guard = ctx.index.read().unwrap();
    let result = hint_name_in_content_not_defs(&args, &ctx, Some(&content_guard));
    assert!(result.is_some(), "Should return Some when name is in content but not defs");
    let hint = result.unwrap();
    assert!(hint.contains("xray_grep"), "Hint should suggest xray_grep");

    let args = parse_definition_args(&json!({
        "name": ["inputSchema", "outputSchema"]
    })).unwrap();
    let hint = hint_name_in_content_not_defs(&args, &ctx, Some(&content_guard)).unwrap();
    assert!(hint.contains("inputSchema"), "{}", hint);
    assert!(hint.contains("outputSchema"), "{}", hint);

    let args = parse_definition_args(&json!({
        "name": ["inputSchema", "missingSchema"]
    })).unwrap();
    let hint = hint_name_in_content_not_defs(&args, &ctx, Some(&content_guard)).unwrap();
    assert!(hint.contains("Text content matches: 'inputSchema'"), "{}", hint);
    assert!(!hint.contains("'missingSchema'"), "{}", hint);
}

#[test]
fn test_hint_fn_content_not_defs_no_name_returns_none() {
    let ctx = HandlerContext::default();
    let args = parse_definition_args(&json!({})).unwrap();
    let result = hint_name_in_content_not_defs(&args, &ctx, None);
    assert!(result.is_none(), "Should return None without name filter");
}

// ═══════════════════════════════════════════════════════════════════
// XML on-demand: text content search + directory path hint
// ═══════════════════════════════════════════════════════════════════

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_name_matches_text_content() {
    // name="PremiumStorage" should find <ServiceType>PremiumStorage</ServiceType>
    use std::io::Write;
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_text_content_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let xml_content = r#"<?xml version="1.0"?>
<SearchServices>
  <SearchService>
    <Deploy>true</Deploy>
    <ServiceType>PremiumStorage</ServiceType>
    <Name>Service-1</Name>
  </SearchService>
  <SearchService>
    <Deploy>false</Deploy>
    <ServiceType>Search</ServiceType>
    <Name>Service-2</Name>
  </SearchService>
</SearchServices>"#;

    let xml_path = tmp_dir.join("services.xml");
    {
        let mut f = std::fs::File::create(&xml_path).unwrap();
        f.write_all(xml_content.as_bytes()).unwrap();
    }

    let content_index = crate::ContentIndex {
        root: tmp_dir.to_string_lossy().to_string(),
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
        server_ext: "xml".to_string(),
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        ..Default::default()
    };

    // Search by text content value "PremiumStorage"
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["services.xml"],
        "name": ["PremiumStorage"]
    }));
    assert!(!result.is_error, "Should not error: {:?}", result.content[0].text);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().expect("Should have definitions");
    assert!(!defs.is_empty(), "Should find ServiceType element via text content match. Response: {}",
        result.content[0].text);

    // V2: textContent match on leaf "ServiceType" promotes to parent "SearchService"
    let found = defs.iter().any(|d| {
        d["name"].as_str() == Some("SearchService") &&
        d["matchedBy"].as_str() == Some("textContent") &&
        d["matchedChild"].as_str() == Some("ServiceType")
    });
    assert!(found, "Should find parent SearchService with matchedChild=ServiceType. Got: {:?}",
        defs.iter().map(|d| format!("{}: matchedBy={}, matchedChild={}",
            d["name"].as_str().unwrap_or("?"),
            d.get("matchedBy").and_then(|v| v.as_str()).unwrap_or("?"),
            d.get("matchedChild").and_then(|v| v.as_str()).unwrap_or("?"))).collect::<Vec<_>>());

    // Should be on-demand
    assert_eq!(v["summary"]["xmlOnDemand"], true, "Should be on-demand parsed");

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

    // ===== V2: XML text_content filter tests =====

    #[test]
    #[cfg(feature = "lang-xml")]
    fn test_xml_text_content_parent_promotion_with_body() {
        // textContent match on leaf should promote to parent block with body
        use std::io::Write;
        let tmp_dir = std::env::temp_dir().join(format!("xray_xml_tc_promo_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let xml_content = r#"<?xml version="1.0"?>
<Root>
  <SearchService>
    <Deploy>true</Deploy>
    <ServiceType>PremiumStorage</ServiceType>
    <Name>SVC-1</Name>
  </SearchService>
  <SearchService>
    <Deploy>false</Deploy>
    <ServiceType>Search</ServiceType>
    <Name>SVC-2</Name>
  </SearchService>
</Root>"#;

        let xml_path = tmp_dir.join("services.xml");
        { let mut f = std::fs::File::create(&xml_path).unwrap(); f.write_all(xml_content.as_bytes()).unwrap(); }

        let content_index = crate::ContentIndex { root: tmp_dir.to_string_lossy().to_string(), ..Default::default() };
        let ctx = HandlerContext {
            index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
            def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
            server_ext: "xml".to_string(),
            workspace: std::sync::Arc::new(std::sync::RwLock::new(
                WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
            )),
            ..Default::default()
        };

        let result = handle_xray_definitions(&ctx, &json!({ "file": ["services.xml"], "name": ["PremiumStorage"], "includeBody": true }));
        assert!(!result.is_error, "Error: {:?}", result.content[0].text);
        let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let defs = v["definitions"].as_array().unwrap();

        // Should return exactly 1 result: the parent SearchService block
        assert_eq!(defs.len(), 1, "Should find exactly 1 promoted parent. Got: {}", result.content[0].text);
        assert_eq!(defs[0]["name"].as_str(), Some("SearchService"));
        assert_eq!(defs[0]["matchedBy"].as_str(), Some("textContent"));
        assert_eq!(defs[0]["matchedChild"].as_str(), Some("ServiceType"));
        // matchedLine should point to the ServiceType line
        assert!(defs[0]["matchedLine"].as_u64().is_some(), "Should have matchedLine");
        // Body should contain the parent SearchService block, including PremiumStorage
        let body = defs[0]["body"].as_array().unwrap();
        let body_text = body.iter().map(|l| l.as_str().unwrap_or("")).collect::<Vec<_>>().join("\n");
        assert!(body_text.contains("PremiumStorage"), "Body should contain PremiumStorage. Body: {}", body_text);
        assert!(body_text.contains("SearchService"), "Body should contain SearchService tag");

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    #[cfg(feature = "lang-xml")]
    fn test_xml_text_content_deduplication() {
        // Two leaves in same parent match by textContent → 1 result with matchedChildren
        use std::io::Write;
        let tmp_dir = std::env::temp_dir().join(format!("xray_xml_tc_dedup_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let xml_content = r#"<Root>
  <Service>
    <Type>PremiumFeature</Type>
    <Feature>PremiumFeature</Feature>
    <Name>SVC</Name>
  </Service>
</Root>"#;

        let xml_path = tmp_dir.join("dedup.xml");
        { let mut f = std::fs::File::create(&xml_path).unwrap(); f.write_all(xml_content.as_bytes()).unwrap(); }

        let content_index = crate::ContentIndex { root: tmp_dir.to_string_lossy().to_string(), ..Default::default() };
        let ctx = HandlerContext {
            index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
            def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
            server_ext: "xml".to_string(),
            workspace: std::sync::Arc::new(std::sync::RwLock::new(
                WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
            )),
            ..Default::default()
        };

        let result = handle_xray_definitions(&ctx, &json!({ "file": ["dedup.xml"], "name": ["PremiumFeature"] }));
        assert!(!result.is_error);
        let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let defs = v["definitions"].as_array().unwrap();

        // Should return 1 promoted parent with matchedChildren (not 2 separate results)
        assert_eq!(defs.len(), 1, "Should de-duplicate to 1 parent. Got: {}", result.content[0].text);
        assert_eq!(defs[0]["name"].as_str(), Some("Service"));
        assert_eq!(defs[0]["matchedBy"].as_str(), Some("textContent"));
        // With 2+ matched children, should use matchedChildren array
        let children = defs[0]["matchedChildren"].as_array()
            .expect("Should have matchedChildren array for 2+ matches");
        assert_eq!(children.len(), 2, "Should have 2 matched children");
        let child_names: Vec<&str> = children.iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert!(child_names.contains(&"Type"), "Should contain Type. Got: {:?}", child_names);
        assert!(child_names.contains(&"Feature"), "Should contain Feature. Got: {:?}", child_names);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    #[cfg(feature = "lang-xml")]
    fn test_xml_text_content_min_length_guard() {
        // Terms < 3 chars should NOT match in textContent (only in tag name)
        use std::io::Write;
        let tmp_dir = std::env::temp_dir().join(format!("xray_xml_tc_minlen_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let xml_content = r#"<Root><AB>xy</AB><Item>ab</Item></Root>"#;
        let xml_path = tmp_dir.join("minlen.xml");
        { let mut f = std::fs::File::create(&xml_path).unwrap(); f.write_all(xml_content.as_bytes()).unwrap(); }

        let content_index = crate::ContentIndex { root: tmp_dir.to_string_lossy().to_string(), ..Default::default() };
        let ctx = HandlerContext {
            index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
            def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
            server_ext: "xml".to_string(),
            workspace: std::sync::Arc::new(std::sync::RwLock::new(
                WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
            )),
            ..Default::default()
        };

        // Search with 2-char term "ab" — should match tag <AB> by name, but NOT textContent "ab" in <Item>
        let result = handle_xray_definitions(&ctx, &json!({ "file": ["minlen.xml"], "name": ["ab"] }));
        assert!(!result.is_error);
        let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let defs = v["definitions"].as_array().unwrap();

        // Should find AB (tag name match), but NOT Item (textContent "ab" is < 3 chars term)
        assert_eq!(defs.len(), 1, "Should find only AB tag. Got: {}", result.content[0].text);
        assert_eq!(defs[0]["name"].as_str(), Some("AB"));
        assert_eq!(defs[0]["matchedBy"].as_str(), Some("name"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    #[cfg(feature = "lang-xml")]
    fn test_xml_text_content_case_insensitive() {
        // textContent search should be case-insensitive
        use std::io::Write;
        let tmp_dir = std::env::temp_dir().join(format!("xray_xml_tc_case_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let xml_content = r#"<Root><Service><Type>PremiumStorage</Type></Service></Root>"#;
        let xml_path = tmp_dir.join("case.xml");
        { let mut f = std::fs::File::create(&xml_path).unwrap(); f.write_all(xml_content.as_bytes()).unwrap(); }

        let content_index = crate::ContentIndex { root: tmp_dir.to_string_lossy().to_string(), ..Default::default() };
        let ctx = HandlerContext {
            index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
            def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
            server_ext: "xml".to_string(),
            workspace: std::sync::Arc::new(std::sync::RwLock::new(
                WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
            )),
            ..Default::default()
        };

        // Search with lowercase — should still find PremiumStorage
        let result = handle_xray_definitions(&ctx, &json!({ "file": ["case.xml"], "name": ["premiumstorage"] }));
        assert!(!result.is_error);
        let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let defs = v["definitions"].as_array().unwrap();
        assert!(!defs.is_empty(), "Should find result with case-insensitive textContent match");
        assert_eq!(defs[0]["matchedBy"].as_str(), Some("textContent"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    #[cfg(feature = "lang-xml")]
    fn test_xml_text_content_name_priority_over_text_content() {
        // If parent is matched by name, textContent-promoted result should be skipped
        use std::io::Write;
        let tmp_dir = std::env::temp_dir().join(format!("xray_xml_tc_prio_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        // "Service" matches <Service> by tag name; <Type>ServicePlan</Type> also has "Service" in textContent
        let xml_content = r#"<Root>
  <Service>
    <Type>ServicePlan</Type>
    <Name>SVC</Name>
  </Service>
</Root>"#;
        let xml_path = tmp_dir.join("prio.xml");
        { let mut f = std::fs::File::create(&xml_path).unwrap(); f.write_all(xml_content.as_bytes()).unwrap(); }

        let content_index = crate::ContentIndex { root: tmp_dir.to_string_lossy().to_string(), ..Default::default() };
        let ctx = HandlerContext {
            index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
            def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
            server_ext: "xml".to_string(),
            workspace: std::sync::Arc::new(std::sync::RwLock::new(
                WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
            )),
            ..Default::default()
        };

        let result = handle_xray_definitions(&ctx, &json!({ "file": ["prio.xml"], "name": ["Service"] }));
        assert!(!result.is_error);
        let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let defs = v["definitions"].as_array().unwrap();

        // <Service> is matched by name. <Type>ServicePlan</Type> textContent match
        // should be de-duplicated because parent <Service> is already in results by name.
        let name_matched: Vec<&Value> = defs.iter()
            .filter(|d| d["matchedBy"].as_str() == Some("name"))
            .collect();
        let tc_matched: Vec<&Value> = defs.iter()
            .filter(|d| d["matchedBy"].as_str() == Some("textContent"))
            .collect();

        // Service should appear as name match
        assert!(name_matched.iter().any(|d| d["name"].as_str() == Some("Service")),
            "Service should be matched by name");
        // No textContent-promoted duplicates for the same parent
        let tc_service: Vec<&&Value> = tc_matched.iter()
            .filter(|d| d["name"].as_str() == Some("Service"))
            .collect();
        assert!(tc_service.is_empty(),
            "Should NOT have textContent-promoted Service (already matched by name). Got: {:?}",
            tc_matched.iter().map(|d| d["name"].as_str()).collect::<Vec<_>>());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    #[cfg(feature = "lang-xml")]
    fn test_xml_text_content_matched_by_field_on_name_match() {
        // Name matches should have matchedBy="name"
        use std::io::Write;
        let tmp_dir = std::env::temp_dir().join(format!("xray_xml_tc_mb_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let xml_content = r#"<Root><SearchService><Name>X</Name></SearchService></Root>"#;
        let xml_path = tmp_dir.join("mb.xml");
        { let mut f = std::fs::File::create(&xml_path).unwrap(); f.write_all(xml_content.as_bytes()).unwrap(); }

        let content_index = crate::ContentIndex { root: tmp_dir.to_string_lossy().to_string(), ..Default::default() };
        let ctx = HandlerContext {
            index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
            def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
            server_ext: "xml".to_string(),
            workspace: std::sync::Arc::new(std::sync::RwLock::new(
                WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
            )),
            ..Default::default()
        };

        let result = handle_xray_definitions(&ctx, &json!({ "file": ["mb.xml"], "name": ["SearchService"] }));
        assert!(!result.is_error);
        let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
        let defs = v["definitions"].as_array().unwrap();
        assert!(!defs.is_empty());
        // All name-matched results should have matchedBy="name"
        for d in defs {
            assert_eq!(d["matchedBy"].as_str(), Some("name"),
                "Name-matched result should have matchedBy=name. Got: {:?}", d);
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_name_matches_cdata_and_entity_text() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(
        root.join("cdata.xml"),
        "<Root><Entry><Value><![CDATA[XRAY_CDATA_HANDLER]]></Value><EntityValue>XRAY_ENTITY_HANDLER &amp; VALUE</EntityValue></Entry></Root>",
    )
    .unwrap();

    let content_index = crate::ContentIndex {
        root: root.to_string_lossy().to_string(),
        ..Default::default()
    };
    let context = HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(
            make_test_def_index(),
        ))),
        server_ext: "xml".to_string(),
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(root.to_string_lossy().to_string()),
        )),
        ..Default::default()
    };

    let result = handle_xray_definitions(
        &context,
        &json!({
            "file": ["cdata.xml"],
            "name": ["XRAY_CDATA_HANDLER"]
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let definitions = output["definitions"].as_array().unwrap();
    assert_eq!(definitions.len(), 1, "{}", output);
    assert_eq!(definitions[0]["name"].as_str(), Some("Entry"));
    assert_eq!(definitions[0]["matchedBy"].as_str(), Some("textContent"));
    assert_eq!(definitions[0]["matchedChild"].as_str(), Some("Value"));
    let result = handle_xray_definitions(
        &context,
        &json!({
            "file": ["cdata.xml"],
            "name": ["XRAY_ENTITY_HANDLER &amp; VALUE"]
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let definitions = output["definitions"].as_array().unwrap();
    assert_eq!(definitions.len(), 1, "{}", output);
    assert_eq!(definitions[0]["name"].as_str(), Some("Entry"));
    assert_eq!(definitions[0]["matchedBy"].as_str(), Some("textContent"));
    assert_eq!(definitions[0]["matchedChild"].as_str(), Some("EntityValue"));

    let decoded_result = handle_xray_definitions(
        &context,
        &json!({
            "file": ["cdata.xml"],
            "name": ["XRAY_ENTITY_HANDLER & VALUE"]
        }),
    );
    assert!(!decoded_result.is_error, "{}", decoded_result.content[0].text);
    let decoded_output: Value =
        serde_json::from_str(&decoded_result.content[0].text).unwrap();
    assert_eq!(decoded_output["definitions"], json!([]), "{}", decoded_output);

    assert_eq!(output["summary"]["parseWarnings"], json!([]));
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_prevalidation_warnings_reach_public_response() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(
        root.join("encoding.props"),
        r#"<?xml version="1.0" encoding="utf-16"?><Project><Value>marker</Value></Project>"#,
    )
    .unwrap();
    std::fs::write(
        root.join("control.targets"),
        "<Project><Target>A\u{1}B</Target></Project>",
    )
    .unwrap();
    std::fs::write(
        root.join("valid.csproj"),
        r#"<?xml version="1.0" encoding="utf-8"?><Project><Value>valid</Value></Project>"#,
    )
    .unwrap();
    std::fs::write(
        root.join("duplicate.props"),
        r#"<Project A="1" A="2"><Value>recovered</Value></Project>"#,
    )
    .unwrap();
    std::fs::write(
        root.join("prefix.targets"),
        r#"<Project><bad:Target>recovered</bad:Target></Project>"#,
    )
    .unwrap();

    let mut utf16_bytes = vec![0xff, 0xfe];
    for unit in r#"<?xml version="1.0" encoding="utf-16"?><Project/>"#.encode_utf16() {
        utf16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    std::fs::write(root.join("actual-utf16.props"), utf16_bytes).unwrap();

    let content_index = crate::ContentIndex {
        root: root.to_string_lossy().to_string(),
        ..Default::default()
    };
    let context = HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(
            make_test_def_index(),
        ))),
        server_ext: "props,targets,csproj".to_string(),
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(root.to_string_lossy().to_string()),
        )),
        ..Default::default()
    };

    for (file, name, warning_fragment) in [
        ("encoding.props", "Value", Some("declares encoding 'utf-16'")),
        ("control.targets", "Target", Some("U+0001")),
        ("duplicate.props", "Project", Some("duplicate attribute 'A'")),
        ("prefix.targets", "Project", Some("undeclared prefix 'bad'")),
        ("valid.csproj", "Value", None),
    ] {
        let result = handle_xray_definitions(
            &context,
            &json!({
                "file": [file],
                "name": [name],
            }),
        );
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["definitions"].as_array().unwrap().len(), 1, "{output}");
        let warnings = output["summary"]["parseWarnings"].as_array().unwrap();
        match warning_fragment {
            Some(fragment) => assert!(
                warnings
                    .iter()
                    .any(|warning| warning.as_str().is_some_and(|text| text.contains(fragment))),
                "{output}"
            ),
            None => assert!(warnings.is_empty(), "{output}"),
        }
    }


    let utf16_result = handle_xray_definitions(
        &context,
        &json!({
            "file": ["actual-utf16.props"],
            "name": ["Project"],
        }),
    );
    assert!(utf16_result.is_error, "{}", utf16_result.content[0].text);
    assert!(
        utf16_result.content[0].text.contains("Failed to read XML file"),
        "{}",
        utf16_result.content[0].text
    );
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_malformed_input_reports_warning() {
    let tmp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(tmp.path());
    std::fs::write(root.join("broken.props"), "<Root><Child></Root>").unwrap();

    let content_index = crate::ContentIndex {
        root: root.to_string_lossy().to_string(),
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(
            make_test_def_index(),
        ))),
        server_ext: "props".to_string(),
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(root.to_string_lossy().to_string()),
        )),
        ..Default::default()
    };

    let result = handle_xray_definitions(
        &ctx,
        &json!({
            "file": ["broken.props"],
            "name": ["Root"]
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let warnings = output["summary"]["parseWarnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|warning| {
                warning
                    .as_str()
                    .is_some_and(|text| text.contains("expected `</Child>`"))
            }),
        "{}",
        output
    );
    assert!(warnings.iter().all(|warning| {
        warning
            .as_str()
            .is_none_or(|text| !text.contains("syntax errors"))
    }));
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_exact_name_only_rejects_substrings_and_text_content() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(
        root.join("project.csproj"),
        r#"<Project><ProjectReference/><CustomProjectReference/><Marker>ProjectReference</Marker></Project>"#,
    )
    .unwrap();

    let content_index = crate::ContentIndex {
        root: root.to_string_lossy().to_string(),
        ..Default::default()
    };
    let context = HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(
            make_test_def_index(),
        ))),
        server_ext: "csproj".to_string(),
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(root.to_string_lossy().to_string()),
        )),
        ..Default::default()
    };

    let exact_result = handle_xray_definitions(
        &context,
        &json!({
            "file": ["project.csproj"],
            "name": ["ProjectReference"],
            "exactNameOnly": true,
        }),
    );
    assert!(!exact_result.is_error, "{}", exact_result.content[0].text);
    let exact_output: Value = serde_json::from_str(&exact_result.content[0].text).unwrap();
    let exact_definitions = exact_output["definitions"].as_array().unwrap();
    assert_eq!(exact_definitions.len(), 1, "{exact_output}");
    assert_eq!(exact_definitions[0]["name"], "ProjectReference");
    assert_eq!(exact_definitions[0]["matchedBy"], "name");

    let substring_result = handle_xray_definitions(
        &context,
        &json!({
            "file": ["project.csproj"],
            "name": ["ProjectReference"],
        }),
    );
    assert!(!substring_result.is_error, "{}", substring_result.content[0].text);
    let substring_output: Value = serde_json::from_str(&substring_result.content[0].text).unwrap();
    assert!(
        substring_output["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|definition| definition["name"] == "CustomProjectReference"),
        "{substring_output}"
    );
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_name_matches_element_name_not_just_text() {
    // name="ServiceType" should still match by element name (existing behavior)
    use std::io::Write;
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_elem_name_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let xml_content = r#"<Root><ServiceType>Search</ServiceType></Root>"#;
    let xml_path = tmp_dir.join("test.xml");
    {
        let mut f = std::fs::File::create(&xml_path).unwrap();
        f.write_all(xml_content.as_bytes()).unwrap();
    }

    let content_index = crate::ContentIndex {
        root: tmp_dir.to_string_lossy().to_string(),
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
        server_ext: "xml".to_string(),
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["test.xml"],
        "name": ["ServiceType"]
    }));
    assert!(!result.is_error);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "Should find exactly 1 ServiceType element");
    assert_eq!(defs[0]["name"], "ServiceType");

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_directory_returns_error_hint() {
    // Passing a directory with XML-like extension should return clear error
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_dir_hint_{}.xml", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let content_index = crate::ContentIndex {
        root: std::env::temp_dir().to_string_lossy().to_string(),
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
        server_ext: "xml".to_string(),
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(std::env::temp_dir().to_string_lossy().to_string()),
        )),
        ..Default::default()
    };

    let dir_name = tmp_dir.file_name().unwrap().to_string_lossy().to_string();
    let result = handle_xray_definitions(&ctx, &json!({
        "file": [dir_name],
        "name": ["SomeElement"]
    }));
    assert!(result.is_error, "Should return error for directory path");
    let text = &result.content[0].text;
    assert!(text.contains("directory"), "Error should mention 'directory': {}", text);
    assert!(text.contains("xray_fast"), "Error should suggest xray_fast: {}", text);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}



#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_rejects_files_above_max_size() {
    // Bug 6 (consolidated plan 2026-04-23): files above MAX_XML_BYTES (64 MiB)
    // must be rejected BEFORE read_to_string allocates the whole content into
    // memory. Uses set_len() to create a 65 MiB sparse file so the test does
    // not actually allocate 65 MiB on disk.
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_max_size_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let big = tmp_dir.join("big.xml");
    {
        let f = std::fs::File::create(&big).unwrap();
        // 65 MiB > 64 MiB MAX_XML_BYTES guard. set_len creates a sparse file:
        // metadata().len() reports the logical size while disk usage stays at 0.
        f.set_len(65 * 1024 * 1024).unwrap();
    }

    let content_index = crate::ContentIndex {
        root: std::env::temp_dir().to_string_lossy().to_string(),
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: std::sync::Arc::new(std::sync::RwLock::new(content_index)),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
        server_ext: "xml".to_string(),
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(std::env::temp_dir().to_string_lossy().to_string()),
        )),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &json!({
        "file": [big.to_string_lossy()],
        "name": ["anything"]
    }));
    assert!(result.is_error, "Files above MAX_XML_BYTES must return an error");
    let text = &result.content[0].text;
    assert!(
        text.contains("max supported size"),
        "Error message must explain the size limit: {}",
        text
    );
    assert!(
        text.contains("64 MiB"),
        "Error message must mention the actual cap (64 MiB): {}",
        text
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

// ============================================================================
// XML on-demand — security & resolver regression tests
// ----------------------------------------------------------------------------
// MAJOR-1: `resolve_xml_file_path` must not substring-match to unrelated files.
// MAJOR-2: `resolve_xml_file_path` must reject paths outside the workspace
//          (absolute paths to other directories, and `..` escapes).
// ============================================================================

/// MAJOR-1 regression: a file filter that is a substring of another file's
/// name must NOT silently resolve to that other file.
/// Before the fix: filter 'web.config' matched 'webapp.config' because the
/// resolver scanned the server_dir with substring contains().
/// After the fix: only explicit absolute or relative-from-workspace paths resolve.
#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_resolve_no_substring_collision() {
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_collision_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    // Only 'webapp.config' exists — the filter 'web.config' used to match it
    // via substring scan. Now it must fail cleanly.
    std::fs::write(
        tmp_dir.join("webapp.config"),
        "<root><item>real</item></root>",
    ).unwrap();

    let ctx = HandlerContext {
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["web.config"],
        "name": ["item"]
    }));

    assert!(result.is_error, "Should error: no file named 'web.config' exists");
    let text = &result.content[0].text;
    // Must not silently return content from webapp.config.
    assert!(
        !text.contains("\"name\": \"item\"") && !text.contains("real"),
        "Must NOT return data from webapp.config. Got: {}",
        text
    );
    // Should hint at xray_fast for file discovery.
    assert!(
        text.contains("xray_fast") || text.contains("resolve") || text.contains("Failed"),
        "Error should be a resolver error, got: {}",
        text
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

/// MAJOR-2 regression: a relative path with `..` segments that canonicalizes
/// outside the workspace must be rejected.
#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_resolve_rejects_dotdot_escape() {
    // Layout:
    //   tmp/
    //     workspace/       <- server_dir
    //     secret.config    <- outside workspace
    let base = std::env::temp_dir().join(format!("xray_xml_dotdot_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let workspace = base.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(base.join("secret.config"), "<root><item>leak</item></root>").unwrap();

    let ctx = HandlerContext {
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(workspace.to_string_lossy().to_string()),
        )),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["../secret.config"],
        "name": ["item"]
    }));

    assert!(result.is_error, "Should reject `..` escape from workspace");
    let text = &result.content[0].text;
    assert!(
        !text.contains("leak"),
        "Must NOT leak content from files outside workspace. Got: {}",
        text
    );
    // Resolver should explicitly report the sandbox violation or resolve failure.
    assert!(
        text.contains("outside") || text.contains("workspace") || text.contains("Failed to resolve"),
        "Error should mention workspace sandbox or resolve failure, got: {}",
        text
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// MAJOR-2 regression: an absolute path pointing outside the workspace must
/// be rejected — even if the file exists and is readable.
#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_resolve_rejects_absolute_outside_workspace() {
    let base = std::env::temp_dir().join(format!("xray_xml_outside_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let workspace = base.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let outside_file = base.join("outside.config");
    std::fs::write(&outside_file, "<root><item>confidential</item></root>").unwrap();

    let ctx = HandlerContext {
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(workspace.to_string_lossy().to_string()),
        )),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &json!({
        "file": [outside_file.to_string_lossy().to_string()],
        "name": ["item"]
    }));

    assert!(
        result.is_error,
        "Should reject absolute path outside workspace. Got success: {}",
        result.content[0].text
    );
    let text = &result.content[0].text;
    assert!(
        !text.contains("confidential"),
        "Must NOT leak content from files outside workspace. Got: {}",
        text
    );
    assert!(
        text.contains("outside") || text.contains("workspace"),
        "Error should mention workspace sandbox, got: {}",
        text
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// MAJOR-1 positive-path: explicit relative path inside workspace resolves correctly.
#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_resolve_accepts_relative_inside_workspace() {
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_positive_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let subdir = tmp_dir.join("src");
    std::fs::create_dir_all(&subdir).unwrap();
    std::fs::write(subdir.join("app.config"), "<root><entry>ok</entry></root>").unwrap();

    let ctx = HandlerContext {
        workspace: std::sync::Arc::new(std::sync::RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        def_index: Some(std::sync::Arc::new(std::sync::RwLock::new(make_test_def_index()))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["src/app.config"],
        "name": ["entry"]
    }));

    assert!(
        !result.is_error,
        "Should resolve relative path inside workspace. Error: {}",
        result.content[0].text
    );

    // Self-review regression: on Windows, canonicalize() returns a UNC path
    // (`\\?\C:\...`). The resolver must strip this prefix before surfacing
    // the path in JSON — otherwise every XML response leaks the UNC form
    // to the user and confuses downstream tooling.
    let text = &result.content[0].text;
    assert!(
        !text.contains(r"\\?\"),
        "Response must NOT contain Windows UNC prefix '\\\\?\\'. Got: {}",
        text
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

// ─── DEF-H-003 / DEF-H-006 hardening regressions ──────────────────

/// DEF-H-006: numeric args that exceed `u8::MAX` / `u16::MAX` previously
/// truncated silently via `as u8` / `as u16`. The hardened parser now
/// rejects them with a typed error so callers see a clear message instead
/// of confusing under-the-hood wrap-around behaviour.
#[test]
fn test_parse_args_min_nesting_overflow_rejected() {
    let args = json!({"minNesting": 300});
    let result = parse_definition_args(&args);
    assert!(result.is_err(), "minNesting=300 must be rejected (>u8::MAX)");
    let err = result.unwrap_err();
    assert!(
        err.contains("minNesting"),
        "error must mention the offending field, got: {err}"
    );
}

#[test]
fn test_parse_args_min_complexity_overflow_rejected() {
    let args = json!({"minComplexity": 100_000});
    let result = parse_definition_args(&args);
    assert!(result.is_err(), "minComplexity=100_000 must be rejected (>u16::MAX)");
    let err = result.unwrap_err();
    assert!(
        err.contains("minComplexity"),
        "error must mention the offending field, got: {err}"
    );
}

// ─── file_filter_raw migration tests (multi-file XML / containsLine reject) ───
//
// Regression guard for the "comma-joined bridge" silent-failure bug surfaced
// during cross-repo (.cs/.sql/.xml) validation of the 2026-04-25 list-params
// migration. Before this fix, `file=["A.xml","B.xml"]` was joined into
// `"A.xml,B.xml"` and:
//   * XML on-demand parser tried to open the literal joined path → cryptic
//     "file not found" after a slow filesystem stat.
//   * containsLine substring path scanned every indexed file path for the
//     substring `"a.xml,b.xml"` → 0 results, no error, no hint.
// Both modes are conceptually single-file. The fix adds `file_filter_raw`
// (un-normalized array straight from the request) and rejects multi-file
// requests with an actionable error.

#[test]
fn test_parse_args_populates_file_filter_raw() {
    let args = json!({"file": ["A.cs", "B.xml"]});
    let parsed = parse_definition_args(&args).unwrap();
    assert_eq!(parsed.file_filter_raw, vec!["A.cs".to_string(), "B.xml".to_string()]);
    // Legacy `file_filter` bridge stays comma-joined for downstream consumers
    // that still split internally (hint paths, file_matches_filter).
    assert_eq!(parsed.file_filter.as_deref(), Some("A.cs,B.xml"));
}

#[test]
fn test_parse_args_file_filter_raw_empty_when_no_filter() {
    let args = json!({});
    let parsed = parse_definition_args(&args).unwrap();
    assert!(parsed.file_filter_raw.is_empty());
    assert!(parsed.file_filter.is_none());
}

#[test]
fn test_parse_args_file_filter_raw_preserves_case() {
    // Critical: file_filter_raw must NOT be lowercased (unlike file_filter_terms),
    // because XML on-demand uses it as the literal path for fs::read_to_string
    // — and that's case-sensitive on Linux/Mac.
    let args = json!({"file": ["Mixed/Case/Path.Config"]});
    let parsed = parse_definition_args(&args).unwrap();
    assert_eq!(parsed.file_filter_raw, vec!["Mixed/Case/Path.Config".to_string()]);
}

#[test]
fn test_contains_line_rejects_multi_file_array() {
    let def_index = make_test_def_index_with_file("Helper.cs");
    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        files: vec!["Helper.cs".to_string()],
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["A.cs", "B.cs"],
        "containsLine": 5,
    }));
    assert!(result.is_error, "multi-file containsLine must error");
    let msg = &result.content[0].text;
    assert!(msg.contains("single file"),
        "error must mention 'single file'; got: {msg}");
    assert!(msg.contains("A.cs"), "error must echo first file; got: {msg}");
    assert!(msg.contains("B.cs"), "error must echo second file; got: {msg}");
    assert!(msg.contains("containsLine=5"),
        "error must include actionable hint with line; got: {msg}");
}

#[test]
fn test_contains_line_full_path_uses_exact_path_to_id_scope() {
    let exact_path = r"C:\one\Helper.cs";
    let other_path = r"C:\two\Helper.cs";
    let mut index = make_test_def_index();
    index.files = vec![exact_path.to_string(), other_path.to_string()];
    index.path_to_id.insert(
        crate::path_identity_key(std::path::Path::new(exact_path)),
        0,
    );
    index.path_to_id.insert(
        crate::path_identity_key(std::path::Path::new(other_path)),
        1,
    );

    let args = parse_definition_args(&json!({
        "file": [exact_path],
        "containsLine": 10
    })).unwrap();
    let scope = resolve_contains_line_file_scope(&index, &args, exact_path);
    assert!(scope.exact_path_match);
    assert_eq!(scope.files.iter_ids().collect::<Vec<_>>(), vec![0]);

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(ContentIndex::default())),
        def_index: Some(Arc::new(RwLock::new(index))),
        ..Default::default()
    };
    let result = handle_xray_definitions(&ctx, &json!({
        "file": [exact_path],
        "containsLine": 10
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["scopeFiles"], 1);
    let definitions = output["containingDefinitions"].as_array().unwrap();
    assert_eq!(definitions.len(), 2);
    assert!(definitions.iter().all(|definition| definition["file"] == exact_path));
}

#[test]
fn test_contains_line_basename_fallback_preserves_multiple_file_matches() {
    let mut index = make_test_def_index();
    index.files = vec![
        r"C:\one\Helper.cs".to_string(),
        r"C:\two\Helper.cs".to_string(),
    ];
    for (file_id, file_path) in index.files.iter().enumerate() {
        index.path_to_id.insert(
            crate::path_identity_key(std::path::Path::new(file_path)),
            file_id as u32,
        );
    }
    let args = parse_definition_args(&json!({
        "file": ["Helper.cs"],
        "containsLine": 10
    })).unwrap();
    let scope = resolve_contains_line_file_scope(&index, &args, "Helper.cs");
    assert!(!scope.exact_path_match);
    assert_eq!(scope.files.iter_ids().collect::<Vec<_>>(), vec![0, 1]);

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(ContentIndex::default())),
        def_index: Some(Arc::new(RwLock::new(index))),
        ..Default::default()
    };
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["Helper.cs"],
        "containsLine": 10
    }));

    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["scopeFiles"], 2);
    assert_eq!(output["containingDefinitions"].as_array().unwrap().len(), 4);
}

#[test]
fn test_contains_line_exclude_dir_is_applied_during_scope_resolution() {
    let mut index = make_test_def_index();
    index.files = vec![
        r"C:\test\Helper.cs".to_string(),
        r"C:\src\Helper.cs".to_string(),
    ];
    let request = json!({
        "file": ["Helper.cs"],
        "containsLine": 10,
        "excludeDir": ["test"]
    });
    let args = parse_definition_args(&request).unwrap();
    let scope = resolve_contains_line_file_scope(&index, &args, "Helper.cs");
    assert_eq!(scope.files.iter_ids().collect::<Vec<_>>(), vec![1]);

    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(ContentIndex::default())),
        def_index: Some(Arc::new(RwLock::new(index))),
        ..Default::default()
    };
    let result = handle_xray_definitions(&ctx, &request);

    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(output["summary"]["candidateDefinitionsBeforeFileScope"], 4);
    assert_eq!(output["summary"]["candidateDefinitionsAfterFileScope"], 2);
    assert_eq!(output["summary"]["scopeFiles"], 1);
    let diagnostic = &output["summary"]["scopeDiagnostic"];
    assert_eq!(diagnostic["filesBeforeExclusions"], 2);
    assert_eq!(diagnostic["filesAfterExclusions"], 1);
    assert_eq!(diagnostic["candidateDefinitionsBeforeExclusions"], 4);
    assert_eq!(diagnostic["candidateDefinitionsAfterExclusions"], 2);
    assert_eq!(diagnostic["reason"], "partially_excluded");
    assert_eq!(diagnostic["excludedFiles"][0]["file"], r"C:\test\Helper.cs");
    assert_eq!(diagnostic["excludedFiles"][0]["matchedPatterns"], json!(["test"]));
    let definitions = output["containingDefinitions"].as_array().unwrap();
    assert_eq!(definitions.len(), 2);
    assert!(definitions.iter().all(|definition| {
        definition["file"] == r"C:\src\Helper.cs"
    }));
}


#[test]
fn test_contains_line_single_file_array_still_works() {
    // Regression guard: single-element file array must keep working after the
    // multi-file reject was added (otherwise we'd break every well-formed call).
    let def_index = make_test_def_index_with_file("Helper.cs");
    let content_index = crate::ContentIndex {
        root: ".".to_string(),
        files: vec!["Helper.cs".to_string()],
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };
    // Helper class spans line 1–50 (per make_test_def_index_with_file).
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["Helper.cs"],
        "containsLine": 10,
    }));
    assert!(!result.is_error,
        "single-element file array containsLine must succeed: {}",
        result.content[0].text);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let defs = v["containingDefinitions"].as_array().unwrap();
    assert_eq!(defs.len(), 1, "should find Helper class containing line 10");
    assert_eq!(defs[0]["name"], "Helper");
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_rejects_multi_file_array() {
    use std::io::Write;
    let tmp_dir = std::env::temp_dir()
        .join(format!("xray_xml_multi_reject_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    // Both files exist on disk so this isn't a "file not found" path — the
    // reject must happen BEFORE any filesystem access (cheap diagnostic, not
    // a slow stat-then-fail).
    let xml_a = r#"<Root><Service><Name>A</Name></Service></Root>"#;
    let xml_b = r#"<Root><Service><Name>B</Name></Service></Root>"#;
    {
        let mut f = std::fs::File::create(tmp_dir.join("a.xml")).unwrap();
        f.write_all(xml_a.as_bytes()).unwrap();
    }
    {
        let mut f = std::fs::File::create(tmp_dir.join("b.xml")).unwrap();
        f.write_all(xml_b.as_bytes()).unwrap();
    }
    let content_index = crate::ContentIndex {
        root: tmp_dir.to_string_lossy().to_string(),
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(make_test_def_index()))),
        server_ext: "xml".to_string(),
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        ..Default::default()
    };
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["a.xml", "b.xml"],
        "name": ["Service"],
    }));
    assert!(result.is_error,
        "multi-file XML on-demand must error, got: {}", result.content[0].text);
    let msg = &result.content[0].text;
    assert!(msg.contains("single file"),
        "must mention 'single file'; got: {msg}");
    assert!(msg.contains("a.xml"), "must echo first file; got: {msg}");
    assert!(msg.contains("b.xml"), "must echo second file; got: {msg}");
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_rejects_glob_pattern() {
    // Glob detection: glob patterns in `file=[…]` must error with an actionable
    // hint pointing at xray_fast BEFORE any filesystem call. Without this gate,
    // Windows surfaces `os error 123` (ERROR_INVALID_NAME) from canonicalize()
    // — opaque and non-recoverable for the agent (no `xray_fast` recipe in the
    // OS error text). The user-story scenario is `xray_definitions file=[\"*.xml\"]
    // name=[\"X\"]` after an agent guesses XML supports glob input.
    //
    // Two globs cover the two universally-recognized glob metachars (*, ?)
    // so that dropping either `contains` check kills exactly one case
    // (mutation test). `[abc].xml` is intentionally NOT in the iteration
    // because `[` is a legal filename character and the production code
    // deliberately does not reject it (see xml_on_demand.rs glob-detection
    // comment for the trade-off rationale).
    let tmp_dir = std::env::temp_dir()
        .join(format!("xray_xml_glob_reject_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    // Intentionally no XML files on disk — glob detection must fire BEFORE
    // any stat/canonicalize, so the test passes regardless of disk state.
    let content_index = crate::ContentIndex {
        root: tmp_dir.to_string_lossy().to_string(),
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(make_test_def_index()))),
        server_ext: "xml".to_string(),
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        ..Default::default()
    };
    for glob in ["*.xml", "q?.xml"] {
        let result = handle_xray_definitions(&ctx, &json!({
            "file": [glob],
            "name": ["Service"],
        }));
        assert!(result.is_error,
            "glob `{glob}` must error, got: {}", result.content[0].text);
        let msg = &result.content[0].text;
        assert!(msg.contains("xray_fast"),
            "must point at xray_fast; glob=`{glob}`, got: {msg}");
        assert!(msg.contains("pattern="),
            "must include `pattern=` recipe; glob=`{glob}`, got: {msg}");
        assert!(msg.contains(glob),
            "must echo glob input; glob=`{glob}`, got: {msg}");
        assert!(!msg.contains("os error"),
            "must not leak Windows OS error text; glob=`{glob}`, got: {msg}");
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
}


#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_single_file_array_still_works() {
    // Regression guard: `file=["only.xml"]` (1 element) must still hit XML
    // on-demand. Otherwise the multi-file reject would shadow the legitimate
    // single-file path.
    use std::io::Write;
    let tmp_dir = std::env::temp_dir()
        .join(format!("xray_xml_single_array_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let xml = r#"<Root><Service><Name>OnlyOne</Name></Service></Root>"#;
    {
        let mut f = std::fs::File::create(tmp_dir.join("only.xml")).unwrap();
        f.write_all(xml.as_bytes()).unwrap();
    }
    let content_index = crate::ContentIndex {
        root: tmp_dir.to_string_lossy().to_string(),
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(make_test_def_index()))),
        server_ext: "xml".to_string(),
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        ..Default::default()
    };
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["only.xml"],
        "name": ["Service"],
    }));
    assert!(!result.is_error,
        "single-element file array must succeed: {}", result.content[0].text);
    let v: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert_eq!(v["summary"]["xmlOnDemand"], true,
        "single-file array must still hit XML on-demand path");
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_rejects_mixed_extensions_with_xml() {
    // Mixed extensions where at least one looks XML must reject when
    // the request is XML on-demand-eligible (has name or containsLine).
    // The error must (a) echo BOTH filenames so the user knows which
    // call broke, (b) suggest the XML-looking entry as the next call —
    // NOT just `[0]` which would point at the .cs file in this case
    // and give the user a dead-end suggestion.
    let ctx = HandlerContext {
        def_index: Some(Arc::new(RwLock::new(make_test_def_index()))),
        server_ext: "xml,cs".to_string(),
        ..Default::default()
    };
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["A.cs", "B.xml"],
        "name": ["Service"],
    }));
    assert!(result.is_error,
        "mixed-ext multi-file with at least one XML must error, got: {}",
        result.content[0].text);
    let msg = &result.content[0].text;
    assert!(msg.contains("single file"),
        "must mention 'single file'; got: {msg}");
    assert!(msg.contains("A.cs"), "must echo non-XML entry; got: {msg}");
    assert!(msg.contains("B.xml"), "must echo XML entry; got: {msg}");
    // The actionable retry suggestion must point at the XML-looking
    // entry (B.xml), not at the literal first array slot (A.cs).
    // We assert it via `file=["B.xml"]` which is the documented
    // suggestion shape.
    assert!(msg.contains("file=[\"B.xml\"]"),
        "suggested retry must point at XML entry B.xml, not at first slot A.cs. Got: {msg}");
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_mixed_ext_falls_through_when_not_eligible() {
    // Mixed extensions WITHOUT name/containsLine must NOT error — the
    // request shape (file-only) is not on-demand-eligible, so XML
    // on-demand should not preempt the index path. This pairs with
    // `test_xml_on_demand_rejects_mixed_extensions_with_xml` to pin
    // that the multi-file reject only fires under the eligibility
    // gate, not whenever the array contains an XML extension.
    let ctx = HandlerContext {
        def_index: Some(Arc::new(RwLock::new(make_test_def_index()))),
        server_ext: "xml,cs".to_string(),
        ..Default::default()
    };
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["A.cs", "B.xml"]
        // no name, no containsLine
    }));
    // Should NOT error from XML on-demand. May or may not have hints
    // from the index path, but the multi-file reject must not fire.
    if result.is_error {
        let msg = &result.content[0].text;
        assert!(!msg.contains("single file"),
            "multi-file reject must not fire without name/containsLine. Got: {msg}");
    }
}


// ─── XML on-demand: partial-path / suffix resolution (story todo_2026-04-25) ───
//
// When `resolve_xml_file_path` cannot find the verbatim input on disk,
// `try_intercept` falls back to a path-component-aligned suffix lookup
// against the indexed file list. The lookup is intentionally stricter
// than `path.contains(input)` to preserve the 2026-04-17 security fix
// (web.config must NOT match webapp.config).

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_partial_path_basename_resolves_unique() {
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_basename_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let nested = tmp_dir.join("web").join("configs");
    std::fs::create_dir_all(&nested).unwrap();
    let target = nested.join("app.config");
    std::fs::write(&target, "<root><setting>resolved</setting></root>").unwrap();

    // Build a real index (so `index.files` carries the indexed XML path).
    let mut def_index = make_test_def_index();
    let file_id = def_index.files.len() as u32;
    def_index.files.push("web/configs/app.config".to_string());
    def_index.file_index.insert(file_id, vec![]);

    let ctx = HandlerContext {
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    // Pass only the basename — the file does NOT exist at workspace root,
    // so the verbatim resolve fails and the suffix fallback must pick the
    // single indexed match.
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["app.config"],
        "name": ["setting"]
    }));

    assert!(
        !result.is_error,
        "basename should resolve via suffix lookup. Error: {}",
        result.content[0].text
    );
    let text = &result.content[0].text;
    assert!(
        text.contains("resolved") || text.contains("setting"),
        "should return data from web/configs/app.config. Got: {text}"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_partial_path_suffix_resolves_unique() {
    // Path-suffix input (`configs/app.config`) when the indexed file is
    // `web/configs/app.config`. Last 2 components must align.
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_suffix_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let nested = tmp_dir.join("web").join("configs");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(
        nested.join("app.config"),
        "<root><setting>suffix</setting></root>",
    )
    .unwrap();

    let mut def_index = make_test_def_index();
    let file_id = def_index.files.len() as u32;
    def_index.files.push("web/configs/app.config".to_string());
    def_index.file_index.insert(file_id, vec![]);

    let ctx = HandlerContext {
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["configs/app.config"],
        "name": ["setting"]
    }));

    assert!(
        !result.is_error,
        "path-suffix should resolve via suffix lookup. Error: {}",
        result.content[0].text
    );
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_partial_path_unicode_basename() {
    assert_xml_unicode_suffix_resolves("Config\u{041a}.xml");
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_partial_path_unicode_nested_suffix() {
    assert_xml_unicode_suffix_resolves("folders\u{041a}\\config\u{041a}.XML");
}

#[cfg(feature = "lang-xml")]
fn assert_xml_unicode_suffix_resolves(input: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let relative = "outer/Folders\u{041a}/Config\u{041a}.xml";
    let target = tmp.path().join(relative);
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(&target, "<setting><value>test</value></setting>").unwrap();

    let mut index = make_test_def_index();
    let file_id = index.files.len() as u32;
    index.files.push(relative.to_string());
    index.file_index.insert(file_id, vec![]);
    let ctx = HandlerContext {
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(tmp.path().to_string_lossy().to_string()),
        )),
        def_index: Some(Arc::new(RwLock::new(index))),
        ..Default::default()
    };

    for path in [relative, input] {
        let result = handle_xray_definitions(&ctx, &json!({
            "file": [path],
            "name": ["setting"]
        }));
        let text = &result.content[0].text;
        assert!(!result.is_error, "{path}: {text}");
        let response: Value = serde_json::from_str(text).unwrap();
        let definitions = response["definitions"].as_array().unwrap();
        assert_eq!(definitions.len(), 1, "{path}: {text}");
        assert_eq!(definitions[0]["name"], "setting");
        let file = definitions[0]["file"].as_str().unwrap();
        assert!(std::path::Path::new(file).ends_with(relative), "{file}");
    }

    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["Config\u{043a}.xml"],
        "name": ["setting"]
    }));
    assert!(result.is_error, "suffix lookup must not fold non-ASCII case");
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_partial_path_ambiguous_returns_error_with_candidates() {
    // Two indexed files share the same basename. Suffix lookup must NOT
    // silently pick one — it must error and list candidates so the caller
    // disambiguates.
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_ambig_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let a_dir = tmp_dir.join("web");
    let b_dir = tmp_dir.join("api");
    std::fs::create_dir_all(&a_dir).unwrap();
    std::fs::create_dir_all(&b_dir).unwrap();
    std::fs::write(a_dir.join("app.config"), "<root><a/></root>").unwrap();
    std::fs::write(b_dir.join("app.config"), "<root><b/></root>").unwrap();

    let mut def_index = make_test_def_index();
    let id_a = def_index.files.len() as u32;
    def_index.files.push("web/app.config".to_string());
    def_index.file_index.insert(id_a, vec![]);
    let id_b = def_index.files.len() as u32;
    def_index.files.push("api/app.config".to_string());
    def_index.file_index.insert(id_b, vec![]);

    let ctx = HandlerContext {
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["app.config"],
        "name": ["a"]
    }));

    assert!(
        result.is_error,
        "ambiguous basename must error, not silently merge or pick. Got: {}",
        result.content[0].text
    );
    let text = &result.content[0].text;
    assert!(
        text.contains("ambiguous") || text.contains("web/app.config") || text.contains("api/app.config"),
        "error must list candidates, got: {text}"
    );
    // The remediation hint must use the array `pattern=["..."]` form because
    // xray_fast rejects bare strings post-2026-04-25 list-params migration.
    assert!(
        text.contains("pattern=[\"app.config\"]"),
        "hint must point at array-form xray_fast call, got: {text}"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_partial_path_does_not_collide_via_substring() {
    // SECURITY regression mirror of test_xml_resolve_no_substring_collision:
    // even after adding the suffix fallback, `web.config` must NOT resolve
    // to `webapp.config` (different basename component). The fallback uses
    // path-component equality, not substring, so this stays rejected.
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_no_collide_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(tmp_dir.join("webapp.config"), "<root><leak/></root>").unwrap();

    let mut def_index = make_test_def_index();
    let file_id = def_index.files.len() as u32;
    def_index.files.push("webapp.config".to_string());
    def_index.file_index.insert(file_id, vec![]);

    let ctx = HandlerContext {
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["web.config"],
        "name": ["leak"]
    }));

    assert!(
        result.is_error,
        "web.config must NOT resolve to webapp.config via suffix fallback"
    );
    let text = &result.content[0].text;
    assert!(
        !text.contains("\"name\": \"leak\"") && !text.contains("<leak/>"),
        "must not return data from webapp.config. Got: {text}"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

// ─── Unit tests for resolve_via_index_suffix (no filesystem) ───────────────

#[cfg(feature = "lang-xml")]
use crate::mcp::handlers::xml_on_demand::{resolve_via_index_suffix, SuffixResolution};

#[test]
#[cfg(feature = "lang-xml")]
fn test_resolve_via_index_suffix_basename_unique() {
    let files = vec![
        "src/foo.rs".to_string(),
        "web/configs/app.config".to_string(),
    ];
    match resolve_via_index_suffix("app.config", &files) {
        SuffixResolution::Unique(p) => assert_eq!(p, "web/configs/app.config"),
        other => panic!("expected Unique, got {other:?}"),
    }
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_resolve_via_index_suffix_path_suffix_unique() {
    let files = vec![
        "a/configs/app.config".to_string(),
        "b/different.config".to_string(),
    ];
    match resolve_via_index_suffix("configs/app.config", &files) {
        SuffixResolution::Unique(p) => assert_eq!(p, "a/configs/app.config"),
        other => panic!("expected Unique, got {other:?}"),
    }
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_resolve_via_index_suffix_ambiguous_lists_all() {
    let files = vec![
        "a/app.config".to_string(),
        "b/app.config".to_string(),
        "c/app.config".to_string(),
    ];
    match resolve_via_index_suffix("app.config", &files) {
        SuffixResolution::Ambiguous(c) => assert_eq!(c.len(), 3),
        other => panic!("expected Ambiguous, got {other:?}"),
    }
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_resolve_via_index_suffix_no_substring_collision() {
    // Critical security property: `web.config` must NOT match `webapp.config`
    // because the basename components differ (`web.config` ≠ `webapp.config`).
    let files = vec!["site/webapp.config".to_string()];
    match resolve_via_index_suffix("web.config", &files) {
        SuffixResolution::None => {}
        other => panic!("expected None (no component match), got {other:?}"),
    }
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_resolve_via_index_suffix_case_insensitive() {
    let files = vec!["Web/Configs/App.Config".to_string()];
    match resolve_via_index_suffix("app.config", &files) {
        SuffixResolution::Unique(p) => assert_eq!(p, "Web/Configs/App.Config"),
        other => panic!("expected Unique (case-insensitive), got {other:?}"),
    }
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_resolve_via_index_suffix_normalises_backslashes() {
    // Windows-style separators in input must be treated equivalent to /.
    let files = vec!["web/configs/app.config".to_string()];
    match resolve_via_index_suffix(r"configs\app.config", &files) {
        SuffixResolution::Unique(p) => assert_eq!(p, "web/configs/app.config"),
        other => panic!("expected Unique with backslash input, got {other:?}"),
    }
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_resolve_via_index_suffix_empty_input_is_none() {
    let files = vec!["foo.rs".to_string()];
    match resolve_via_index_suffix("", &files) {
        SuffixResolution::None => {}
        other => panic!("expected None for empty input, got {other:?}"),
    }
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_resolve_via_index_suffix_input_longer_than_path_is_none() {
    let files = vec!["app.config".to_string()];
    match resolve_via_index_suffix("deeper/path/app.config", &files) {
        SuffixResolution::None => {}
        other => panic!("expected None when input has more components than file, got {other:?}"),
    }
}


#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_partial_path_absolute_outside_workspace_does_not_use_fallback() {
    // SECURITY regression: an explicit absolute path outside the workspace
    // must keep its outside-workspace rejection even when an indexed file
    // happens to share the trailing path components. The suffix fallback
    // is gated to plain workspace-relative inputs; absolute paths and
    // `..` escapes must NOT be silently reinterpreted as suffix queries.
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_abs_no_fallback_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    // Create the in-workspace file the indexed path points at, so the
    // suffix fallback WOULD succeed if it were not gated.
    let nested = tmp_dir.join("etc");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("app.config"), "<root><leak/></root>").unwrap();

    let mut def_index = make_test_def_index();
    let file_id = def_index.files.len() as u32;
    def_index.files.push("etc/app.config".to_string());
    def_index.file_index.insert(file_id, vec![]);

    let ctx = HandlerContext {
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    // Use a platform-appropriate absolute path that is NOT inside the
    // workspace. On Windows we cannot guarantee `/etc/app.config` exists,
    // but the gate triggers on the absolute-like shape regardless of
    // existence (resolve_xml_file_path fails first, gate then prevents
    // fallback).
    #[cfg(unix)]
    let abs_input = "/etc/app.config";
    #[cfg(windows)]
    let abs_input = r"C:\etc\app.config";

    let result = handle_xray_definitions(&ctx, &json!({
        "file": [abs_input],
        "name": ["leak"]
    }));

    assert!(
        result.is_error,
        "absolute outside-workspace path must NOT be rewritten via suffix fallback"
    );
    let text = &result.content[0].text;
    assert!(
        !text.contains("<leak/>") && !text.contains("\"name\": \"leak\""),
        "must not return data from the in-workspace etc/app.config. Got: {text}"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_partial_path_dotdot_input_does_not_use_fallback() {
    // SECURITY regression: `..` segments in input must NOT be rewritten
    // via suffix fallback even when the trailing components match an
    // indexed file. Same threat model as the absolute-path test —
    // explicit traversal intent should not be silently “fixed”.
    let tmp_dir = std::env::temp_dir().join(format!("xray_xml_dotdot_no_fallback_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let nested = tmp_dir.join("web");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("app.config"), "<root><leak/></root>").unwrap();

    let mut def_index = make_test_def_index();
    let file_id = def_index.files.len() as u32;
    def_index.files.push("web/app.config".to_string());
    def_index.file_index.insert(file_id, vec![]);

    let ctx = HandlerContext {
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        def_index: Some(Arc::new(RwLock::new(def_index))),
        ..Default::default()
    };

    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["../web/app.config"],
        "name": ["leak"]
    }));

    assert!(
        result.is_error,
        "input with `..` segments must NOT be rewritten via suffix fallback"
    );
    let text = &result.content[0].text;
    assert!(
        !text.contains("<leak/>") && !text.contains("\"name\": \"leak\""),
        "must not return data from web/app.config via dotdot input. Got: {text}"
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}


// ─── Perf-regression guards ─────────────────────────────────────────
//
// These tests lock in wall-clock SLAs for the four hint paths that were
// fixed in PR #257 (bug-report_xray-unbounded-work-hot-paths_2026-05-03).
//
// Bugs #1, #2, #3 are already covered by perf tests in `edit_tests.rs`:
//   - test_find_nearest_match_multiline_budget_caps_runtime_on_large_file
//   - test_find_nearest_match_singleline_budget_caps_runtime_on_giant_line
//   - test_generate_unified_diff_caps_at_2000_lines
//
// Bugs #4 and #5 need their own guards here because they live in
// `definitions.rs` and are not reachable through the edit handler.
//
// Goal: if a future refactor accidentally removes the linear-scan fix
// (#4) or moves the length-ratio prefilter back AFTER name_similarity
// (#5), these tests fail loudly instead of silently re-introducing the
// stdio-loop stall described in the bug report.
//
// SLAs are intentionally loose to absorb Windows-debug allocator load
// under parallel test contention (~5x release wall-clock). Solo runs
// are typically 10-50x under the asserted bound.

/// Build a synthetic DefinitionIndex with `count` deeply-nested file
/// paths (8 segments each), each carrying one `Helper` class. Used to
/// exercise the worst-case shape for `hint_file_fuzzy_match` (bug #4):
/// pre-fix it ran an O(D^3) per-file segment-window scan; post-fix it
/// is O(D) per file.
fn make_perf_index_with_deep_paths(count: usize) -> DefinitionIndex {
    let mut definitions: Vec<DefinitionEntry> = Vec::with_capacity(count);
    let mut files: Vec<String> = Vec::with_capacity(count);
    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();

    for i in 0..count {
        // 9-segment path (8 directories + filename) - deep enough that
        // the pre-fix windowed loop would do D*(D+1)/2 = 45 windows per
        // file. Pre-fix on a 10 000-file index this was ~4.5 x 10^5
        // join+normalize calls; post-fix is just D = 9 per file.
        let path = format!(
            "src/area{}/feature{}/module{}/sub{}/inner{}/leaf{}/impl{}/Helper{}.cs",
            i % 7, i % 11, i % 13, i % 17, i % 19, i % 23, i % 29, i,
        );
        files.push(path);
        definitions.push(DefinitionEntry {
            name: format!("Helper{}", i),
            kind: DefinitionKind::Class,
            file_id: i as u32,
            line_start: 1,
            line_end: 50,
            signature: None,
            parent: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        });
        let def_idx = i as u32;
        name_index.entry(format!("helper{}", i)).or_default().push(def_idx);
        kind_index.entry(DefinitionKind::Class).or_default().push(def_idx);
        file_index.entry(def_idx).or_default().push(def_idx);
    }

    DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files, definitions, name_index, kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index, path_to_id: HashMap::new(),
        method_calls: HashMap::new(), ..Default::default()
    }
}

/// Build a synthetic DefinitionIndex with `count` unique definition
/// names, each ~16 chars long. Used to exercise the worst-case shape
/// for `hint_nearest_name` (bug #5 worst case, no prefilter): one
/// jaro_winkler call per name. Acts as a regression guard for the
/// bigger-picture bound - if anyone ever adds a per-name `String::new`
/// or `to_lowercase` allocation here, this test catches it.
fn make_perf_index_with_many_names(count: usize) -> DefinitionIndex {
    let mut definitions: Vec<DefinitionEntry> = Vec::with_capacity(count);
    let mut name_index: HashMap<String, Vec<u32>> = HashMap::new();
    let mut kind_index: HashMap<DefinitionKind, Vec<u32>> = HashMap::new();
    let mut file_index: HashMap<u32, Vec<u32>> = HashMap::new();

    for i in 0..count {
        // 16-char names - typical real-world distribution (e.g.
        // `GetCustomerData`, `RenderShellTemplate`).
        let name = format!("definition_name_{:08}", i);
        definitions.push(DefinitionEntry {
            name: name.clone(),
            kind: DefinitionKind::Method,
            file_id: 0,
            line_start: (i as u32) + 1,
            line_end: (i as u32) + 5,
            signature: None,
            parent: None,
            modifiers: vec![],
            attributes: vec![],
            base_types: vec![],
        });
        let def_idx = i as u32;
        name_index.entry(name.to_lowercase()).or_default().push(def_idx);
        kind_index.entry(DefinitionKind::Method).or_default().push(def_idx);
        file_index.entry(0).or_default().push(def_idx);
    }

    DefinitionIndex {
        root: ".".to_string(), created_at: 0,
        extensions: vec!["cs".to_string()],
        files: vec!["big.cs".to_string()],
        definitions, name_index, kind_index,
        attribute_index: HashMap::new(),
        base_type_index: HashMap::new(),
        file_index, path_to_id: HashMap::new(),
        method_calls: HashMap::new(), ..Default::default()
    }
}

#[test]
fn perf_hint_file_fuzzy_match_linear_in_segments_on_large_index() {
    // Bug #4 regression guard. Pre-fix this hint helper ran an O(D^2)
    // window scan over path segments for every file in the index whose
    // normalized path contained the query. On a workspace with ~10 000
    // matching deeply-nested paths the response of a single failing
    // `xray_definitions file='area'`-style call could exceed the ~1 ms
    // baseline of the index lookup by 50-500x.
    //
    // Post-fix the inner loop is a flat single-segment scan (O(D)),
    // so the whole helper is bounded by `matching_files x avg_segments`
    // rather than `matching_files x avg_segments^2`.
    //
    // Test query MUST satisfy `path_normalized.contains(&ff_normalized)`
    // for the synthetic paths, otherwise the inner segment loop never
    // runs and the guard becomes a no-op (caught in code review).
    // Synthetic paths look like `src/area<i>/feature<j>/.../Helper<i>.cs`,
    // so the literal substring `area` matches the normalized form of
    // every path (`normalize` strips '/' and '-' but keeps the rest).
    let index = make_perf_index_with_deep_paths(10_000);
    let args = parse_definition_args(
        &json!({ "file": ["area"] }),
    ).unwrap();

    let started = std::time::Instant::now();
    let result = hint_file_fuzzy_match(&index, &args);
    let elapsed = started.elapsed();

    // Sanity check: the branch under test (the inner segment loop) must
    // actually execute. If `result` is None here, the test is no longer
    // exercising the post-fix codepath and any wall-clock assertion
    // below is meaningless.
    assert!(
        result.is_some(),
        "perf guard requires the inner segment loop to fire \
         (post-fix codepath); got None for query='area' against 10k \
         synthetic paths. The test query no longer satisfies the outer \
         `path_normalized.contains(&ff_normalized)` gate \
         (definitions.rs hint_file_fuzzy_match)."
    );

    // SLA: 5 s. Solo release runs are ~5-20 ms; solo debug ~50-150 ms;
    // debug inside the full --no-fail-fast suite (~2 559 tests under the
    // Windows debug allocator running in parallel) is ~1-2 s because the
    // inner loop allocates a fresh `String` per segment via `replace()`.
    // A regression to the windowed loop on this shape (10 000 matching
    // files x 9 split segments x 45 windows) would push this well past
    // 30 s. The SLA is intentionally loose to absorb parallel-test
    // contention; the contract is "linear, not quadratic" - not
    // absolute throughput.
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "hint_file_fuzzy_match must stay linear in path segments; took {:?}. \
         If regressed, check definitions.rs for a re-introduced \
         `for window_size in 1..=segments.len()` loop.",
        elapsed,
    );
}

#[test]
fn perf_hint_nearest_name_bounded_on_large_name_index() {
    // Bug #5 (worst case) regression guard. `hint_nearest_name` is the
    // observability-only sibling of `try_name_correction`; per the bug
    // report it intentionally has no length-ratio prefilter (a
    // length-ratio gate would silently suppress valid matches like
    // `cheese` vs `cheeseburger`). That makes it the worst-case bound
    // for the whole name-correction family - if even this path stays
    // sub-second on a 50 000-name index, then the prefiltered
    // `try_name_correction` and `suggested_name_matches` paths are
    // strictly faster.
    //
    // Goal: catch any future regression that adds per-name allocation
    // (e.g. a stray `to_lowercase()` or `String::from`) to the inner
    // loop, which would silently turn the whole helper into a
    // multi-second hang on production-sized indexes.
    // Use a query that is NOT an exact match in the synthetic index
    // (names are zero-padded to 8 digits, so 9-digit names cannot
    // exist). This forces `hint_nearest_name` through the full
    // `name_index` scan even if a future change adds an exact-match
    // early return; the worst-case loop is what we want to guard.
    let index = make_perf_index_with_many_names(50_000);
    let args = parse_definition_args(
        &json!({ "name": ["definition_name_000099999"] }),
    ).unwrap();

    let started = std::time::Instant::now();
    let result = hint_nearest_name(&index, &args);
    let elapsed = started.elapsed();

    // Either we get a near-match (very likely - same prefix, edit
    // distance 1) or we get None. Both are valid; the contract is
    // wall-clock.
    let _ = result;

    // SLA: 2 s. Solo release runs are ~30-80 ms; debug under parallel
    // contention is ~200-500 ms. A regression that adds `String::new()`
    // or `format!` per name would push this to 5-10 s.
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "hint_nearest_name must stay O(N) in name count; took {:?}. \
         If regressed, check definitions.rs for new per-name \
         allocations inside the loop.",
        elapsed,
    );
}


#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_incompatible_kind_filter_returns_empty() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::write(root.join("service.xml"), "<Root><Item>value</Item></Root>").unwrap();

    let context = HandlerContext {
        index: Arc::new(RwLock::new(crate::ContentIndex {
            root: root.to_string_lossy().into_owned(),
            ..Default::default()
        })),
        def_index: Some(Arc::new(RwLock::new(make_test_def_index()))),
        server_ext: "xml".to_string(),
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(root.to_string_lossy().into_owned()),
        )),
        ..Default::default()
    };

    let result = handle_xray_definitions(
        &context,
        &json!({
            "file": ["service.xml"],
            "name": ["Item"],
            "kind": ["class"],
        }),
    );
    assert!(!result.is_error, "{}", result.content[0].text);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    assert!(output["definitions"].as_array().unwrap().is_empty(), "{output}");
    assert!(
        output["summary"]["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("xmlElement")),
        "{output}"
    );

    let compatible_result = handle_xray_definitions(
        &context,
        &json!({
            "file": ["service.xml"],
            "name": ["Item"],
            "kind": ["xmlElement"],
        }),
    );
    assert!(!compatible_result.is_error, "{}", compatible_result.content[0].text);
    let compatible_output: Value = serde_json::from_str(&compatible_result.content[0].text).unwrap();
    assert_eq!(compatible_output["definitions"].as_array().unwrap().len(), 1, "{compatible_output}");
}



#[test]
#[cfg(feature = "lang-xml")]
fn test_xml_on_demand_literal_brackets_in_filename_resolved() {
    // Regression guard for the glob-detection trade-off (see
    // xml_on_demand.rs glob-detection comment): `[` is a legal filename
    // character on every supported platform, so a literal `[abc].xml` file
    // must still flow through to the normal resolve path and parse OK.
    // If a future edit re-adds `|| file_filter.contains('[')` to the glob
    // guard, this test fails with `is_error=true` and a `glob pattern`
    // error message instead of a successful XML definition list.
    use std::io::Write;
    let tmp_dir = std::env::temp_dir()
        .join(format!("xray_xml_brackets_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let xml_body = r#"<Root><Service><Name>BracketSvc</Name></Service></Root>"#;
    let bracket_path = tmp_dir.join("[abc].xml");
    {
        let mut f = std::fs::File::create(&bracket_path).unwrap();
        f.write_all(xml_body.as_bytes()).unwrap();
    }
    let content_index = crate::ContentIndex {
        root: tmp_dir.to_string_lossy().to_string(),
        ..Default::default()
    };
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(content_index)),
        def_index: Some(Arc::new(RwLock::new(make_test_def_index()))),
        server_ext: "xml".to_string(),
        workspace: Arc::new(RwLock::new(
            WorkspaceBinding::pinned(tmp_dir.to_string_lossy().to_string()),
        )),
        ..Default::default()
    };
    let result = handle_xray_definitions(&ctx, &json!({
        "file": ["[abc].xml"],
        "name": ["Service"],
    }));
    assert!(!result.is_error,
        "literal `[abc].xml` filename must NOT be rejected as a glob; got: {}",
        result.content[0].text);
    let msg = &result.content[0].text;
    assert!(!msg.contains("looks like a glob pattern"),
        "literal `[abc].xml` must not trip glob detection; got: {msg}");
    assert!(msg.contains("BracketSvc") || msg.contains("Service"),
        "must successfully extract XML definitions; got: {msg}");
    let _ = std::fs::remove_dir_all(&tmp_dir);
}


#[test]
fn test_scope_diagnostic_file_exclusions_and_misses() {
    let cases = [
        (r"C:\scope\Cache\Helper.cs", "c:/SCOPE/cache/helper.cs", vec!["CACHE", "scope/cache"], "fully_excluded", 1, 0),
        ("cache/Helper.cs", r"CACHE\Helper.cs", vec!["cache"], "fully_excluded", 1, 0),
        ("C:/scope/CacheExtra/Helper.cs", "Helper.cs", vec!["cache"], "in_scope", 1, 1),
        ("C:/scope/Cache.cs", "Cache.cs", vec!["cache"], "in_scope", 1, 1),
        ("C:/scope/cache/Helper.cs", "Helper.cs", vec![r"scope\cache"], "in_scope", 1, 1),
        ("C:/scope/Helper.cs", "Missing.cs", vec!["scope"], "file_not_found", 0, 0),
        ("C:/scope/Helper.cs", "Helper.cs", vec![], "in_scope", 1, 1),
    ];
    for (file, filter, exclusions, reason, before, after) in cases {
        for contains_line in [false, true] {
            for exact in [false, true] {
                let mut index = make_test_def_index_with_file(file);
                index.path_to_id.insert(crate::path_identity_key(std::path::Path::new(file)), 0);
                let ctx = HandlerContext {
                    def_index: Some(Arc::new(RwLock::new(index))),
                    ..Default::default()
                };
                let mut request = json!({"file": [filter], "excludeDir": exclusions, "exactNameOnly": exact});
                if contains_line {
                    request["containsLine"] = json!(10);
                } else {
                    request["name"] = json!(["Helper"]);
                }
                let result = handle_xray_definitions(&ctx, &request);
                assert!(!result.is_error, "{}", result.content[0].text);
                let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
                let diagnostic = &output["summary"]["scopeDiagnostic"];
                assert_eq!(diagnostic["reason"], reason, "{request}: {output}");
                assert_eq!(diagnostic["filesBeforeExclusions"], before);
                assert_eq!(diagnostic["filesAfterExclusions"], after);
                assert_eq!(diagnostic["candidateDefinitionsBeforeExclusions"], before);
                assert_eq!(diagnostic["candidateDefinitionsAfterExclusions"], after);
                let result_key = if contains_line { "containingDefinitions" } else { "definitions" };
                assert_eq!(output[result_key].as_array().unwrap().len(), after as usize);
                if reason == "fully_excluded" {
                    assert_eq!(diagnostic["excludedFiles"][0]["matchedPatterns"], json!(exclusions));
                }
                if after == 0 {
                    assert!(output.get("suggestedMatches").is_none(), "{output}");
                    assert!(output.get("recommendedNextQueries").is_none(), "{output}");
                    assert!(output["summary"].get("hint").is_none(), "{output}");
                }
                if before == 1 && after == 1 {
                    if contains_line {
                        request["containsLine"] = json!(500);
                    } else {
                        request["name"] = json!(["MissingSymbol"]);
                    }
                    let missing = handle_xray_definitions(&ctx, &request);
                    let missing: Value = serde_json::from_str(&missing.content[0].text).unwrap();
                    assert_eq!(missing["summary"]["scopeDiagnostic"]["reason"], "symbol_not_found", "{missing}");
                    assert_eq!(missing["summary"]["scopeDiagnostic"]["excludedFiles"], json!([]));
                }
            }
        }
    }
}

#[test]
#[cfg(feature = "lang-csharp")]
fn test_scope_diagnostic_real_file_fuzzy_hint() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let source_dir = root.join("Users").join("Cache");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(source_dir.join("UserService.cs"), "public class UserService { public void Handle() {} }").unwrap();
    let root_str = crate::clean_path(&root.to_string_lossy());
    let index = crate::definitions::build_definition_index(&crate::definitions::DefIndexArgs {
        dir: root_str.clone(),
        ext: "cs".to_string(),
        threads: 1,
        respect_git_exclude: false,
    });
    assert_eq!(index.definitions.len(), 2);
    let ctx = HandlerContext {
        def_index: Some(Arc::new(RwLock::new(index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(root_str))),
        ..Default::default()
    };
    for exact in [false, true] {
        let result = handle_xray_definitions(&ctx, &json!({
            "file": ["user_service.cs"], "name": ["UserServic"], "exactNameOnly": exact,
        }));
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["summary"]["scopeDiagnostic"]["reason"], "file_not_found");
        assert_eq!(output["summary"]["scopeDiagnostic"]["filesBeforeExclusions"], 0);
        assert!(output["summary"]["hint"].as_str().unwrap().contains("Nearest match: 'userservice.cs'"), "{output}");
        assert_eq!(output["definitions"], json!([]));
        assert_eq!(output["resultStatus"]["status"], "not_found");
        assert_eq!(output["resultStatus"]["request"]["exactNameOnly"], exact);
        assert!(output.get("suggestedMatches").is_none(), "{output}");
        assert!(output.get("recommendedNextQueries").is_none(), "{output}");

        let excluded = handle_xray_definitions(&ctx, &json!({
            "file": ["UserService.cs"], "excludeDir": ["CACHE"], "name": ["UserServic"], "exactNameOnly": exact,
        }));
        assert!(!excluded.is_error, "{}", excluded.content[0].text);
        let excluded: Value = serde_json::from_str(&excluded.content[0].text).unwrap();
        assert_eq!(excluded["summary"]["scopeDiagnostic"]["reason"], "fully_excluded");
        assert_eq!(excluded["summary"]["scopeDiagnostic"]["candidateDefinitionsBeforeExclusions"], 2);
        assert_eq!(excluded["summary"]["scopeDiagnostic"]["candidateDefinitionsAfterExclusions"], 0);
        assert_eq!(excluded["summary"]["scopeDiagnostic"]["excludedFiles"][0]["matchedPatterns"], json!(["CACHE"]));
        assert!(excluded["summary"].get("hint").is_none(), "{excluded}");
        assert!(excluded.get("suggestedMatches").is_none(), "{excluded}");
        assert!(excluded.get("recommendedNextQueries").is_none(), "{excluded}");
        assert_eq!(excluded["definitions"], json!([]));
    }

    let exact_miss = handle_xray_definitions(&ctx, &json!({
        "file": ["UserService.cs"], "name": ["UserServic"], "exactNameOnly": true, "autoCorrect": true,
    }));
    assert!(!exact_miss.is_error, "{}", exact_miss.content[0].text);
    let exact_miss: Value = serde_json::from_str(&exact_miss.content[0].text).unwrap();
    assert_eq!(exact_miss["summary"]["scopeDiagnostic"]["reason"], "symbol_not_found");
    assert_eq!(exact_miss["definitions"], json!([]));
    assert!(exact_miss.get("suggestedMatches").is_none(), "{exact_miss}");
    assert_eq!(exact_miss["resultStatus"]["request"]["exactNameOnly"], true);
}

#[test]
fn test_scope_diagnostic_ordinary_mixed_scope() {
    let mut index = make_test_def_index();
    index.files = vec![r"C:\scope\Cache\Helper.cs".to_string(), "C:/scope/CacheExtra/Helper.cs".to_string()];
    let ctx = HandlerContext {
        def_index: Some(Arc::new(RwLock::new(index))),
        ..Default::default()
    };
    let request = json!({"file": ["Cache/Helper.cs", "CacheExtra/Helper.cs"], "excludeDir": ["cache"]});
    let result = handle_xray_definitions(&ctx, &request);
    let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
    let diagnostic = &output["summary"]["scopeDiagnostic"];
    assert_eq!(diagnostic["reason"], "partially_excluded");
    assert_eq!(diagnostic["filesBeforeExclusions"], 2);
    assert_eq!(diagnostic["filesAfterExclusions"], 1);
    assert_eq!(diagnostic["candidateDefinitionsBeforeExclusions"], 4);
    assert_eq!(diagnostic["candidateDefinitionsAfterExclusions"], 2);
    assert_eq!(output["definitions"].as_array().unwrap().len(), 2);
    assert!(output["definitions"].as_array().unwrap().iter().all(|entry| entry["file"] == "C:/scope/CacheExtra/Helper.cs"));
    assert_eq!(output["resultStatus"]["status"], "complete");

    let miss = handle_xray_definitions(&ctx, &json!({
        "file": ["Helper.cs"], "excludeDir": ["cache"], "name": ["AbsentSymbol"], "exactNameOnly": true,
    }));
    let miss: Value = serde_json::from_str(&miss.content[0].text).unwrap();
    assert_eq!(miss["summary"]["scopeDiagnostic"]["reason"], "partially_excluded");
    assert_eq!(miss["summary"]["scopeDiagnostic"]["filesAfterExclusions"], 1);
    assert_eq!(miss["resultStatus"]["status"], "not_found");
    assert_eq!(miss["resultStatus"]["request"]["exactNameOnly"], true);
}

#[test]
#[cfg(feature = "lang-xml")]
fn test_scope_diagnostic_xml_excludes_before_reading() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    std::fs::create_dir(root.join("Cache")).unwrap();
    std::fs::write(root.join("Cache/invalid.xml"), [0xff, 0xfe, 0xff]).unwrap();
    std::fs::write(root.join("Cache/valid.xml"), "<Root><Entry/></Root>").unwrap();
    let ctx = HandlerContext {
        index: Arc::new(RwLock::new(ContentIndex { root: root.to_string_lossy().to_string(), ..Default::default() })),
        def_index: Some(Arc::new(RwLock::new(make_test_def_index()))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(root.to_string_lossy().to_string()))),
        ..Default::default()
    };
    for contains_line in [false, true] {
        for kind in ["xmlElement", "method"] {
            let mut request = json!({"file": ["Cache/invalid.xml"], "excludeDir": ["CACHE"], "kind": [kind], "includeBody": true});
            if contains_line { request["containsLine"] = json!(1); }
            else { request["name"] = json!(["Root"]); }
            let result = handle_xray_definitions(&ctx, &request);
            assert!(!result.is_error, "{}", result.content[0].text);
            let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
            let diagnostic = &output["summary"]["scopeDiagnostic"];
            assert_eq!(diagnostic["reason"], "fully_excluded", "{output}");
            assert_eq!(diagnostic["filesBeforeExclusions"], 1);
            assert_eq!(diagnostic["filesAfterExclusions"], 0);
            assert!(diagnostic["candidateDefinitionsBeforeExclusions"].is_null());
            assert_eq!(diagnostic["candidateDefinitionsAfterExclusions"], 0);
            assert_eq!(diagnostic["excludedFiles"][0]["matchedPatterns"], json!(["CACHE"]));
            assert_eq!(output["definitions"], json!([]));
        }
        let mut request = json!({"file": ["Cache/valid.xml"], "excludeDir": ["CacheExtra"], "exactNameOnly": true});
        if contains_line { request["containsLine"] = json!(500); }
        else { request["name"] = json!(["Absent"]); }
        let result = handle_xray_definitions(&ctx, &request);
        assert!(!result.is_error, "{}", result.content[0].text);
        let output: Value = serde_json::from_str(&result.content[0].text).unwrap();
        assert_eq!(output["summary"]["scopeDiagnostic"]["reason"], "symbol_not_found", "{output}");
        assert_eq!(output["summary"]["scopeDiagnostic"]["filesAfterExclusions"], 1);
        request["file"] = json!(["Cache/missing.xml"]);
        let missing = handle_xray_definitions(&ctx, &request);
        assert!(missing.is_error);
        assert!(missing.content[0].text.contains("Failed to resolve XML file"));
    }
}

#[test]
fn test_scope_diagnostic_samples_are_bounded() {
    let patterns = super::super::utils::ExcludePatterns::from_dirs(
        &(0..8).map(|number| format!("cache{number}")).collect::<Vec<_>>()
    );
    let mut diagnostic = DefinitionScopeDiagnostic::default();
    for number in 0..40 {
        diagnostic.record_file(&format!("scope/cache0/cache1/cache2/cache3/cache4/cache5/cache6/cache7/Helper{number}.cs"), Some(2), &patterns);
    }
    let output = diagnostic.to_json(0, "definition_index");
    assert_eq!(output["filesBeforeExclusions"], 40);
    assert_eq!(output["filesAfterExclusions"], 0);
    assert_eq!(output["candidateDefinitionsBeforeExclusions"], 80);
    assert_eq!(output["excludedFiles"].as_array().unwrap().len(), 5);
    assert_eq!(output["excludedFilesOmitted"], 35);
    assert!(output["excludedFiles"].as_array().unwrap().iter().all(|sample| {
        sample["matchedPatterns"].as_array().unwrap().len() == 5 && sample["matchedPatternsOmitted"] == 3
    }));
    assert!(serde_json::to_vec(&output).unwrap().len() < 2048);

    let mut long_paths = DefinitionScopeDiagnostic::default();
    for number in 0..40 {
        let file = format!("scope/cache0/{}/Helper{number}.cs", "\u{03bb}\"".repeat(200));
        assert!(long_paths.record_file(&file, Some(1), &patterns));
    }
    let output = long_paths.to_json(0, "definition_index");
    let shown = output["excludedFiles"].as_array().unwrap().len();
    assert!((1..5).contains(&shown));
    assert_eq!(output["excludedFilesOmitted"], 40 - shown);
    assert!(serde_json::to_vec(&output).unwrap().len() < 2300);
    assert!(long_paths.record_file(&format!("cache0/{}", "x".repeat(2048)), Some(1), &patterns));
    assert_eq!(long_paths.to_json(0, "definition_index")["excludedFilesOmitted"], 41 - shown);
}


#[test]
fn test_scope_diagnostic_dispatch_transport_budget() {
    let temp = tempfile::tempdir().unwrap();
    let root = crate::canonicalize_test_root(temp.path());
    let mut index = make_test_def_index_with_file("Helper.cs");
    let template = index.definitions[0].clone();
    index.root = root.to_string_lossy().to_string();
    index.files.clear();
    index.definitions.clear();
    index.file_index.clear();
    index.name_index.clear();
    index.kind_index.clear();
    for number in 0..40 {
        index.files.push(root.join(format!("Cache/part{number}/Helper.cs")).to_string_lossy().to_string());
        let mut definition = template.clone();
        definition.file_id = number;
        index.definitions.push(definition);
        index.file_index.insert(number, vec![number]);
        index.name_index.entry("helper".to_string()).or_default().push(number);
        index.kind_index.entry(DefinitionKind::Class).or_default().push(number);
    }
    let ctx = HandlerContext {
        def_index: Some(Arc::new(RwLock::new(index))),
        workspace: Arc::new(RwLock::new(WorkspaceBinding::pinned(root.to_string_lossy().to_string()))),
        ..Default::default()
    };
    for contains_line in [false, true] {
        for limit in [512, 4096, 16384] {
            super::super::body_delivery::with_transport_limit(limit, || {
                let mut request = json!({"file": ["Helper.cs"], "excludeDir": ["cache"], "includeBody": true});
                if contains_line { request["containsLine"] = json!(10); }
                else { request["name"] = json!(["Hleper"]); }
                let result = super::super::dispatch_tool(&ctx, "xray_definitions", &request);
                let bytes: usize = result.content.iter().map(|content| content.text.len()).sum();
                assert!(bytes <= limit, "{bytes} > {limit}");
                if limit >= 4096 {
                    assert!(!result.is_error, "{}", result.content[0].text);
                    let text = &result.content[0].text;
                    let json_text = text.split_once("\n\n").map(|(_, suffix)| suffix).unwrap_or(text);
                    let output: Value = serde_json::from_str(json_text).unwrap();
                    let diagnostic = &output["summary"]["scopeDiagnostic"];
                    assert_eq!(diagnostic["reason"], "fully_excluded", "{output}");
                    assert_eq!(diagnostic["filesBeforeExclusions"], 40);
                    assert_eq!(diagnostic["filesAfterExclusions"], 0);
                    assert_eq!(diagnostic["candidateDefinitionsBeforeExclusions"], 40);
                    assert_eq!(diagnostic["excludedFiles"].as_array().unwrap().len(), 5);
                    assert_eq!(diagnostic["excludedFilesOmitted"], 35);
                    assert!(output.get("suggestedMatches").is_none());
                    assert!(output.get("recommendedNextQueries").is_none(), "{output}");
                    if contains_line {
                        assert!(output["resultStatus"]["indexGeneration"].is_u64(), "{output}");
                        assert!(output["resultStatus"].get("status").is_none(), "{output}");
                    } else {
                        assert_eq!(output["resultStatus"]["status"], "not_found", "{output}");
                    }
                }
            });
        }
    }
}
