//! xray_callers handler: call tree building (up/down).

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::Instant;

use serde_json::{json, Value};

use crate::definitions::typescript_modules::{ImportKind, ImportResolution, ResolutionReason};

use crate::mcp::protocol::ToolCallResult;
use crate::ContentIndex;
use crate::definitions::{
    csharp_source_code_only, csharp_type_owner_name, CallSite, CallSiteKind,
    CSharpCallSiteShape, CSharpUsing,
    CSharpCallableRecord, CSharpParameterShape, CSharpReceiverForm, CSharpRefKind, CSharpStringId, CSharpTypeEvidence, DefinitionEntry,
    AngularTemplateSource, DefinitionIndex, DefinitionKind, StaticValue,
};

use super::HandlerContext;
use super::csharp_receiver_types::{CSharpExtensionFit, CSharpInheritance, CSharpReceiverTypes};
use super::advisory_hints::{interface_vias_caveat, interfaces_declaring_method, low_count_caveat};
use super::utils::{self, add_collection_accounting, build_result_status, count_tree_nodes, inject_body_into_obj, inject_branch_warning, inject_index_degraded, find_matching_tokens_for_term, json_to_string, name_similarity, read_enum_string_with_default, read_string};

/// Closed enum of accepted `direction` values for `xray_callers`.
///
/// Drift-guard: any addition here MUST be reflected in the matching downstream
/// branches in the handler bodies; the `test_all_directions_drift_guard`
/// unit test pins the slice contents.
pub(crate) const ALL_DIRECTIONS: &[&str] = &["up", "down"];

/// Account for every body read in a call tree, including nodes whose body was
/// omitted by the shared line budget and the optional root method.
fn compute_body_lines_from_tree(tree: &[Value], root_method: Option<&Value>) -> utils::BodyAccounting {
    fn walk(node: &Value, body: &mut utils::BodyAccounting) {
        body.add(node);
        for key in &["callers", "callees", "children"] {
            if let Some(children) = node.get(key).and_then(|v| v.as_array()) {
                for child in children {
                    walk(child, body);
                }
            }
        }
    }

    let mut body = utils::BodyAccounting::default();
    for node in tree {
        walk(node, &mut body);
    }
    if let Some(root) = root_method {
        walk(root, &mut body);
    }
    body
}

fn paginate_top_level_values(
    mut values: Vec<Value>,
    page_request: &utils::PageRequest,
    max_results: usize,
) -> (Vec<Value>, usize) {
    let total = values.len();
    let offset = page_request.offset.min(total);
    values.drain(..offset);
    if max_results > 0 && values.len() > max_results {
        values.truncate(max_results);
    }
    (values, total)
}

fn callers_evidence_level(include_body: bool, body_complete: bool, template_navigation: bool) -> &'static str {
    if include_body && body_complete {
        "full_body"
    } else if include_body {
        "truncated_body"
    } else if template_navigation {
        "template_index"
    } else {
        "ast_call_graph"
    }
}

#[allow(clippy::too_many_arguments)]
fn build_callers_result_status(
    shown_nodes: usize,
    total_nodes: usize,
    truncated: bool,
    per_level_dropped: usize,
    include_body: bool,
    body: &utils::BodyAccounting,
    production_only: bool,
    template_navigation: bool,
    semantic_incomplete: bool,
) -> Value {
    let body_complete = !include_body || (!body.line_cut && !body.unavailable && !body.unknown);
    let body_fragment = include_body && body.fragment;
    let graph_complete = !truncated && per_level_dropped == 0;
    let complete = graph_complete && body_complete && !semantic_incomplete;
    let status = if semantic_incomplete {
        "partial"
    } else if shown_nodes == 0 && graph_complete {
        "not_found"
    } else if complete {
        "complete"
    } else {
        "partial"
    };
    let mut reasons = Vec::new();
    if shown_nodes == 0 && graph_complete {
        reasons.push("no_call_graph_matches".to_string());
    }
    if truncated {
        reasons.push("max_total_nodes_limit".to_string());
    }
    if per_level_dropped > 0 {
        reasons.push("max_callers_per_level_limit".to_string());
    }
    if include_body && body.line_cut {
        reasons.push("body_line_budget".to_string());
    }
    if include_body && body.unavailable {
        reasons.push("body_source_unavailable".to_string());
    }
    if production_only {
        reasons.push("production_only_scope".to_string());
    }
    if semantic_incomplete {
        reasons.push("sql_routine_call_graph_best_effort".to_string());
    }

    let mut result_status = build_result_status(
        status,
        complete,
        complete && !body_fragment,
        false,
        callers_evidence_level(include_body, body_complete && !body_fragment, template_navigation),
        reasons,
    );
    let shown = if include_body {
        json!({ "nodes": shown_nodes, "bodyLines": body.shown })
    } else {
        json!({ "nodes": shown_nodes })
    };
    let total = if include_body && !body.unknown {
        json!({ "nodes": total_nodes, "bodyLines": body.requested })
    } else {
        json!({ "nodes": total_nodes })
    };
    add_collection_accounting(&mut result_status, shown, total);
    result_status["totalKnown"] = json!(graph_complete && !semantic_incomplete && !(include_body && body.unknown));
    result_status["scope"] = json!({
        "productionOnly": production_only,
        "includesTests": !production_only,
        "builtInExcludes": if production_only { json!(["test files", "test methods"]) } else { Value::Array(Vec::new()) },
    });
    result_status
}

fn unresolved_call_scope(
    direction: &str,
    unresolved_reasons: &std::collections::BTreeMap<String, usize>,
) -> &'static str {
    if direction == "up" && (unresolved_reasons.contains_key("unexpanded_rust_macro")
        || unresolved_reasons.contains_key("rust_call_analysis_limit")
        || unresolved_reasons.contains_key("unindexed_rust_nested_callable"))
    {
        "eligibleRustCallersAndTraversedGraph"
    } else if direction == "up" && unresolved_reasons.keys().any(|reason| reason.starts_with("typescript_")) {
        "matchingTypeScriptImportsAndTraversedGraph"
    } else {
        "traversedGraph"
    }
}

fn attach_unresolved_call_status(
    output: &mut Value,
    result_status: &mut Value,
    unresolved_reasons: &std::collections::BTreeMap<String, usize>,
) {
    if unresolved_reasons.is_empty() {
        return;
    }
    let total: usize = unresolved_reasons.values().sum();
    output["summary"]["unresolvedCallSites"] = json!(total);
    output["summary"]["unresolvedCallReasons"] = json!(unresolved_reasons);
    let direction = output["query"]["direction"].as_str().unwrap_or("");
    let scope = unresolved_call_scope(direction, unresolved_reasons);
    output["summary"]["unresolvedCallSitesScope"] = json!(scope);

    result_status["status"] = json!("partial");
    result_status["complete"] = json!(false);
    result_status["safeForExactSemantics"] = json!(false);
    result_status["safeForExhaustiveClaims"] = json!(false);
    result_status["totalKnown"] = json!(false);
    if let Some(reasons) = result_status["reasons"].as_array_mut() {
        for reason in unresolved_reasons.keys() {
            if !reasons.iter().any(|existing| existing == reason) {
                reasons.push(json!(reason));
            }
        }
    }
    if !result_status["resolutionCompleteness"].is_object() {
        result_status["resolutionCompleteness"] = json!({});
    }
    let resolution = result_status["resolutionCompleteness"]
        .as_object_mut()
        .expect("resolution completeness must be an object");
    resolution.insert("exact".to_string(), json!(false));
    resolution.insert("allCallsResolved".to_string(), json!(false));
    resolution.insert("allStaticTargetsUnique".to_string(), json!(false));
}

fn append_typescript_diagnostics(
    output: &mut Value,
    index: &DefinitionIndex,
    sites: &HashSet<(u32, usize)>,
) {
    if sites.is_empty() || index.typescript_inputs.is_empty() { return; }
    let graph = index.typescript_import_graph();
    let mut items: Vec<_> = sites.iter().filter_map(|&(caller, ordinal)| {
        let ImportResolution::Partial { reason, candidates, total_candidates, .. } =
            graph.by_site.get(&(caller, ordinal))?.as_ref() else { return None };
        let call = index.method_calls.get(&caller)?.get(ordinal)?;
        let (binding, member) = call.call_kind.typescript_import()?;
        let fact = index.typescript_import_fact(caller, binding)?;
        let file = &index.files[index.definitions[caller as usize].file_id as usize];
        Some((file, call.line, ordinal, fact, member, call, reason, candidates, total_candidates))
    }).collect();
    if items.is_empty() { return; }
    items.sort_unstable_by_key(|&(file, line, ordinal, fact, _, _, _, _, _)| {
        (file, line, ordinal, &fact.module, &fact.name)
    });
    let total = items.len();
    let items: Vec<_> = items.into_iter().take(16).map(|(file, line, _, fact, member, call, reason, candidates, total_candidates)| {
        let mut item = json!({
            "file": typescript_relative_path(index, file),
            "line": line,
            "module": fact.module,
            "importedName": if member { &call.method_name } else { &fact.name },
            "resolution": {
                "status": if *reason == ResolutionReason::Ambiguous { "ambiguous" } else { "unresolved" },
                "reason": reason.code(),
                "candidates": candidates,
                "totalCandidates": total_candidates,
                "candidatesTruncated": candidates.len() < *total_candidates,
            },
        });
        if let Some(column) = call.call_kind.jsx_column() {
            item["kind"] = json!("typescriptJsx");
            item["column"] = json!(column);
        }
        item
    }).collect();
    output["typescriptModuleDiagnostics"] = json!({
        "items": items, "total": total, "truncated": items.len() < total,
    });
}

const MAX_JSX_SITES_PER_EDGE: usize = 16;

fn append_jsx_call_site(node: &mut Value, file: &str, line: u32, column: u32) {
    let sites = node.as_object_mut().expect("call graph node must be an object")
        .entry("jsxCallSites").or_insert_with(|| json!([]))
        .as_array_mut().expect("JSX sites must be an array");
    if sites.len() < MAX_JSX_SITES_PER_EDGE {
        sites.push(json!({"kind": "typescriptJsx", "file": file, "line": line, "column": column}));
    } else {
        node["jsxCallSitesTruncated"] = json!(true);
    }
}

fn typescript_relative_path(index: &DefinitionIndex, file: &str) -> String {
    let path = Path::new(file);
    let root = Path::new(&index.root);
    if let Ok(relative) = path.strip_prefix(root) {
        return relative.to_string_lossy().replace('\\', "/");
    }
    let key = crate::path_identity_key(path);
    let root_key = crate::path_identity_key(root);
    key.strip_prefix(root_key).unwrap_or(path).to_string_lossy().replace('\\', "/")
}


fn page_omits_items(
    page_request: &utils::PageRequest,
    returned: usize,
    total: usize,
) -> bool {
    total > 0
        && (page_request.offset > 0
            || page_request.offset.saturating_add(returned) < total)
}

fn add_result_status_reason(result_status: &mut Value, reason: &str) {
    if let Some(reasons) = result_status["reasons"].as_array_mut()
        && !reasons.iter().any(|entry| entry.as_str() == Some(reason))
    {
        reasons.push(json!(reason));
    }
}

fn attach_traversal_page_status(
    result_status: &mut Value,
    unit: &str,
    page_request: &utils::PageRequest,
    returned: usize,
    total: usize,
    omitted_nodes_lower_bound: usize,
    impact_analysis: bool,
) {
    utils::attach_page_status(result_status, unit, page_request, returned, total);
    if !page_omits_items(page_request, returned, total) {
        return;
    }

    result_status["totalKnown"] = json!(false);
    result_status["page"]["totalKnown"] = json!(false);
    if omitted_nodes_lower_bound > 0 {
        let total_nodes = result_status["total"]["nodes"].as_u64().unwrap_or(0);
        let omitted_nodes = result_status["omitted"]["nodes"].as_u64().unwrap_or(0);
        result_status["total"]["nodes"] =
            json!(total_nodes.saturating_add(omitted_nodes_lower_bound as u64));
        result_status["omitted"]["nodes"] =
            json!(omitted_nodes.saturating_add(omitted_nodes_lower_bound as u64));
    }
    if page_request.offset >= total {
        if let Some(reasons) = result_status["reasons"].as_array_mut() {
            reasons.retain(|reason| reason.as_str() != Some("no_call_graph_matches"));
        }
        add_result_status_reason(result_status, "offset_out_of_range");
    }
    if impact_analysis {
        add_result_status_reason(result_status, "impact_analysis_page_scoped");
    }
}


/// Exact test attribute names after normalizing qualifiers, suffixes, and arguments.
const TEST_ATTRIBUTE_NAMES: &[&str] = &[
    "test",
    "testcase",
    "testcasesource",
    "fact",
    "skippablefact",
    "theory",
    "skippabletheory",
    "testmethod",
    "datatestmethod",
    "uitestmethod",
    "testinitialize",
    "testcleanup",
    "testfixturesetup",
    "testfixtureteardown",
    "rstest",
    "test_case",
    "wasm_bindgen_test",
    "traced_test",
    "test_context",
    "proptest",
    "quickcheck",
];

/// File name patterns (lowercase) that indicate TypeScript/JavaScript test files.
/// Used as a heuristic since describe()/it() are call expressions, not decorators.
const TEST_FILE_PATTERNS: &[&str] = &[
    ".spec.ts", ".test.ts", ".spec.tsx", ".test.tsx",
    ".spec.js", ".test.js",
];

fn is_test_attribute(attr: &str) -> bool {
    if let Some((name, arguments)) = attr.split_once('(')
        && name.trim() == "cfg"
    {
        let arguments = arguments.strip_suffix(')').unwrap_or(arguments).trim();
        if arguments == "test" {
            return true;
        }
        let compact: String = arguments.chars()
            .filter(|character| !character.is_whitespace())
            .collect();
        if ["all(", "any("].into_iter().any(|prefix| {
            compact.strip_prefix(prefix)
                .and_then(|value| value.strip_suffix(')'))
                .is_some_and(|value| value.split(',').any(|term| term == "test"))
        }) {
            return true;
        }
    }

    let qualified_name = attr.split('(').next().unwrap_or(attr).trim();
    let name = qualified_name
        .split('<').next().unwrap_or(qualified_name)
        .rsplit(['.', ':'])
        .find(|part| !part.is_empty())
        .unwrap_or(qualified_name)
        .to_ascii_lowercase();
    let name = name.strip_suffix("attribute").unwrap_or(&name);
    TEST_ATTRIBUTE_NAMES.contains(&name)
}

/// Check framework attributes and TypeScript/JavaScript test-file suffixes.
fn is_test_method(def: &DefinitionEntry, file_path: &str) -> bool {
    if def.attributes.iter().any(|attr| is_test_attribute(attr)) {
        return true;
    }

    let file_lower = file_path.to_lowercase();
    for pattern in TEST_FILE_PATTERNS {
        if file_lower.ends_with(pattern) {
            return true;
        }
    }

    false
}


fn excluded_from_production(definition: &DefinitionEntry, file_path: &str) -> bool {
    is_test_file(file_path) || is_test_method(definition, file_path)
}

/// Check if a file path indicates a test file.
/// Covers: Rust `_tests.rs`, TypeScript/JavaScript `.spec.ts`/`.test.ts`,
/// and directory conventions (`/tests/`, `/test/`).
fn is_test_file(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.contains("_tests.")
        || lower.contains(".test.")
        || lower.contains(".spec.")
        || lower.contains("/tests/")
        || lower.contains("\\tests\\")
        || lower.contains("/test/")
        || lower.contains("\\test\\")
}

/// Popularity proxy: total posting line count for a method name across all files.
/// O(1) HashMap lookup. Used as a secondary sort key to prioritize more-referenced
/// callers within the same group (test vs non-test).
fn caller_popularity(content_index: &ContentIndex, method_name: &str) -> usize {
    content_index.index
        .get(&method_name.to_lowercase())
        .map(|postings| postings.iter().map(|p| p.lines.len()).sum())
        .unwrap_or(0)
}

/// Check if a caller (identified by its CallerInfo) is a test method or resides in a test file.
fn is_test_caller(def_idx: &DefinitionIndex, di: u32, file_path: &str) -> bool {
    if is_test_file(file_path) {
        return true;
    }
    if let Some(def) = def_idx.definitions.get(di as usize) {
        return is_test_method(def, file_path);
    }
    false
}

/// Built-in JavaScript/TypeScript types whose methods should never be resolved
/// to user-defined classes. When a call site has one of these as its receiver type,
/// we skip candidate matching to avoid false positives (e.g., Promise.resolve()
/// matching user-defined Deferred.resolve()).
const BUILTIN_RECEIVER_TYPES: &[&str] = &[
    // Core
    "Promise", "Array", "Map", "Set", "Object", "String", "Number", "Boolean",
    "Date", "RegExp", "Error", "Symbol", "BigInt", "Function",
    // Static namespaces
    "Math", "JSON", "Reflect", "Proxy", "Intl",
    // Typed arrays
    "Int8Array", "Uint8Array", "Uint8ClampedArray", "Int16Array", "Uint16Array",
    "Int32Array", "Uint32Array", "Float32Array", "Float64Array",
    "BigInt64Array", "BigUint64Array",
    // Buffers
    "ArrayBuffer", "SharedArrayBuffer", "DataView",
    // Collections
    "WeakMap", "WeakSet", "WeakRef", "FinalizationRegistry",
    // Browser / Node globals
    "console", "window", "document", "globalThis", "navigator", "localStorage",
    "sessionStorage", "setTimeout", "setInterval", "fetch",
    // Iterators / Generators
    "Iterator", "Generator", "AsyncGenerator", "AsyncIterator",
    // Errors
    "TypeError", "RangeError", "ReferenceError", "SyntaxError", "URIError", "EvalError",
    // C# built-ins (for parity)
    "Task", "List", "Dictionary", "HashSet", "Queue", "Stack",
    "Console", "Convert", "Enum", "Guid", "Nullable",
    "Tuple", "ValueTuple", "Span", "Memory",
];

/// Build a contextual hint for Angular template-navigation results.
///
/// These nodes are component parent/child relationships, not method call graph
/// nodes. The node's `file` field is intentionally basename-shaped for the
/// existing call-tree payload, so resolve it back to a repo-relative path before
/// suggesting an `xray_definitions file=[...]` follow-up.
fn template_navigation_next_step_hint(
    template_results: &[Value],
    def_idx: &DefinitionIndex,
    method_name: &str,
    direction: &str,
    args: &Value,
) -> (String, Option<Value>) {
    // Downward results keep their first node; upward roots carry no class of their own.
    let first_node = if direction == "down" {
        template_results.first()
    } else {
        template_results.iter().find(|node| node.get("class").is_some())
    };
    let Some(first_node) = first_node else {
        if !template_results.is_empty() {
            return ("Template-navigation result: nodes are Angular route, bootstrap, or host-markup roots; source.path and source.line locate each reference and target identifies the component.".to_string(), None);
        }
        let relation = if direction == "down" { "child components" } else { "parent templates" };
        return (format!(
            "Template-navigation result: no Angular {} found for '{}'; no selected component is available for an exact read.",
            relation,
            method_name,
        ), None);
    };
    let scope = match super::definitions::caller_read_scope(args) {
        Ok(scope) => scope,
        Err(reason) => return (format!("Template-navigation result: {reason}"), None),
    };
    let query = template_navigation_source_definition(first_node, def_idx)
        .and_then(|def| super::definitions::selected_definition_read(&scope, def_idx, def, &mut std::collections::HashMap::new()));
    let Some(query) = query else {
        return ("Template-navigation result: the returned class and file do not identify one readable definition within the 1 MiB (1048576 bytes) optional hint source limit; no exact source-read query was generated.".to_string(), None);
    };
    ("Template-navigation result: nodes are Angular component parents/children, not method callers. summary.nextStepQuery reads the selected component definition.".to_string(),
        Some(json!({"tool": "xray_definitions", "args": query, "operation": "readSelectedDefinition"})))
}

fn template_navigation_hint_path(file_path: &str, def_idx: &DefinitionIndex) -> String {
    let normalized_file = file_path.replace('\\', "/");
    let normalized_root = def_idx.root.replace('\\', "/");
    let root = normalized_root.trim_end_matches('/');
    if root.is_empty() || root == "." || normalized_file.len() <= root.len() {
        return normalized_file;
    }

    let Some(file_prefix) = normalized_file.get(..root.len()) else {
        return normalized_file;
    };
    let root_matches = file_prefix == root
        || (root.as_bytes().get(1) == Some(&b':') && file_prefix.eq_ignore_ascii_case(root));
    if root_matches && normalized_file.as_bytes().get(root.len()) == Some(&b'/') {
        normalized_file[root.len() + 1..].to_string()
    } else {
        normalized_file
    }
}

fn is_known_angular_selector(selector: &str, def_idx: &DefinitionIndex) -> bool {
    !selector.is_empty()
        && def_idx
            .selector_index
            .keys()
            .any(|known_selector| known_selector.eq_ignore_ascii_case(selector))
}

fn is_active_definition(definition_index: u32, def_idx: &DefinitionIndex) -> bool {
    let Some(definition) = def_idx.definitions.get(definition_index as usize) else {
        return false;
    };
    def_idx
        .file_index
        .get(&definition.file_id)
        .is_some_and(|definitions| definitions.contains(&definition_index))
}

fn is_angular_component_definition(definition_index: u32, def_idx: &DefinitionIndex) -> bool {
    if def_idx.angular_components.contains_key(&definition_index) {
        return true;
    }
    let Some(definition) = def_idx.definitions.get(definition_index as usize) else {
        return false;
    };
    let is_typescript = def_idx
        .files
        .get(definition.file_id as usize)
        .and_then(|file| Path::new(file).extension())
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("ts") || extension.eq_ignore_ascii_case("tsx")
        });
    is_typescript
        && definition.kind == DefinitionKind::Class
        && definition
            .attributes
            .iter()
            .any(|attribute| attribute.starts_with("Component("))
}

fn is_known_angular_component(class_name: &str, def_idx: &DefinitionIndex) -> bool {
    def_idx
        .name_index
        .get(&class_name.to_lowercase())
        .is_some_and(|definition_indices| {
            definition_indices.iter().any(|definition_index| {
                def_idx
                    .definitions
                    .get(*definition_index as usize)
                    .is_some_and(|definition| definition.name.eq_ignore_ascii_case(class_name))
                    && is_active_definition(*definition_index, def_idx)
                    && is_angular_component_definition(*definition_index, def_idx)
            })
        })
}

fn angular_component_selector(
    definition_index: u32,
    def_idx: &DefinitionIndex,
) -> Option<String> {
    if let Some(component) = def_idx.angular_components.get(&definition_index)
        && let StaticValue::Static(selector) = &component.selector
    {
        return Some(selector.clone());
    }
    let mut selectors: Vec<_> = def_idx
        .selector_index
        .iter()
        .filter(|(_, indices)| indices.contains(&definition_index))
        .map(|(selector, _)| selector.clone())
        .collect();
    selectors.sort_unstable();
    selectors.dedup();
    if selectors.len() == 1 { selectors.pop() } else { None }
}

struct TemplateRoot {
    definition_index: u32,
    selector: Option<String>,
}

struct TemplateTraversalScope<'a> {
    production_only: bool,
    exclude_patterns: &'a super::utils::ExcludePatterns,
    exclude_file_lower: &'a [String],
    ext_filter_list: &'a [String],
}

impl TemplateTraversalScope<'_> {
    fn includes_definition(&self, definition_index: u32, def_idx: &DefinitionIndex) -> bool {
        if !is_active_definition(definition_index, def_idx) {
            return false;
        }
        let Some(definition) = def_idx.definitions.get(definition_index as usize) else {
            return false;
        };
        let Some(file_path) = def_idx.files.get(definition.file_id as usize) else {
            return false;
        };
        passes_caller_file_filters(
            file_path,
            self.production_only,
            self.exclude_patterns,
            self.exclude_file_lower,
            self.ext_filter_list,
        ) && (!self.production_only || !excluded_from_production(definition, file_path))
    }
}

struct TemplateTraversalContext<'a> {
    def_idx: &'a DefinitionIndex,
    scope: TemplateTraversalScope<'a>,
}

impl TemplateTraversalContext<'_> {
    fn includes_definition(&self, definition_index: u32) -> bool {
        self.scope.includes_definition(definition_index, self.def_idx)
    }
}

fn angular_root_source(file: u32, line: u32, def_idx: &DefinitionIndex) -> Option<Value> {
    let path = def_idx.files.get(file as usize).filter(|path| !path.is_empty())?;
    Some(json!({ "path": template_navigation_hint_path(path, def_idx), "line": line }))
}

/// Route, bootstrap and unowned host-markup roots of one component, after scope filters.
/// Host elements are omitted with a reason when another in-scope component shares the selector.
fn angular_root_nodes(
    definition_index: u32,
    context: &TemplateTraversalContext<'_>,
    reasons: &mut std::collections::BTreeSet<String>,
) -> Vec<Value> {
    let def_idx = context.def_idx;
    let Some(definition) = def_idx.definitions.get(definition_index as usize) else {
        return Vec::new();
    };
    let graph = def_idx.typescript_import_graph();
    let target = json!({
        "modulePath": def_idx.ts_symbol_module(definition.file_id),
        "class": definition.name,
    });
    let in_scope = |file: u32| {
        def_idx.files.get(file as usize).is_some_and(|path| {
            !path.is_empty()
                && passes_caller_file_filters(
                    path,
                    context.scope.production_only,
                    context.scope.exclude_patterns,
                    context.scope.exclude_file_lower,
                    context.scope.ext_filter_list,
                )
        })
    };
    let mut nodes = Vec::new();
    for &(file, position) in graph.angular_roots_by_target.get(&definition_index).into_iter().flatten() {
        let Some(crate::definitions::typescript_modules::ModuleInput::Source(facts)) =
            def_idx.typescript_inputs.get(&file)
        else {
            continue;
        };
        let Some(root) = facts.angular_roots.get(position) else { continue };
        if !in_scope(file) {
            continue;
        }
        let Some(source) = angular_root_source(file, root.line, def_idx) else { continue };
        nodes.push(json!({
            "nodeKind": root.evidence.node_kind(),
            "evidenceKind": root.evidence.code(),
            "source": source,
            "target": target,
        }));
    }
    let Some(selector) = angular_component_selector(definition_index, def_idx)
        .map(|selector| selector.to_ascii_lowercase())
    else {
        return nodes;
    };
    let Some(hosts) = graph.hosts_by_selector.get(&selector) else {
        return nodes;
    };
    let hosts: Vec<_> = hosts
        .iter()
        .filter(|&&(file, _)| {
            in_scope(file)
                && def_idx.files.get(file as usize).is_some_and(|path| {
                    !def_idx
                        .template_owners
                        .get(&crate::definitions::definition_input_key(Path::new(path)))
                        .is_some_and(|owners| !owners.is_empty())
                })
        })
        .collect();
    if hosts.is_empty() {
        return nodes;
    }
    let competing = def_idx
        .selector_index
        .get(&selector)
        .into_iter()
        .flatten()
        .filter(|&&candidate| {
            is_angular_component_definition(candidate, def_idx) && context.includes_definition(candidate)
        })
        .count();
    if competing > 1 {
        reasons.insert("angular_host_selector_ambiguous".to_string());
        return nodes;
    }
    for &(file, line) in hosts {
        let Some(source) = angular_root_source(file, line, def_idx) else { continue };
        nodes.push(json!({
            "nodeKind": "angular_host_element",
            "evidenceKind": "host_markup",
            "source": source,
            "target": target,
            "selector": selector,
        }));
    }
    nodes
}

/// Partial-result reasons for in-scope route/bootstrap references Xray cannot resolve exactly.
fn record_angular_root_coverage_reasons(
    context: &TemplateTraversalContext<'_>,
    reasons: &mut std::collections::BTreeSet<String>,
) {
    let def_idx = context.def_idx;
    for &(file, _, reason) in &def_idx.typescript_import_graph().angular_root_gaps {
        if def_idx.files.get(file as usize).is_some_and(|path| {
            !path.is_empty()
                && passes_caller_file_filters(
                    path,
                    context.scope.production_only,
                    context.scope.exclude_patterns,
                    context.scope.exclude_file_lower,
                    context.scope.ext_filter_list,
                )
        }) {
            reasons.insert(reason.to_string());
        }
    }
    // Host markup elements are unknown, so any of its unowned pages may host the component.
    if def_idx.typescript_import_graph().unavailable_hosts.iter().any(|&file| {
        def_idx.files.get(file as usize).is_some_and(|path| {
            !path.is_empty()
                && passes_caller_file_filters(
                    path,
                    context.scope.production_only,
                    context.scope.exclude_patterns,
                    context.scope.exclude_file_lower,
                    context.scope.ext_filter_list,
                )
                && !def_idx
                    .template_owners
                    .get(&crate::definitions::definition_input_key(Path::new(path)))
                    .is_some_and(|owners| !owners.is_empty())
        })
    }) {
        reasons.insert("angular_host_markup_unavailable".to_string());
    }
}

fn angular_template_roots(
    class_name: &str,
    context: &TemplateTraversalContext<'_>,
) -> Vec<TemplateRoot> {
    let def_idx = context.def_idx;
    let mut roots: Vec<_> = def_idx
        .name_index
        .get(&class_name.to_lowercase())
        .into_iter()
        .flatten()
        .copied()
        .filter(|definition_index| {
            def_idx
                .definitions
                .get(*definition_index as usize)
                .is_some_and(|definition| definition.name.eq_ignore_ascii_case(class_name))
                && is_angular_component_definition(*definition_index, def_idx)
                && context.includes_definition(*definition_index)
        })
        .map(|definition_index| TemplateRoot {
            definition_index,
            selector: angular_component_selector(definition_index, def_idx),
        })
        .collect();
    roots.sort_by_key(|root| {
        let definition = &def_idx.definitions[root.definition_index as usize];
        let path = def_idx
            .files
            .get(definition.file_id as usize)
            .map(|path| template_navigation_hint_path(path, def_idx))
            .unwrap_or_default()
            .to_ascii_lowercase();
        (path, definition.line_start, root.definition_index)
    });
    roots
}

fn angular_template_roots_for_selector(
    selector: &str,
    context: &TemplateTraversalContext<'_>,
) -> Vec<TemplateRoot> {
    let def_idx = context.def_idx;
    let mut roots: Vec<_> = def_idx
        .selector_index
        .get(&selector.to_ascii_lowercase())
        .into_iter()
        .flatten()
        .copied()
        .filter(|definition_index| {
            is_angular_component_definition(*definition_index, def_idx)
                && context.includes_definition(*definition_index)
        })
        .map(|definition_index| TemplateRoot {
            definition_index,
            selector: angular_component_selector(definition_index, def_idx),
        })
        .collect();
    roots.sort_by_key(|root| {
        let definition = &def_idx.definitions[root.definition_index as usize];
        let path = def_idx
            .files
            .get(definition.file_id as usize)
            .map(|path| template_navigation_hint_path(path, def_idx))
            .unwrap_or_default()
            .to_ascii_lowercase();
        (path, definition.line_start, root.definition_index)
    });
    roots
}


fn record_angular_component_resolution_reasons(
    definition_index: u32,
    def_idx: &DefinitionIndex,
    reasons: &mut std::collections::BTreeSet<String>,
) {
    let Some(definition) = def_idx.definitions.get(definition_index as usize) else {
        reasons.insert("stale_template_definition".to_string());
        return;
    };
    let Some(component) = def_idx.angular_components.get(&definition_index) else {
        if definition.kind == DefinitionKind::Class
            && definition
                .attributes
                .iter()
                .any(|attribute| attribute.starts_with("Component("))
        {
            reasons.insert("component_record_unavailable".to_string());
        }
        return;
    };
    match &component.selector {
        StaticValue::Dynamic { .. } => {
            reasons.insert("dynamic_component_selector".to_string());
        }
        StaticValue::Missing => {
            reasons.insert("missing_component_selector".to_string());
        }
        StaticValue::Static(_) => {}
    }
    match &component.template {
        AngularTemplateSource::Dynamic { .. } => {
            reasons.insert("dynamic_template".to_string());
        }
        AngularTemplateSource::Missing => {
            reasons.insert("missing_template".to_string());
        }
        AngularTemplateSource::UnavailableExternal { .. } => {
            reasons.insert("unavailable_external_template".to_string());
        }
        AngularTemplateSource::External { .. } | AngularTemplateSource::Inline { .. } => {}
    }
}

fn template_navigation_source_definition<'a>(node: &Value, def_idx: &'a DefinitionIndex) -> Option<&'a DefinitionEntry> {
    let class_name = node
        .get("class")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())?;
    let expected_file_name = node
        .get("file")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    let def_indices = def_idx.name_index.get(&class_name.to_lowercase())?;

    let mut selected = None;
    for &def_index in def_indices {
        let Some(def) = def_idx.definitions.get(def_index as usize) else {
            continue;
        };
        if def.kind != crate::definitions::DefinitionKind::Class { continue; }
        let Some(file_path) = def_idx.files.get(def.file_id as usize) else {
            continue;
        };

        if let Some(expected) = expected_file_name {
            let Some(actual) = Path::new(file_path.as_str())
                .file_name()
                .and_then(|f| f.to_str())
            else {
                continue;
            };
            if !actual.eq_ignore_ascii_case(expected) {
                continue;
            }
        }

        if selected.is_some() { return None; }
        selected = Some(def);
    }

    selected
}


fn inject_exact_root_resolution(
    output: &mut Value,
    index: &DefinitionIndex,
    definition_index: u32,
) {
    let Some(definition) = index.definitions.get(definition_index as usize) else {
        return;
    };
    if let Some(symbol_id) = index.ts_symbol_id(definition_index) {
        output["query"]["targets"] = json!([{ "symbolId": symbol_id }]);
        output["rootResolution"] = json!({
            "status": "exact",
            "symbolId": symbol_id,
            "signature": definition.signature,
            "file": index.ts_symbol_module(definition.file_id),
            "line": definition.line_start,
        });
        return;
    }
    let Some(callable) = index.csharp_semantics.callable_for_definition(definition_index) else {
        return;
    };
    let symbol_id = callable.symbol_id.as_public_id();
    let qualified_type = index.csharp_semantics.strings.get(callable.qualified_parent);
    let explicit_interface = callable.explicit_interface
        .and_then(|qualifier| index.csharp_semantics.strings.get(qualifier));
    let file = index.files.get(definition.file_id as usize)
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str());
    output["query"]["targets"] = json!([{ "symbolId": symbol_id }]);
    output["rootResolution"] = json!({
        "status": "exact",
        "symbolId": symbol_id,
        "qualifiedType": qualified_type,
        "explicitInterface": explicit_interface,
        "signature": definition.signature,
        "file": file,
        "line": definition.line_start,
    });
}


fn mark_grep_reference_uncertainty(result_status: &mut Value) {
    result_status["safeForExhaustiveClaims"] = json!(false);
    if let Some(reasons) = result_status["reasons"].as_array_mut()
        && !reasons.iter().any(|reason| {
            reason.as_str() == Some("grep_references_outside_call_graph")
        })
    {
        reasons.push(json!("grep_references_outside_call_graph"));
    }
}

fn read_symbol_target(args: &Value) -> Result<Option<String>, String> {
    let Some(targets) = args.get("targets") else {
        return Ok(None);
    };
    if args.get("method").is_some() {
        return Err("targets and method are mutually exclusive".to_string());
    }
    let targets = targets.as_array()
        .ok_or_else(|| "targets must be an array".to_string())?;
    if targets.len() != 1 {
        return Err("targets currently requires exactly one symbolId target".to_string());
    }
    let target = targets[0].as_object()
        .ok_or_else(|| "targets[0] must be an object".to_string())?;
    if target.len() != 1 || !target.contains_key("symbolId") {
        return Err("targets[0] must contain only symbolId".to_string());
    }
    let symbol_id = target["symbolId"].as_str()
        .ok_or_else(|| "targets[0].symbolId must be a string".to_string())?;
    Ok(Some(symbol_id.to_string()))
}

fn symbol_target_error(code: &str, message: &str) -> ToolCallResult {
    ToolCallResult::error(json!({"error": message, "code": code}).to_string())
}

fn resolve_typescript_symbol(index: &DefinitionIndex, value: &str) -> Result<Option<u32>, ToolCallResult> {
    if value.starts_with("cs:v1:") { return Ok(None); }
    let parts = value.split_once(':').and_then(|(lang, rest)| {
        let (version, digest) = rest.split_once(':')?;
        Some((lang, version, digest))
    });
    let Some((_, version, _)) = parts.filter(|(language, version, digest)| {
        matches!(*language, "ts" | "cs")
            && version.strip_prefix('v').is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
            })
            && digest.len() == 64
            && digest.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }) else {
        return Err(symbol_target_error("invalid_symbol_id",
            "Use a cs:v1 or ts:v1 symbolId with 64 lowercase hexadecimal digits from xray_definitions."));
    };
    if version != "v1" {
        return Err(symbol_target_error("unsupported_symbol_id_version",
            "This server supports cs:v1 and ts:v1. Run xray_definitions to obtain a supported symbolId."));
    }
    index.ts_definition_for_symbol(value).map(Some).ok_or_else(|| {
        symbol_target_error("stale_symbol_id",
            "TypeScript symbolId is not in the active index. Refresh the definition index if needed, then run xray_definitions to obtain a current symbolId.")
    })
}

fn resolve_symbol_root(
    index: &DefinitionIndex,
    value: &str,
    production_only: bool,
) -> Result<u32, String> {
    let symbol_id = crate::definitions::CSharpSymbolId::parse(value)
        .ok_or_else(|| "symbolId must match cs:v1: followed by 64 lowercase hex characters".to_string())?;
    let mut occurrences: Vec<_> = index.csharp_semantics.definitions_for_symbol(symbol_id)
        .iter()
        .copied()
        .filter(|candidate| {
            index.definitions.get(*candidate as usize).is_some_and(|definition| {
                let active = index.file_index.get(&definition.file_id)
                    .is_some_and(|active| active.contains(candidate));
                let file = index.files.get(definition.file_id as usize)
                    .map(String::as_str)
                    .unwrap_or("");
                active && (!production_only || !excluded_from_production(definition, file))
            })
        })
        .collect();
    if occurrences.is_empty() {
        return Err(format!("symbolId not found: {value}"));
    }
    let bodies: Vec<_> = occurrences.iter().copied()
        .filter(|&candidate| {
            index.csharp_semantics.callable_for_definition(candidate)
                .is_some_and(|callable| callable.has_body)
        })
        .collect();
    if bodies.len() > 1 {
        return Err(format!("symbolId has multiple body occurrences: {value}"));
    }
    if let Some(body) = bodies.first() {
        return Ok(*body);
    }
    occurrences.sort_by_key(|candidate| {
        index.definitions.get(*candidate as usize)
            .map(|definition| (definition.file_id, definition.line_start))
            .unwrap_or((u32::MAX, u32::MAX))
    });
    Ok(occurrences[0])
}


fn mark_legacy_ambiguous_fanout(result_status: &mut Value) {
    result_status["status"] = json!("partial");
    result_status["complete"] = json!(false);
    result_status["safeForExactSemantics"] = json!(false);
    result_status["safeForExhaustiveClaims"] = json!(false);
    if let Some(reasons) = result_status["reasons"].as_array_mut() {
        reasons.push(json!("legacy_ambiguous_fanout"));
    }
}


struct CSharpRootCandidates {
    definitions: Vec<u32>,
    reason: Option<&'static str>,
}


fn csharp_ambiguous_root_candidates(
    index: &DefinitionIndex,
    method_name: &str,
    class_filter: Option<&str>,
    production_only: bool,
) -> CSharpRootCandidates {
    let Some(indices) = index.name_index.get(&method_name.to_lowercase()) else {
        return CSharpRootCandidates { definitions: Vec::new(), reason: None };
    };
    let mut by_symbol: HashMap<crate::definitions::CSharpSymbolId, Vec<u32>> = HashMap::new();
    for &definition_index in indices {
        let Some(definition) = index.definitions.get(definition_index as usize) else {
            continue;
        };
        if definition.name != method_name
            || !matches!(definition.kind, DefinitionKind::Method | DefinitionKind::Constructor)
        {
            continue;
        }
        if let Some(class_name) = class_filter
            && definition.parent.as_deref() != Some(class_name)
        {
            continue;
        }
        let file = index.files.get(definition.file_id as usize).map(String::as_str).unwrap_or("");
        if production_only && excluded_from_production(definition, file) {
            continue;
        }
        let Some(symbol_id) = index.csharp_semantics.symbol_id_for_definition(definition_index) else {
            continue;
        };
        by_symbol.entry(symbol_id).or_default().push(definition_index);
    }

    let mut definitions = Vec::new();
    let mut invalid_multiple_bodies = false;
    for occurrences in by_symbol.into_values() {
        let bodies: Vec<_> = occurrences.iter().copied().filter(|&definition| {
            index.csharp_semantics.callable_for_definition(definition)
                .is_some_and(|callable| callable.has_body)
        }).collect();
        if bodies.len() > 1 {
            invalid_multiple_bodies = true;
            definitions.extend(bodies);
        } else if let Some(body) = bodies.first() {
            definitions.push(*body);
        } else if let Some(declaration) = occurrences.first() {
            definitions.push(*declaration);
        }
    }
    definitions.sort_by_key(|candidate| {
        let symbol_id = index.csharp_semantics.symbol_id_for_definition(*candidate)
            .map(|symbol_id| symbol_id.0)
            .unwrap_or([0; 32]);
        let location = index.definitions.get(*candidate as usize)
            .map(|definition| (definition.file_id, definition.line_start))
            .unwrap_or((u32::MAX, u32::MAX));
        (symbol_id, location)
    });
    CSharpRootCandidates {
        definitions,
        reason: invalid_multiple_bodies.then_some("invalid_multiple_bodies"),
    }
}

fn template_root_resolution_candidate(
    def_idx: &DefinitionIndex,
    candidate: u32,
) -> Option<Value> {
    let definition = def_idx.definitions.get(candidate as usize)?;
    let file = def_idx
        .files
        .get(definition.file_id as usize)
        .map(|path| template_navigation_hint_path(path, def_idx));
    Some(json!({
        "name": definition.name,
        "kind": definition.kind,
        "selector": angular_component_selector(candidate, def_idx),
        "file": file,
        "line": definition.line_start,
    }))
}

fn template_root_interpretation(
    index: &DefinitionIndex,
    method_name: &str,
    candidates: impl IntoIterator<Item = u32>,
) -> &'static str {
    if candidates.into_iter().any(|candidate| {
        index
            .definitions
            .get(candidate as usize)
            .is_some_and(|definition| definition.name.eq_ignore_ascii_case(method_name))
    }) {
        "class"
    } else {
        "selector"
    }
}

fn ambiguous_root_resolution_value(
    index: &DefinitionIndex,
    candidates: &[u32],
    reason: &str,
) -> Value {
    let total_candidates = candidates.len();
    let typescript_root = reason == "ambiguous_typescript_root";
    let template_root = reason == "ambiguous_template_root";
    let mut candidate_values: Vec<_> = candidates
        .iter()
        .filter_map(|&candidate| {
            if template_root {
                template_root_resolution_candidate(index, candidate)
            } else if typescript_root {
                root_resolution_candidate(index, candidate)
            } else {
                csharp_resolution_candidate(index, candidate)
            }
        })
        .collect();
    if typescript_root || template_root {
        candidate_values.truncate(10);
    }
    let mut resolution = json!({
        "status": "ambiguous",
        "reason": reason,
        "candidates": candidate_values,
    });
    if typescript_root || template_root {
        resolution["totalCandidates"] = json!(total_candidates);
        resolution["candidatesTruncated"] = json!(total_candidates > 10);
    }
    resolution
}


fn build_ambiguous_root_result(
    index: &DefinitionIndex,
    method_name: &str,
    class_filter: Option<&str>,
    direction: &str,
    candidates: &[u32],
    reason: &str,
    production_only: bool,
) -> ToolCallResult {
    let root_resolution = ambiguous_root_resolution_value(index, candidates, reason);
    let mut output = json!({
        "callTree": [],
        "query": {
            "method": method_name,
            "direction": direction,
            "productionOnly": production_only,
        },
        "rootResolution": root_resolution,
        "summary": {
            "totalNodes": 0,
            "truncated": false,
            "resolutionSummary": {
                "ambiguousRoots": 1,
            }
        }
    });
    if reason == "ambiguous_template_root" {
        let interpretation =
            template_root_interpretation(index, method_name, candidates.iter().copied());
        output["query"]["templateNavigation"] = json!(true);
        output["query"]["templateRootInterpretation"] = json!(interpretation);
        output["summary"]["templateNavigation"] = json!(true);
    }

    if let Some(class_name) = class_filter {
        output["query"]["class"] = json!(class_name);
    }
    let mut result_status = build_result_status(
        "partial",
        false,
        false,
        false,
        if reason == "ambiguous_template_root" { "template_index" } else { "ast_call_graph" },
        vec![reason.to_string()],
    );
    add_collection_accounting(
        &mut result_status,
        json!({ "nodes": 0 }),
        json!({ "nodes": 0 }),
    );
    result_status["totalKnown"] = json!(true);
    result_status["scope"] = json!({
        "productionOnly": production_only,
        "includesTests": !production_only,
        "builtInExcludes": if production_only { json!(["test files", "test methods"]) } else { Value::Array(Vec::new()) },
    });
    let output = utils::attach_definition_index_result_status(output, result_status, index);
    ToolCallResult::success(json_to_string(&output))
}


pub(crate) fn handle_xray_callers(ctx: &HandlerContext, args: &Value) -> ToolCallResult {
    let def_index = match &ctx.def_index {
        Some(idx) => idx,
        None => return ToolCallResult::error(
            "Definition index not available. Start server with --definitions flag.".to_string()
        ),
    };

    let target_symbol_id = match read_symbol_target(args) {
        Ok(value) => value,
        Err(error) => return ToolCallResult::error(error),
    };
    let methods = if target_symbol_id.is_some() {
        Vec::new()
    } else {
        if args.get("method").is_none() {
            return ToolCallResult::error("Missing required parameter: method or targets".to_string());
        }
        let methods_raw = match super::utils::read_string_array(args, "method") {
            Ok(value) => value,
            Err(error) => return ToolCallResult::error(error),
        };
        let methods: Vec<String> = methods_raw.into_iter()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .collect();
        if methods.is_empty() {
            return ToolCallResult::error("method parameter is empty after parsing".to_string());
        }
        methods
    };
    let page_request = match utils::parse_page_request(ctx, "xray_callers", args) {
        Ok(request) => request,
        Err(message) => return ToolCallResult::error(message),
    };
    let max_results = match utils::read_non_negative_usize(args, "maxResults", 0) {
        Ok(value) => value,
        Err(message) => return ToolCallResult::error(message),
    };
    let mut class_filter = match read_string(args, "class") {
        Ok(value) => value,
        Err(error) => return ToolCallResult::error(error),
    };

    if target_symbol_id.is_some() && class_filter.is_some() {
        return ToolCallResult::error("class cannot be combined with targets".to_string());
    }
    if methods.len() > 1 && page_request.node_offset.is_some() {
        return ToolCallResult::error(
            "call-tree node continuationToken is not supported for method batches".to_string(),
        );
    }
    if methods.len() > 1 {
        return handle_multi_method_callers(
            ctx,
            args,
            def_index,
            &methods,
            class_filter.as_deref(),
            &page_request,
            max_results,
        );
    }

    let mut method_name = methods.into_iter().next().unwrap_or_default();
    let max_results = if page_request.node_offset.is_some() {
        1
    } else {
        max_results
    };

    let max_depth = {
        let raw = args.get("depth").and_then(|v| v.as_u64()).unwrap_or(3);
        if raw == 0 {
            return ToolCallResult::error(
                "depth must be >= 1. Use depth=1 to find direct callers without recursion.".to_string()
            );
        }
        raw.min(10) as usize
    };
    let direction = match read_enum_string_with_default(args, "direction", ALL_DIRECTIONS, "up") {
        Ok(d) => d.to_lowercase(),
        Err(e) => return ToolCallResult::error(e),
    };
    let direction = direction.as_str();
    // 2026-04-25 list-params migration: `ext` is now `array<string>` (each entry is
    // a bare extension, e.g. ["cs","sql"]). Internally bridged to comma-joined
    // String so existing `prepare_ext_filter` / split-based downstream consumers
    // work unchanged. Missing or empty array → fall back to ctx.server_ext.
    let ext_filter = match super::utils::read_string_array(args, "ext") {
        Ok(v) if v.is_empty() => ctx.server_ext.clone(),
        Ok(v) => v.join(","),
        Err(e) => return ToolCallResult::error(e),
    };
    let resolve_interfaces = args.get("resolveInterfaces").and_then(|v| v.as_bool()).unwrap_or(true);
    let max_callers_per_level = args.get("maxCallersPerLevel").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
    let max_total_nodes = {
        let raw = args.get("maxTotalNodes").and_then(|v| v.as_u64()).unwrap_or(200) as usize;
        if raw == 0 { usize::MAX } else { raw }
    };
    // Pre-lowercase exclude lists once to avoid repeated allocations in recursive tree functions.
    // The tree functions compare these against lowercased file paths, so pre-lowering is correct.
    let exclude_dir: Vec<String> = args.get("excludeDir")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_lowercase())).collect())
        .unwrap_or_default();
    let exclude_file: Vec<String> = args.get("excludeFile")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_lowercase())).collect())
        .unwrap_or_default();

    // Body injection parameters
    let include_doc_comments = args.get("includeDocComments").and_then(|v| v.as_bool()).unwrap_or(false);
    let include_body = args.get("includeBody").and_then(|v| v.as_bool()).unwrap_or(false)
        || include_doc_comments; // includeDocComments implies includeBody
    let max_body_lines = args.get("maxBodyLines").and_then(|v| v.as_u64()).unwrap_or(30) as usize;
    let max_total_body_lines = args.get("maxTotalBodyLines").and_then(|v| v.as_u64()).unwrap_or(300) as usize;
    let body_line_start = args.get("bodyLineStart").and_then(|v| v.as_u64()).map(|v| v as u32);
    let body_line_end = args.get("bodyLineEnd").and_then(|v| v.as_u64()).map(|v| v as u32);

    // Impact analysis parameter
    let impact_analysis = args.get("impactAnalysis").and_then(|v| v.as_bool()).unwrap_or(false);
    let production_only = args.get("productionOnly").and_then(|v| v.as_bool()).unwrap_or(false);
    let ambiguity_policy = match read_enum_string_with_default(
        args,
        "ambiguityPolicy",
        &["report", "legacy"],
        "report",
    ) {
        Ok(value) => value.to_lowercase(),
        Err(error) => return ToolCallResult::error(error),
    };
    if impact_analysis && direction != "up" {
        return ToolCallResult::error(
            "impactAnalysis only works with direction='up'. It traces callers upward to find test methods covering the target.".to_string()
        );
    }

    let search_start = Instant::now();

    let content_index = match ctx.index.read() {
        Ok(idx) => idx,
        Err(e) => return ToolCallResult::error(format!("Failed to acquire content index lock: {}", e)),
    };
    let def_idx = match def_index.read() {
        Ok(idx) => idx,
        Err(e) => return ToolCallResult::error(format!("Failed to acquire definition index lock: {}", e)),
    };

    let exact_ts_definition = if let Some(ref symbol_id) = target_symbol_id {
        match resolve_typescript_symbol(&def_idx, symbol_id) {
            Ok(value) => value,
            Err(result) => return result,
        }
    } else {
        None
    };
    let exact_root_definition = if let Some(ref symbol_id) = target_symbol_id {
        let definition_index = if let Some(definition) = exact_ts_definition {
            definition
        } else {
            match resolve_symbol_root(&def_idx, symbol_id, production_only) {
                Ok(value) => value,
                Err(error) => return ToolCallResult::error(error),
            }
        };
        let Some(definition) = def_idx.definitions.get(definition_index as usize) else {
            return ToolCallResult::error(format!("symbolId points outside definition index: {symbol_id}"));
        };
        method_name = definition.name.clone();
        class_filter = definition.parent.clone();
        Some(definition_index)
    } else {
        None
    };

    let ambiguous_root_candidates = if exact_root_definition.is_none() {
        csharp_ambiguous_root_candidates(
            &def_idx,
            &method_name,
            class_filter.as_deref(),
            production_only,
        )
    } else {
        CSharpRootCandidates { definitions: Vec::new(), reason: None }
    };
    let report_root = ambiguous_root_candidates.reason.is_some()
        || (ambiguity_policy == "report" && ambiguous_root_candidates.definitions.len() > 1);
    if report_root {
        return build_ambiguous_root_result(
            &def_idx,
            &method_name,
            class_filter.as_deref(),
            direction,
            &ambiguous_root_candidates.definitions,
            ambiguous_root_candidates.reason.unwrap_or("ambiguous_root"),
            production_only,
        );
    }
    let legacy_csharp_ambiguous_root = ambiguity_policy == "legacy"
        && ambiguous_root_candidates.definitions.len() > 1;

    let limits = CallerLimits { max_callers_per_level, max_total_nodes };
    // MINOR-9: Relaxed ordering below is correct while `build()` runs on a single thread.
    // If handle_multi_method_callers is ever parallelized (e.g. `methods.par_iter()`),
    // `node_count` and `impact_analysis_truncated` must switch to Acquire/Release (or be
    // replaced with per-method locals that are aggregated after the join) to avoid
    // silent missed-truncation due to cross-thread reordering.
    let node_count = AtomicUsize::new(0);
    let impact_analysis_truncated = AtomicBool::new(false);

    // Check for ambiguous method names and generate warning
    let method_lower = method_name.to_lowercase();
    let ambiguity_warning = if exact_root_definition.is_some() {
        None
    } else {
        check_method_ambiguity(&method_name, &method_lower, class_filter.as_deref(), &def_idx)
    };

    let exclude_patterns = super::utils::ExcludePatterns::from_dirs(&exclude_dir);
    let exclude_file_lower: Vec<String> = exclude_file.iter()
        .map(|s| utils::normalize_path_sep(s).to_lowercase())
        .collect();
    let ext_filter_list = super::utils::prepare_ext_filter(&ext_filter);
    if let Some(exact) = exact_ts_definition {
        let definition = &def_idx.definitions[exact as usize];
        let file = &def_idx.files[definition.file_id as usize];
        if !passes_caller_file_filters(file, production_only, &exclude_patterns,
            &exclude_file_lower, &ext_filter_list)
            || (production_only && excluded_from_production(definition, file))
        {
            return symbol_target_error("symbol_id_out_of_scope",
                "The selected TypeScript callable is excluded by the query filters. Adjust the filters or select another symbolId.");
        }
    }
    let template_traversal = TemplateTraversalContext {
        def_idx: &def_idx,
        scope: TemplateTraversalScope {
            production_only,
            exclude_patterns: &exclude_patterns,
            exclude_file_lower: &exclude_file_lower,
            ext_filter_list: &ext_filter_list,
        },
    };

    // ─── Angular template tree (check before standard call tree) ─────
    let is_down = direction == "down";
    let angular_class_query = exact_ts_definition.is_none() && is_known_angular_component(&method_name, &def_idx);
    let class_template_roots = if angular_class_query {
        angular_template_roots(&method_name, &template_traversal)
    } else {
        Vec::new()
    };
    let class_root_in_scope = !class_template_roots.is_empty();
    let known_selector_query = exact_ts_definition.is_none() && is_known_angular_selector(&method_name, &def_idx);
    let selector_query = exact_ts_definition.is_none()
        && (known_selector_query || (!is_down && method_name.contains('-')));
    let template_roots = if class_root_in_scope {
        class_template_roots
    } else if is_down && known_selector_query {
        angular_template_roots_for_selector(&method_name, &template_traversal)
    } else {
        Vec::new()
    };
    let root_interpretation = if template_roots.is_empty() {
        if angular_class_query && !selector_query { "class" } else { "selector" }
    } else {
        template_root_interpretation(
            &def_idx,
            &method_name,
            template_roots.iter().map(|root| root.definition_index),
        )
    };
    if template_roots.len() > 1 && ambiguity_policy == "report" {
        let candidates: Vec<_> = template_roots
            .iter()
            .map(|root| root.definition_index)
            .collect();
        return build_ambiguous_root_result(
            &def_idx,
            &method_name,
            class_filter.as_deref(),
            direction,
            &candidates,
            "ambiguous_template_root",
            production_only,
        );
    }
    let legacy_template_ambiguous_root =
        template_roots.len() > 1 && ambiguity_policy == "legacy";
    let template_navigation_requested = angular_class_query || selector_query;
    let mut template_resolution_reasons = std::collections::BTreeSet::new();
    let template_root_out_of_scope = if is_down {
        template_navigation_requested && template_roots.is_empty()
    } else {
        angular_class_query && !class_root_in_scope && !selector_query
    };
    if template_root_out_of_scope {
        template_resolution_reasons.insert("template_root_out_of_scope".to_string());
    }
    if template_navigation_requested && !is_down {
        if def_idx.angular_components.iter().any(|(definition_index, component)| {
            matches!(
                component.template,
                AngularTemplateSource::Dynamic { .. } | AngularTemplateSource::Missing
            ) && template_traversal.includes_definition(*definition_index)
        }) {
            template_resolution_reasons.insert("dynamic_template_index_blind_spot".to_string());
        }
        if def_idx.angular_components.iter().any(|(definition_index, component)| {
            matches!(
                component.template,
                AngularTemplateSource::UnavailableExternal { .. }
            ) && template_traversal.includes_definition(*definition_index)
        }) {
            template_resolution_reasons.insert("unavailable_external_template".to_string());
        }
        let record_unavailable = def_idx
            .definitions
            .iter()
            .enumerate()
            .any(|(definition_index, definition)| {
                definition.kind == DefinitionKind::Class
                    && definition
                        .attributes
                        .iter()
                        .any(|attribute| attribute.starts_with("Component("))
                    && !def_idx
                        .angular_components
                        .contains_key(&(definition_index as u32))
                    && template_traversal.includes_definition(definition_index as u32)
            });
        if record_unavailable {
            template_resolution_reasons.insert("component_record_unavailable".to_string());
        }
        record_angular_root_coverage_reasons(&template_traversal, &mut template_resolution_reasons);
    }
    let template_results = if template_navigation_requested {
        let mut visited = HashSet::new();
        if is_down {
            let mut results = Vec::new();
            for root in &template_roots {
                record_angular_component_resolution_reasons(
                    root.definition_index,
                    &def_idx,
                    &mut template_resolution_reasons,
                );
                results.extend(build_template_callee_tree_with_reasons(
                    &method_name,
                    Some(root.definition_index),
                    max_depth,
                    0,
                    &template_traversal,
                    &mut visited,
                    &mut template_resolution_reasons,
                ));
            }
            results
        } else if !template_roots.is_empty() {
            let mut results = Vec::new();
            for root in &template_roots {
                record_angular_component_resolution_reasons(
                    root.definition_index,
                    &def_idx,
                    &mut template_resolution_reasons,
                );
                if let Some(selector) = root.selector.as_deref() {
                    results.extend(find_template_parents_with_reasons(
                        selector,
                        max_depth,
                        0,
                        &template_traversal,
                        &mut visited,
                        &mut template_resolution_reasons,
                    ));
                }
                if max_depth > 0 {
                    results.extend(angular_root_nodes(
                        root.definition_index,
                        &template_traversal,
                        &mut template_resolution_reasons,
                    ));
                }
            }
            results
        } else {
            let mut results = find_template_parents_with_reasons(
                &method_name,
                max_depth,
                0,
                &template_traversal,
                &mut visited,
                &mut template_resolution_reasons,
            );
            let components = angular_template_roots_for_selector(&method_name, &template_traversal);
            match components.as_slice() {
                [component] if max_depth > 0 => results.extend(angular_root_nodes(
                    component.definition_index,
                    &template_traversal,
                    &mut template_resolution_reasons,
                )),
                [_, _, ..] if max_depth > 0 => {
                    // Host reasons come only from real host evidence; exact route and
                    // bootstrap roots of several same-selector components are withheld.
                    let mut has_roots = false;
                    for component in &components {
                        has_roots |= !angular_root_nodes(
                            component.definition_index,
                            &template_traversal,
                            &mut template_resolution_reasons,
                        )
                        .is_empty();
                    }
                    if has_roots {
                        template_resolution_reasons.insert("angular_selector_component_ambiguous".to_string());
                    }
                }
                _ => {}
            }
            results
        }
    } else {
        Vec::new()
    };

    if template_navigation_requested {
        let search_elapsed = search_start.elapsed();
        let total_template_roots = template_results.len();
        let total_template_nodes = count_tree_nodes(&template_results);
        let template_resolution_reasons: Vec<_> =
            template_resolution_reasons.into_iter().collect();
        let (template_results, _) = paginate_top_level_values(
            template_results,
            &page_request,
            max_results,
        );
        let (next_step_hint, next_step_query) = template_navigation_next_step_hint(
            &template_results, &def_idx, &method_name, direction, args,
        );
        let mut summary = json!({
            "totalNodes": total_template_nodes,
            "templateNavigation": true,
            "searchTimeMs": search_elapsed.as_secs_f64() * 1000.0,
        });
        summary["nextStepHint"] = json!(next_step_hint);
        if let Some(query) = next_step_query { summary["nextStepQuery"] = query; }
        inject_branch_warning(&mut summary, ctx);
        inject_index_degraded(&mut summary, def_idx.worker_panics);
        let template_node_count = count_tree_nodes(&template_results);
        let mut output = json!({
            "callTree": template_results,
            "query": {
                "method": method_name,
                "direction": direction,
                "depth": max_depth,
                "templateNavigation": true,
                "templateRootInterpretation": root_interpretation,
                "productionOnly": production_only,
                "resolveInterfaces": resolve_interfaces,
            },
            "summary": summary
        });
        if let Some(ref cls) = class_filter {
            output["query"]["class"] = json!(cls);
        }
        if !template_resolution_reasons.is_empty() {
            output["summary"]["templateResolutionReasons"] =
                json!(template_resolution_reasons);
        }
        if legacy_template_ambiguous_root {
            output["summary"]["legacyAmbiguousRootFanOut"] = json!(true);
        }
        if !is_down && !def_idx.extensions.iter().any(|extension| {
            extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm")
        }) {
            // Unowned host markup is read only from indexed HTML extensions.
            output["summary"]["angularHostMarkupIndexed"] = json!(false);
        }
        let mut result_status = build_callers_result_status(
            template_node_count,
            total_template_nodes,
            false,
            0,
            false,
            &utils::BodyAccounting::default(),
            production_only,
            true,
            false,
        );
        if !template_resolution_reasons.is_empty() {
            result_status["status"] = json!("partial");
            result_status["complete"] = json!(false);
            result_status["safeForExactSemantics"] = json!(false);
            result_status["safeForExhaustiveClaims"] = json!(false);
            result_status["totalKnown"] = json!(false);
            if let Some(reasons) = result_status["reasons"].as_array_mut() {
                for reason in &template_resolution_reasons {
                    if !reasons.iter().any(|existing| existing == reason) {
                        reasons.push(json!(reason));
                    }
                }
            }
            result_status["resolutionCompleteness"] = json!({
                "exact": false,
                "allCallsResolved": false,
                "allStaticTargetsUnique": false,
            });
        }
        utils::attach_page_status(
            &mut result_status,
            "topLevelRoots",
            &page_request,
            template_results.len(),
            total_template_roots,
        );
        let output = utils::attach_definition_index_result_status(output, result_status, &def_idx);
        return ToolCallResult::success(json_to_string(&output));
    }
    // ─── End Angular template tree ───────────────────────────────────

    let extension_methods_lower = build_extension_methods_lower(&def_idx);
    let caller_ctx = CallerTreeContext {
        content_index: &content_index,
        def_idx: &def_idx,
        ext_filter: &ext_filter,
        resolution_policy: ResolutionPolicy::from(resolve_interfaces),
        limits: &limits,
        node_count: &node_count,
        include_body,
        include_doc_comments,
        max_body_lines,
        max_total_body_lines,
        impact_analysis,
        impact_analysis_truncated: &impact_analysis_truncated,
        exclude_patterns,
        exclude_file_lower,
        ext_filter_list: ext_filter_list.clone(),
        extension_methods_lower,
        production_only,
    };

    // Mutable state for body injection (shared across recursive calls)
    let mut file_cache: HashMap<String, Option<super::utils::BodySource>> = HashMap::new();
    let mut total_body_lines_emitted: usize = 0;

    let typescript_roots = if exact_root_definition.is_none() {
        find_typescript_root_definitions(
            &def_idx,
            &method_name,
            class_filter.as_deref(),
            production_only,
            &ext_filter_list,
        )
    } else {
        TypeScriptRootCandidates::default()
    };
    let selected_typescript_roots = typescript_roots.selected(direction);
    let legacy_typescript_ambiguous_root = ambiguity_policy == "legacy"
        && selected_typescript_roots.len() > 1;
    if selected_typescript_roots.len() > 1 && !legacy_typescript_ambiguous_root {
        return build_ambiguous_root_result(
            &def_idx,
            &method_name,
            class_filter.as_deref(),
            direction,
            selected_typescript_roots,
            "ambiguous_typescript_root",
            production_only,
        );
    }
    let exact_graph_root = exact_ts_definition.map(|declaration| def_idx.ts_symbol_graph_root(declaration))
        .or(exact_root_definition);
    let traversal_root_definition = if legacy_typescript_ambiguous_root {
        None
    } else {
        exact_graph_root.or_else(|| selected_typescript_roots.first().copied())
    };
    let root_body_definition = if legacy_typescript_ambiguous_root {
        None
    } else {
        exact_graph_root.or_else(|| {
            typescript_roots.root_body_definition(selected_typescript_roots)
        })
    };
    let legacy_ambiguous_root =
        legacy_csharp_ambiguous_root || legacy_typescript_ambiguous_root;
    let suppress_root_body = if exact_ts_definition.is_some() {
        root_body_definition.is_some_and(|root| {
            let file = def_idx.definitions[root as usize].file_id;
            def_idx.ts_method_declaration(file, root).is_some()
        })
    } else {
        exact_root_definition.is_none()
            && root_body_definition.is_none()
            && typescript_roots.has_typescript()
    };
    let root_method = if include_body && !suppress_root_body {
        build_root_method_info(
            &method_lower,
            class_filter.as_deref(),
            &def_idx,
            root_body_definition,
            &mut file_cache,
            &mut total_body_lines_emitted,
            max_body_lines,
            max_total_body_lines,
            include_doc_comments,
            body_line_start,
            body_line_end,
        )
    } else {
        None
    };


    if direction == "up" {
        let initial_chain = vec![method_name.clone()];
        let mut builder = CallerTreeBuilder {
            ctx: &caller_ctx,
            max_depth,
            visited: VisitedMethods { exact_ts_definition, ..VisitedMethods::default() },
            file_cache,
            total_body_lines_emitted,
            root_accounted_callers: HashSet::new(),
            total_limit_hit: false,
            tests_found: Vec::new(),
            per_level_dropped: 0,
            root_page_offset: page_request.offset,
            root_page_size: max_results,
            root_total_candidates: 0,
            interface_lookup_cache: HashMap::new(),
            unresolved_call_reasons: std::collections::BTreeMap::new(),
            unverified_member_sites: HashSet::new(),
        };
        let tree = if let Some(root_definition) = traversal_root_definition {
            builder.build_exact_root(
                &method_name,
                class_filter.as_deref(),
                0,
                &initial_chain,
                root_definition,
            )
        } else {
            builder.build(
                &method_name,
                class_filter.as_deref(),
                0,
                &initial_chain,
            )
        };

        let ambiguous_references = count_nodes_by_kind(&tree, "ambiguousCaller");
        let total_top_level_roots = builder.root_total_candidates;
        let body_accounting = compute_body_lines_from_tree(&tree, root_method.as_ref());

        let total_nodes = node_count.load(std::sync::atomic::Ordering::Relaxed);
        let truncated = builder.total_limit_hit;
        let total_nodes_lower_bound = total_nodes
            .saturating_add(builder.per_level_dropped)
            .saturating_add(usize::from(truncated));
        let search_elapsed = search_start.elapsed();
        let mut summary = json!({
            "nodesVisited": builder.visited.len(),
            "totalNodes": total_nodes,
            "truncated": truncated,
            "searchTimeMs": search_elapsed.as_secs_f64() * 1000.0,
        });
        if ambiguous_references > 0 {
            summary["resolutionSummary"] = json!({
                "ambiguousReferences": ambiguous_references,
            });
        }
        // MINOR-7: surface per-level truncation so clients can distinguish
        // "full result" from "capped to maxCallersPerLevel".
        if builder.per_level_dropped > 0 {
            summary["perLevelTruncated"] = json!(true);
            summary["callersDroppedPerLevel"] = json!(builder.per_level_dropped);
        }
        if include_body {
            body_accounting.attach_summary(&mut summary);
        }
        inject_branch_warning(&mut summary, ctx);
        inject_index_degraded(&mut summary, def_idx.worker_panics);
        let mut output = json!({
            "callTree": tree,
            "query": {
                "method": method_name,
                "direction": "up",
                "depth": max_depth,
                "maxCallersPerLevel": max_callers_per_level,
                "maxTotalNodes": max_total_nodes,
                "productionOnly": production_only,
                "resolveInterfaces": resolve_interfaces,
            },
            "summary": summary
        });
        if let Some(root) = &root_method {
            output["rootMethod"] = root.clone();
        }

        // Impact analysis: add testsCovering section
        if impact_analysis {
            if impact_analysis_truncated.load(std::sync::atomic::Ordering::Relaxed) {
                summary["impactAnalysisTruncated"] = json!(true);
                summary["impactAnalysisTruncatedNote"] = json!(
                    "Impact analysis collection was capped to prevent latency blow-up. Some test methods may not be listed. Narrow with class= filter for complete results."
                );
            }
            // Dedup by method+class+file
            builder.tests_found.sort_by(|a, b| {
                let key = |v: &Value| format!("{}.{}.{}",
                    v["class"].as_str().unwrap_or(""),
                    v["method"].as_str().unwrap_or(""),
                    v["file"].as_str().unwrap_or(""));
                key(a).cmp(&key(b))
            });
            builder.tests_found.dedup_by(|a, b| {
                a["method"] == b["method"]
                    && a["class"] == b["class"]
                    && a["file"] == b["file"]
            });
            output["testsCovering"] = json!(&builder.tests_found);
            summary["testsFound"] = json!(builder.tests_found.len());
            output["summary"] = summary;
            output["query"]["impactAnalysis"] = json!(true);
        }

        // Nearest-match hints when callTree is empty
        if total_top_level_roots == 0 {
            let hint = generate_callers_hint(&method_name, class_filter.as_deref(), &def_idx);
            if let Some(h) = hint {
                output["hint"] = json!(h);
            }
        }

        // Advisory hints (interface-vias caveat + low-count cross-check) — emitted
        // independently of the empty-tree nearest-match hint, because the asymmetry
        // they describe applies even when results are present.
        // See user-stories/xray-response-hints-for-incomplete-results.md.
        //
        // Truncation guard: `tree.len()` is the POST-truncation top-level node count
        // (capped by `maxCallersPerLevel`, and the whole tree may have been pruned
        // by `maxTotalNodes`). Emitting the low-count advisory off a truncated count
        // would lie about completeness — the asymmetry it describes is
        // "AST may miss receiver-typed call sites", not "we capped your response".
        // Skip when either truncation signal fired.
        let result_truncated = truncated || builder.per_level_dropped > 0;
        let mut advisories: Vec<String> = Vec::new();
        if !resolve_interfaces
            && let Some(h) = interface_vias_caveat(&method_name, class_filter.as_deref(), &def_idx)
        {
            advisories.push(h);
        }
        if !result_truncated
            && let Some(h) = low_count_caveat(&method_name, total_top_level_roots)
        {
            advisories.push(h);
        }
        if !advisories.is_empty() {
            output["advisories"] = json!(advisories);
        }

        // Cross-index enrichment: grep references not in call tree
        let mut has_external_grep_refs = false;
        let include_grep_refs = args.get("includeGrepReferences").and_then(|v| v.as_bool()).unwrap_or(false);
        if include_grep_refs && method_name.len() >= 4 {
            let tree_files = collect_files_from_tree(&tree);
            let (grep_refs, has_in_scope_code_refs) =
                build_grep_references(&method_name, &tree_files, &caller_ctx);
            if !grep_refs.is_empty() {
                output["grepReferences"] = json!(grep_refs);
                output["grepReferencesNote"] = json!(
                    "Text references not captured by AST call analysis. May include delegate usage, method groups, reflection, or comments."
                );
                has_external_grep_refs = has_in_scope_code_refs;
            }
        }

        if let Some(ref warning) = ambiguity_warning {
            output["warning"] = json!(warning);
        }
        if let Some(ref cls) = class_filter {
            output["query"]["class"] = json!(cls);
        }
        if let Some(root_definition) = exact_root_definition {
            inject_exact_root_resolution(&mut output, &def_idx, root_definition);
        }
        let mut result_status = build_callers_result_status(
            count_tree_nodes(&tree),
            total_nodes_lower_bound,
            truncated,
            builder.per_level_dropped,
            include_body,
            &body_accounting,
            production_only,
            false,
            is_sql_routine_query(&def_idx, &method_name, class_filter.as_deref()),
        );
        if has_external_grep_refs {
            mark_grep_reference_uncertainty(&mut result_status);
        }
        attach_unresolved_call_status(
            &mut output,
            &mut result_status,
            &builder.unresolved_call_reasons,
        );
        append_typescript_diagnostics(&mut output, &def_idx, &builder.unverified_member_sites);
        if ambiguous_references > 0 {
            result_status["status"] = json!("partial");
            result_status["complete"] = json!(false);
            result_status["safeForExactSemantics"] = json!(false);
            result_status["safeForExhaustiveClaims"] = json!(false);
            if let Some(reasons) = result_status["reasons"].as_array_mut() {
                reasons.push(json!("ambiguous_overload"));
            }
            result_status["resolutionCompleteness"] = json!({
                "exact": false,
                "allCallsResolved": false,
                "allStaticTargetsUnique": false,
            });
        }

        if legacy_ambiguous_root {
            mark_legacy_ambiguous_fanout(&mut result_status);
            let root_language = if legacy_typescript_ambiguous_root {
                "TypeScript"
            } else {
                "C#"
            };
            output["warning"] = json!(format!(
                "ambiguityPolicy=legacy traverses ambiguous {root_language} roots and is deprecated for exact analysis."
            ));
        }
        attach_traversal_page_status(
            &mut result_status,
            "topLevelRoots",
            &page_request,
            tree.len(),
            total_top_level_roots,
            total_top_level_roots.saturating_sub(tree.len()),
            impact_analysis,
        );
        let output = utils::attach_definition_index_result_status(output, result_status, &def_idx);
        ToolCallResult::success(json_to_string(&output))
    } else {
        let mut builder = CalleeTreeBuilder {
            ctx: &caller_ctx,
            csharp_imports: CSharpDownImports::default(),
            max_depth,
            visited: VisitedMethods::default(),
            file_cache,
            total_body_lines_emitted,
            total_limit_hit: false,
            per_level_dropped: 0,
            root_page_offset: page_request.offset,
            root_page_size: max_results,
            root_total_candidates: 0,
            unresolved_call_reasons: std::collections::BTreeMap::new(),
            unverified_member_sites: HashSet::new(),
        };
        let tree = if let Some(root_definition) = traversal_root_definition {
            builder.build_exact_root(
                &method_name,
                class_filter.as_deref(),
                0,
                root_definition,
            )
        } else {
            builder.build(
                &method_name,
                class_filter.as_deref(),
                0,
            )
        };
        let ambiguous_edges = count_nodes_by_kind(&tree, "ambiguousCall");
        let total_top_level_roots = builder.root_total_candidates;
        let body_accounting = compute_body_lines_from_tree(&tree, root_method.as_ref());

        let total_nodes = node_count.load(std::sync::atomic::Ordering::Relaxed);
        let truncated = builder.total_limit_hit;
        let total_nodes_lower_bound = total_nodes
            .saturating_add(builder.per_level_dropped)
            .saturating_add(usize::from(truncated));
        let search_elapsed = search_start.elapsed();
        let mut summary = json!({
            "totalNodes": total_nodes,
            "truncated": truncated,
            "searchTimeMs": search_elapsed.as_secs_f64() * 1000.0,
        });
        if ambiguous_edges > 0 {
            summary["resolutionSummary"] = json!({
                "ambiguousEdges": ambiguous_edges,
            });
        }
        if builder.per_level_dropped > 0 {
            summary["perLevelTruncated"] = json!(true);
            summary["callersDroppedPerLevel"] = json!(builder.per_level_dropped);
        }
        if include_body {
            body_accounting.attach_summary(&mut summary);
        }
        inject_branch_warning(&mut summary, ctx);
        inject_index_degraded(&mut summary, def_idx.worker_panics);
        let mut output = json!({
            "callTree": tree,
            "query": {
                "method": method_name,
                "direction": "down",
                "depth": max_depth,
                "maxCallersPerLevel": max_callers_per_level,
                "maxTotalNodes": max_total_nodes,
                "productionOnly": production_only,
                "resolveInterfaces": resolve_interfaces,
            },
            "summary": summary
        });
        if let Some(root) = &root_method {
            output["rootMethod"] = root.clone();
        }
        // Nearest-match hints when callTree is empty
        if total_top_level_roots == 0 {
            let hint = generate_callers_hint(&method_name, class_filter.as_deref(), &def_idx);
            if let Some(h) = hint {
                output["hint"] = json!(h);
            }
        }

        // Cross-index enrichment: grep references not in call tree
        let mut has_external_grep_refs = false;
        let include_grep_refs = args.get("includeGrepReferences").and_then(|v| v.as_bool()).unwrap_or(false);
        if include_grep_refs && method_name.len() >= 4 {
            let tree_files = collect_files_from_tree(&tree);
            let (grep_refs, has_in_scope_code_refs) =
                build_grep_references(&method_name, &tree_files, &caller_ctx);
            if !grep_refs.is_empty() {
                output["grepReferences"] = json!(grep_refs);
                output["grepReferencesNote"] = json!(
                    "Text references not captured by AST call analysis. May include delegate usage, method groups, reflection, or comments."
                );
                has_external_grep_refs = has_in_scope_code_refs;
            }
        }

        if let Some(ref warning) = ambiguity_warning {
            output["warning"] = json!(warning);
        }
        if let Some(ref cls) = class_filter {
            output["query"]["class"] = json!(cls);
        }
        if let Some(root_definition) = exact_root_definition {
            inject_exact_root_resolution(&mut output, &def_idx, root_definition);
        }
        let mut result_status = build_callers_result_status(
            count_tree_nodes(&tree),
            total_nodes_lower_bound,
            truncated,
            builder.per_level_dropped,
            include_body,
            &body_accounting,
            production_only,
            false,
            is_sql_routine_query(&def_idx, &method_name, class_filter.as_deref()),
        );
        if has_external_grep_refs {
            mark_grep_reference_uncertainty(&mut result_status);
        }
        attach_unresolved_call_status(
            &mut output,
            &mut result_status,
            &builder.unresolved_call_reasons,
        );
        append_typescript_diagnostics(&mut output, &def_idx, &builder.unverified_member_sites);
        if ambiguous_edges > 0 {
            result_status["status"] = json!("partial");
            result_status["complete"] = json!(false);
            result_status["safeForExactSemantics"] = json!(false);
            result_status["safeForExhaustiveClaims"] = json!(false);
            if let Some(reasons) = result_status["reasons"].as_array_mut() {
                reasons.push(json!("ambiguous_overload"));
            }
            result_status["resolutionCompleteness"] = json!({
                "exact": false,
                "allCallsResolved": false,
                "allStaticTargetsUnique": false,
            });
        }
        if legacy_ambiguous_root {
            mark_legacy_ambiguous_fanout(&mut result_status);
            let root_language = if legacy_typescript_ambiguous_root {
                "TypeScript"
            } else {
                "C#"
            };
            output["warning"] = json!(format!(
                "ambiguityPolicy=legacy traverses ambiguous {root_language} roots and is deprecated for exact analysis."
            ));
        }
        attach_traversal_page_status(
            &mut result_status,
            "topLevelRoots",
            &page_request,
            tree.len(),
            total_top_level_roots,
            total_top_level_roots.saturating_sub(tree.len()),
            false,
        );

        let output = utils::attach_definition_index_result_status(output, result_status, &def_idx);
        ToolCallResult::success(json_to_string(&output))
    }
}

// ─── Multi-method batch handler ──────────────────────────────────────

/// Handle multi-method batch: run independent call trees for each method,
/// return results grouped by method. Body budget is SHARED across all methods.
/// Each method gets its own independent `maxTotalNodes` and `visited` set.
fn handle_multi_method_callers(
    ctx: &HandlerContext,
    args: &Value,
    def_index: &std::sync::Arc<std::sync::RwLock<DefinitionIndex>>,
    methods: &[String],
    class_filter: Option<&str>,
    page_request: &utils::PageRequest,
    max_results: usize,
) -> ToolCallResult {
    // Parse common parameters (same as single-method)
    let max_depth = {
        let raw = args.get("depth").and_then(|v| v.as_u64()).unwrap_or(3);
        if raw == 0 {
            return ToolCallResult::error(
                "depth must be >= 1. Use depth=1 to find direct callers without recursion.".to_string()
            );
        }
        raw.min(10) as usize
    };
    let direction = match read_enum_string_with_default(args, "direction", ALL_DIRECTIONS, "up") {
        Ok(d) => d.to_lowercase(),
        Err(e) => return ToolCallResult::error(e),
    };
    // 2026-04-25 list-params migration: `ext` is `array<string>`; bridged to
    // comma-joined String for downstream compatibility (see handle_xray_callers).
    let ext_filter = match super::utils::read_string_array(args, "ext") {
        Ok(v) if v.is_empty() => ctx.server_ext.clone(),
        Ok(v) => v.join(","),
        Err(e) => return ToolCallResult::error(e),
    };
    let resolve_interfaces = args.get("resolveInterfaces").and_then(|v| v.as_bool()).unwrap_or(true);
    let max_callers_per_level = args.get("maxCallersPerLevel").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
    let max_total_nodes = {
        let raw = args.get("maxTotalNodes").and_then(|v| v.as_u64()).unwrap_or(200) as usize;
        if raw == 0 { usize::MAX } else { raw }
    };
    let exclude_dir: Vec<String> = args.get("excludeDir")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_lowercase())).collect())
        .unwrap_or_default();
    let exclude_file: Vec<String> = args.get("excludeFile")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_lowercase())).collect())
        .unwrap_or_default();
    let include_doc_comments = args.get("includeDocComments").and_then(|v| v.as_bool()).unwrap_or(false);
    let include_body = args.get("includeBody").and_then(|v| v.as_bool()).unwrap_or(false)
        || include_doc_comments;
    let max_body_lines = args.get("maxBodyLines").and_then(|v| v.as_u64()).unwrap_or(30) as usize;
    let max_total_body_lines = args.get("maxTotalBodyLines").and_then(|v| v.as_u64()).unwrap_or(300) as usize;
    let body_line_start = args.get("bodyLineStart").and_then(|v| v.as_u64()).map(|v| v as u32);
    let body_line_end = args.get("bodyLineEnd").and_then(|v| v.as_u64()).map(|v| v as u32);
    let impact_analysis = args.get("impactAnalysis").and_then(|v| v.as_bool()).unwrap_or(false);
    let production_only = args.get("productionOnly").and_then(|v| v.as_bool()).unwrap_or(false);
    let ambiguity_policy = match read_enum_string_with_default(
        args,
        "ambiguityPolicy",
        &["report", "legacy"],
        "report",
    ) {
        Ok(value) => value.to_lowercase(),
        Err(error) => return ToolCallResult::error(error),
    };
    if impact_analysis && direction != "up" {
        return ToolCallResult::error(
            "impactAnalysis only works with direction='up'.".to_string()
        );
    }

    let search_start = Instant::now();

    let content_index = match ctx.index.read() {
        Ok(idx) => idx,
        Err(e) => return ToolCallResult::error(format!("Failed to acquire content index lock: {}", e)),
    };
    let def_idx = match def_index.read() {
        Ok(idx) => idx,
        Err(e) => return ToolCallResult::error(format!("Failed to acquire definition index lock: {}", e)),
    };

    // Shared mutable state across all methods:
    // - file_cache: reuse file reads across methods (optimization)
    // - total_body_lines_emitted: SHARED body budget (prevents response explosion)
    let mut file_cache: HashMap<String, Option<super::utils::BodySource>> = HashMap::new();
    let mut total_body_lines_emitted: usize = 0;
    let mut total_nodes_all: usize = 0;
    let mut total_nodes_lower_bound_all: usize = 0;
    // MINOR-7: aggregate per-level truncation across all methods in the batch.
    let mut total_per_level_dropped: usize = 0;
    let mut unresolved_call_reasons_all = std::collections::BTreeMap::new();
    let mut ambiguous_typescript_roots = 0usize;
    let mut legacy_typescript_roots = 0usize;

    let total_methods = methods.len();
    let offset = page_request.offset.min(total_methods);
    let remaining_methods = &methods[offset..];
    let page_methods = if max_results > 0 && remaining_methods.len() > max_results {
        &remaining_methods[..max_results]
    } else {
        remaining_methods
    };
    let mut results: Vec<Value> = Vec::with_capacity(page_methods.len());

    // Pre-compute filter patterns once for all methods
    let exclude_patterns = super::utils::ExcludePatterns::from_dirs(&exclude_dir);
    let exclude_file_lower: Vec<String> = exclude_file.iter()
        .map(|s| utils::normalize_path_sep(s).to_lowercase())
        .collect();
    let ext_filter_list = super::utils::prepare_ext_filter(&ext_filter);
    // CALL-V-001: build the ext-method lookup once for the whole batch — its
    // cost is O(N) over `def_idx.extension_methods` and it doesn't change
    // between methods in the batch.
    let extension_methods_lower = build_extension_methods_lower(&def_idx);

    // MINOR-9: see `handle_xray_callers` — same single-threaded Relaxed invariant applies.
    let impact_analysis_truncated = AtomicBool::new(false);

    for method_name in page_methods {
        // Each method gets its OWN node_count and visited set (per-method budget)
        let node_count = AtomicUsize::new(0);
        let limits = CallerLimits { max_callers_per_level, max_total_nodes };

        let caller_ctx = CallerTreeContext {
            content_index: &content_index,
            def_idx: &def_idx,
            ext_filter: &ext_filter,
            resolution_policy: ResolutionPolicy::from(resolve_interfaces),
            limits: &limits,
            node_count: &node_count,
            include_body,
            include_doc_comments,
            max_body_lines,
            max_total_body_lines,
            impact_analysis,
            impact_analysis_truncated: &impact_analysis_truncated,
            exclude_patterns: exclude_patterns.clone(),
            exclude_file_lower: exclude_file_lower.clone(),
            ext_filter_list: ext_filter_list.clone(),
            extension_methods_lower: extension_methods_lower.clone(),
            production_only,
        };

        let method_lower = method_name.to_lowercase();

        // Per-method ambiguity check (same logic as single-method path)
        let method_warning = check_method_ambiguity(method_name, &method_lower, class_filter, &def_idx);
        let typescript_roots = find_typescript_root_definitions(
            &def_idx,
            method_name,
            class_filter,
            production_only,
            &ext_filter_list,
        );
        let selected_typescript_roots = typescript_roots.selected(&direction);
        let legacy_typescript_ambiguous_root = ambiguity_policy == "legacy"
            && selected_typescript_roots.len() > 1;
        let selected_root = if legacy_typescript_ambiguous_root {
            None
        } else {
            selected_typescript_roots.first().copied()
        };
        let root_body_definition = if legacy_typescript_ambiguous_root {
            None
        } else {
            typescript_roots.root_body_definition(selected_typescript_roots)
        };
        let suppress_root_body =
            root_body_definition.is_none() && typescript_roots.has_typescript();

        // An ambiguous or aggregated root has no honest body to attach.
        let root_method = if include_body
            && selected_typescript_roots.len() <= 1
            && !suppress_root_body
        {
            build_root_method_info(
                &method_lower,
                class_filter,
                &def_idx,
                root_body_definition,
                &mut file_cache,
                &mut total_body_lines_emitted,
                max_body_lines,
                max_total_body_lines,
                include_doc_comments,
                body_line_start,
                body_line_end,
            )
        } else {
            None
        };

        let mut method_result = json!({ "method": method_name });

        if direction == "up" {
            let initial_chain = vec![method_name.clone()];
            let mut builder = CallerTreeBuilder {
                ctx: &caller_ctx,
                max_depth,
                visited: VisitedMethods::default(),
                file_cache,
                total_body_lines_emitted,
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
            let tree = if selected_typescript_roots.len() > 1
                && !legacy_typescript_ambiguous_root
            {
                ambiguous_typescript_roots += 1;
                method_result["rootResolution"] = ambiguous_root_resolution_value(
                    &def_idx,
                    selected_typescript_roots,
                    "ambiguous_typescript_root",
                );
                Vec::new()
            } else if legacy_typescript_ambiguous_root {
                legacy_typescript_roots += 1;
                builder.build(
                    method_name,
                    class_filter,
                    0,
                    &initial_chain,
                )
            } else if let Some(root_definition) = selected_root {
                builder.build_exact_root(
                    method_name,
                    class_filter,
                    0,
                    &initial_chain,
                    root_definition,
                )
            } else {
                builder.build(
                    method_name,
                    class_filter,
                    0,
                    &initial_chain,
                )
            };
            file_cache = builder.file_cache;
            total_body_lines_emitted = builder.total_body_lines_emitted;
            let method_nodes = node_count.load(std::sync::atomic::Ordering::Relaxed);
            total_nodes_all += method_nodes;

            method_result["nodesInTree"] = json!(count_tree_nodes(&tree));
            method_result["callTree"] = json!(tree);
            method_result["nodesVisited"] = json!(builder.visited.len());
            let method_truncated = builder.total_limit_hit;
            method_result["truncated"] = json!(method_truncated);
            // MINOR-7: per-method per-level truncation signal
            let method_dropped = builder.per_level_dropped;
            total_nodes_lower_bound_all = total_nodes_lower_bound_all
                .saturating_add(method_nodes)
                .saturating_add(method_dropped)
                .saturating_add(usize::from(method_truncated));
            total_per_level_dropped += method_dropped;
            if method_dropped > 0 {
                method_result["perLevelTruncated"] = json!(true);
                method_result["callersDroppedPerLevel"] = json!(method_dropped);
            }
            if !builder.unresolved_call_reasons.is_empty() {
                append_typescript_diagnostics(&mut method_result, &def_idx, &builder.unverified_member_sites);
                let unresolved_total: usize = builder.unresolved_call_reasons.values().sum();
                method_result["unresolvedCallSites"] = json!(unresolved_total);
                method_result["unresolvedCallReasons"] = json!(&builder.unresolved_call_reasons);
                method_result["unresolvedCallSitesScope"] = json!(unresolved_call_scope(&direction, &builder.unresolved_call_reasons));
                for (reason, count) in &builder.unresolved_call_reasons {
                    *unresolved_call_reasons_all.entry(reason.clone()).or_insert(0) += count;
                }
            }

            if let Some(root) = &root_method {
                method_result["rootMethod"] = root.clone();
            }

            // Nearest-match hint when callTree is empty
            if tree.is_empty()
                && method_result.get("rootResolution").is_none()
                && let Some(h) = generate_callers_hint(method_name, class_filter, &def_idx) {
                    method_result["hint"] = json!(h);
                }

            // Advisory hints — see user-stories/xray-response-hints-for-incomplete-results.md.
            // Truncation guard: skip low-count advisory when this method's result was
            // capped (per-level or total-nodes). See single-method handler for rationale.
            let method_result_truncated = method_truncated || method_dropped > 0;
            let mut advisories: Vec<String> = Vec::new();
            if !resolve_interfaces
                && let Some(h) = interface_vias_caveat(method_name, class_filter, &def_idx)
            {
                advisories.push(h);
            }
            if !method_result_truncated
                && let Some(h) = low_count_caveat(method_name, tree.len())
            {
                advisories.push(h);
            }
            if !advisories.is_empty() {
                method_result["advisories"] = json!(advisories);
            }

            let mut tests_found = builder.tests_found;
            if impact_analysis && !tests_found.is_empty() {
                // Dedup tests
                tests_found.sort_by(|a, b| {
                    let key = |v: &Value| format!("{}.{}.{}",
                        v["class"].as_str().unwrap_or(""),
                        v["method"].as_str().unwrap_or(""),
                        v["file"].as_str().unwrap_or(""));
                    key(a).cmp(&key(b))
                });
                tests_found.dedup_by(|a, b| {
                    a["method"] == b["method"]
                        && a["class"] == b["class"]
                        && a["file"] == b["file"]
                });
                method_result["testsCovering"] = json!(tests_found);
            }
        } else {
            let mut builder = CalleeTreeBuilder {
                ctx: &caller_ctx,
                csharp_imports: CSharpDownImports::default(),
                max_depth,
                visited: VisitedMethods::default(),
                file_cache,
                total_body_lines_emitted,
                total_limit_hit: false,
                per_level_dropped: 0,
                root_page_offset: 0,
                root_page_size: 0,
                root_total_candidates: 0,
                unresolved_call_reasons: std::collections::BTreeMap::new(),
                unverified_member_sites: HashSet::new(),
            };
            let tree = if selected_typescript_roots.len() > 1
                && !legacy_typescript_ambiguous_root
            {
                ambiguous_typescript_roots += 1;
                method_result["rootResolution"] = ambiguous_root_resolution_value(
                    &def_idx,
                    selected_typescript_roots,
                    "ambiguous_typescript_root",
                );
                Vec::new()
            } else if legacy_typescript_ambiguous_root {
                legacy_typescript_roots += 1;
                builder.build(method_name, class_filter, 0)
            } else if let Some(root_definition) = selected_root {
                builder.build_exact_root(
                    method_name,
                    class_filter,
                    0,
                    root_definition,
                )
            } else {
                builder.build(
                    method_name,
                    class_filter,
                    0,
                )
            };
            file_cache = builder.file_cache;
            total_body_lines_emitted = builder.total_body_lines_emitted;
            let method_nodes = node_count.load(std::sync::atomic::Ordering::Relaxed);
            total_nodes_all += method_nodes;

            method_result["nodesInTree"] = json!(count_tree_nodes(&tree));
            method_result["callTree"] = json!(tree);
            let method_truncated = builder.total_limit_hit;
            method_result["truncated"] = json!(method_truncated);
            let method_dropped = builder.per_level_dropped;
            total_nodes_lower_bound_all = total_nodes_lower_bound_all
                .saturating_add(method_nodes)
                .saturating_add(method_dropped)
                .saturating_add(usize::from(method_truncated));
            total_per_level_dropped += method_dropped;
            if method_dropped > 0 {
                method_result["perLevelTruncated"] = json!(true);
                method_result["callersDroppedPerLevel"] = json!(method_dropped);
            }
            if !builder.unresolved_call_reasons.is_empty() {
                append_typescript_diagnostics(&mut method_result, &def_idx, &builder.unverified_member_sites);
                let unresolved_total: usize = builder.unresolved_call_reasons.values().sum();
                method_result["unresolvedCallSites"] = json!(unresolved_total);
                method_result["unresolvedCallReasons"] = json!(&builder.unresolved_call_reasons);
                method_result["unresolvedCallSitesScope"] = json!(unresolved_call_scope(&direction, &builder.unresolved_call_reasons));
                for (reason, count) in &builder.unresolved_call_reasons {
                    *unresolved_call_reasons_all.entry(reason.clone()).or_insert(0) += count;
                }
            }

            if let Some(root) = &root_method {
                method_result["rootMethod"] = root.clone();
            }

            // Nearest-match hint when callTree is empty
            if tree.is_empty()
                && method_result.get("rootResolution").is_none()
                && let Some(h) = generate_callers_hint(method_name, class_filter, &def_idx) {
                    method_result["hint"] = json!(h);
                }
        }

        // Add per-method ambiguity warning
        if let Some(ref warning) = method_warning {
            method_result["warning"] = json!(warning);
        }
        if legacy_typescript_ambiguous_root {
            method_result["warning"] = json!(
                "ambiguityPolicy=legacy traverses ambiguous TypeScript roots and is deprecated for exact analysis."
            );
        }

        results.push(method_result);
    }

    let search_elapsed = search_start.elapsed();
    let mut summary = json!({
        "totalMethods": total_methods,
        "totalNodes": total_nodes_all,
        "searchTimeMs": search_elapsed.as_secs_f64() * 1000.0,
    });
    // Any method truncated = overall truncated
    let any_truncated = results.iter().any(|r| r["truncated"].as_bool().unwrap_or(false));
    if any_truncated {
        summary["truncated"] = json!(true);
    }
    // MINOR-7: aggregate per-level truncation across all methods in the batch
    if total_per_level_dropped > 0 {
        summary["perLevelTruncated"] = json!(true);
        summary["callersDroppedPerLevel"] = json!(total_per_level_dropped);
    }
    if !unresolved_call_reasons_all.is_empty() {
        summary["unresolvedCallSites"] = json!(unresolved_call_reasons_all.values().sum::<usize>());
        summary["unresolvedCallReasons"] = json!(unresolved_call_reasons_all);
    }

    if ambiguous_typescript_roots > 0 {
        summary["resolutionSummary"] = json!({
            "ambiguousRoots": ambiguous_typescript_roots,
        });
    }
    let mut body_accounting = utils::BodyAccounting::default();
    if include_body {
        for result in &results {
            let tree = result["callTree"].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
            let root = result.get("rootMethod");
            body_accounting.merge(compute_body_lines_from_tree(tree, root));
        }
        body_accounting.attach_summary(&mut summary);
    }
    inject_branch_warning(&mut summary, ctx);
    inject_index_degraded(&mut summary, def_idx.worker_panics);
    let shown_nodes: usize = results
        .iter()
        .map(|result| {
            result["callTree"]
                .as_array()
                .map(|nodes| count_tree_nodes(nodes))
                .unwrap_or(0)
        })
        .sum();

    let mut output = json!({
        "results": results,
        "query": {
            "methods": methods,
            "direction": direction,
            "depth": max_depth,
            "maxCallersPerLevel": max_callers_per_level,
            "maxTotalNodes": max_total_nodes,
            "productionOnly": production_only,
            "resolveInterfaces": resolve_interfaces,
        },
        "summary": summary,
    });
    if let Some(cls) = class_filter {
        output["query"]["class"] = json!(cls);
    }
    if impact_analysis {
        output["query"]["impactAnalysis"] = json!(true);
        if impact_analysis_truncated.load(std::sync::atomic::Ordering::Relaxed) {
            output["summary"]["impactAnalysisTruncated"] = json!(true);
            output["summary"]["impactAnalysisTruncatedNote"] = json!(
                "Impact analysis collection was capped to prevent latency blow-up. Some test methods may not be listed. Narrow with class= filter for complete results."
            );
        }
    }

    let mut result_status = build_callers_result_status(
        shown_nodes,
        total_nodes_lower_bound_all,
        any_truncated,
        total_per_level_dropped,
        include_body,
        &body_accounting,
        production_only,
        false,
        methods
            .iter()
            .any(|method| is_sql_routine_query(&def_idx, method, class_filter)),
    );
    attach_unresolved_call_status(
        &mut output,
        &mut result_status,
        &unresolved_call_reasons_all,
    );

    if ambiguous_typescript_roots > 0 {
        result_status["status"] = json!("partial");
        result_status["complete"] = json!(false);
        result_status["safeForExactSemantics"] = json!(false);
        result_status["safeForExhaustiveClaims"] = json!(false);
        if let Some(reasons) = result_status["reasons"].as_array_mut()
            && !reasons.iter().any(|reason| reason == "ambiguous_typescript_root")
        {
            reasons.push(json!("ambiguous_typescript_root"));
        }
        result_status["resolutionCompleteness"] = json!({
            "exact": false,
            "allCallsResolved": false,
            "allStaticTargetsUnique": false,
        });
    }
    if legacy_typescript_roots > 0 {
        mark_legacy_ambiguous_fanout(&mut result_status);
        output["warning"] = json!(
            "ambiguityPolicy=legacy traverses ambiguous TypeScript roots and is deprecated for exact analysis."
        );
    }
    attach_traversal_page_status(
        &mut result_status,
        "methods",
        page_request,
        results.len(),
        total_methods,
        0,
        impact_analysis && direction == "up",
    );
    let output = utils::attach_definition_index_result_status(output, result_status, &def_idx);

    ToolCallResult::success(json_to_string(&output))
}

// ─── Nearest-match hints for callers ─────────────────────────────────

/// Check if method name is ambiguous (exists in multiple classes) and return warning.
/// Returns None if class_filter is set or method exists in 0-1 classes.
fn check_method_ambiguity(
    method_name: &str,
    method_lower: &str,
    class_filter: Option<&str>,
    def_idx: &DefinitionIndex,
) -> Option<String> {
    if class_filter.is_some() {
        return None;
    }
    let name_indices = def_idx.name_index.get(method_lower)?;
    let method_defs: Vec<&DefinitionEntry> = name_indices.iter()
        .filter_map(|&di| def_idx.definitions.get(di as usize))
        .filter(|d| d.kind == DefinitionKind::Method || d.kind == DefinitionKind::Constructor || d.kind == DefinitionKind::Function
            || d.kind == DefinitionKind::StoredProcedure || d.kind == DefinitionKind::SqlFunction)
        .collect();

    let unique_classes: HashSet<&str> = method_defs.iter()
        .filter_map(|d| d.parent.as_deref())
        .collect();

    if unique_classes.len() <= 1 {
        return None;
    }

    let total = unique_classes.len();
    let mut class_list: Vec<&str> = unique_classes.into_iter().collect();
    class_list.sort_unstable();
    const MAX_LISTED: usize = 10;
    if total <= MAX_LISTED {
        Some(format!(
            "Method '{}' found in {} classes: {}. Results may mix callers from different classes. Use 'class' parameter to scope the search.",
            method_name, total, class_list.join(", ")
        ))
    } else {
        let shown: Vec<&str> = class_list.into_iter().take(MAX_LISTED).collect();
        Some(format!(
            "Method '{}' found in {} classes (showing first {}): {}… Use 'class' parameter to scope the search.",
            method_name, total, MAX_LISTED, shown.join(", ")
        ))
    }
}


/// Generate a nearest-match hint when callTree is empty.
/// Checks both method name and class name for typos using Jaro-Winkler similarity.
/// Falls back to a generic hint if both names exist but no call sites were found.
fn generate_callers_hint(
    method_name: &str,
    class_filter: Option<&str>,
    def_idx: &DefinitionIndex,
) -> Option<String> {
    let method_lower = method_name.to_lowercase();
    let mut hint_parts: Vec<String> = Vec::new();

    // A. Nearest method name — check if method exists in index
    let method_exists = def_idx.name_index.get(&method_lower)
        .map(|indices| indices.iter().any(|&i| {
            def_idx.definitions.get(i as usize)
                .is_some_and(|d| matches!(d.kind,
                    DefinitionKind::Method | DefinitionKind::Constructor | DefinitionKind::Function
                    | DefinitionKind::StoredProcedure | DefinitionKind::SqlFunction))
        }))
        .unwrap_or(false);

    if !method_exists {
        let mut best_score = 0.0f64;
        let mut best_name = String::new();
        for (name, indices) in &def_idx.name_index {
            // Only consider callable definitions
            let has_callable = indices.iter().any(|&i| {
                def_idx.definitions.get(i as usize)
                    .is_some_and(|d| matches!(d.kind,
                        DefinitionKind::Method | DefinitionKind::Constructor | DefinitionKind::Function
                        | DefinitionKind::StoredProcedure | DefinitionKind::SqlFunction))
            });
            if !has_callable { continue; }

            let score = name_similarity(&method_lower, name);
            if score > best_score && score > 0.75 {
                best_score = score;
                best_name = name.clone();
            }
        }
        if !best_name.is_empty() {
            hint_parts.push(format!(
                "Method '{}' not found. Nearest match: '{}' (similarity {:.0}%)",
                method_name, best_name, best_score * 100.0
            ));
        }
    }

    // B. Nearest class name (if class filter is set)
    if let Some(cls) = class_filter {
        let cls_lower = cls.to_lowercase();
        // Pre-filter: collect class/interface/struct names from kind_index
        let class_exists = def_idx.name_index.get(&cls_lower)
            .map(|indices| indices.iter().any(|&i| {
                def_idx.definitions.get(i as usize)
                    .is_some_and(|d| matches!(d.kind,
                        DefinitionKind::Class | DefinitionKind::Interface | DefinitionKind::Struct | DefinitionKind::Record))
            }))
            .unwrap_or(false);

        if !class_exists {
            let mut best_score = 0.0f64;
            let mut best_class = String::new();
            for (name, indices) in &def_idx.name_index {
                let has_type = indices.iter().any(|&i| {
                    def_idx.definitions.get(i as usize)
                        .is_some_and(|d| matches!(d.kind,
                            DefinitionKind::Class | DefinitionKind::Interface | DefinitionKind::Struct | DefinitionKind::Record))
                });
                if !has_type { continue; }

                let score = name_similarity(&cls_lower, name);
                if score > best_score && score > 0.75 {
                    best_score = score;
                    best_class = name.clone();
                }
            }
            if !best_class.is_empty() {
                hint_parts.push(format!(
                    "Class '{}' not found. Nearest: '{}' (similarity {:.0}%)",
                    cls, best_class, best_score * 100.0
                ));
            }
        }
    }

    // C. Fallback generic hint — method and class both exist but no callers found
    if hint_parts.is_empty() && class_filter.is_some() {
        hint_parts.push(
            "No callers found. Possible reasons: (1) calls go through extension methods or DI wrappers, (2) class filter is too narrow. Try without 'class' parameter or with the interface name.".to_string()
        );
    }

    if hint_parts.is_empty() {
        None
    } else {
        Some(hint_parts.join(". "))
    }
}

// ─── Cross-index grep references ─────────────────────────────────────

/// Collect all file paths from a call tree (recursive).
/// Used to exclude files already in the call tree from grep references.
fn collect_files_from_tree(tree: &[Value]) -> HashSet<String> {
    let mut files = HashSet::new();
    for node in tree {
        if let Some(f) = node.get("file").and_then(|v| v.as_str()) {
            files.insert(f.to_string());
        }
        // Recurse into sub-callers (direction=up) and sub-callees (direction=down)
        for key in &["callers", "callees", "children"] {
            if let Some(children) = node.get(key).and_then(|v| v.as_array()) {
                files.extend(collect_files_from_tree(children));
            }
        }
    }
    files
}

/// Build grep references: files containing the method name as text
/// but NOT in the call tree. Uses the content index for O(1) lookup.
fn build_grep_references(
    method_name: &str,
    tree_files: &HashSet<String>,
    caller_ctx: &CallerTreeContext<'_>,
) -> (Vec<Value>, bool) {
    let content_index = caller_ctx.content_index;
    let def_index = caller_ctx.def_idx;
    let method_lower = method_name.to_lowercase();
    let postings = match content_index.index.get(&method_lower) {
        Some(p) => p,
        None => return (Vec::new(), false),
    };

    // A3 fix: Collect files where the method is DEFINED to exclude them.
    // The definition file contains the method name in its declaration, which would
    // show up as a false positive in grep references (it's already the root method).
    let definition_file_names: HashSet<String> = if let Some(indices) = def_index.name_index.get(&method_lower) {
        indices.iter()
            .filter_map(|&idx| {
                let def = def_index.definitions.get(idx as usize)?;
                let file_path = def_index.files.get(def.file_id as usize)?;
                Path::new(file_path).file_name()
                    .and_then(|f| f.to_str())
                    .map(|s| s.to_string())
            })
            .collect()
    } else {
        HashSet::new()
    };

    let mut grep_refs: Vec<Value> = Vec::new();
    let mut has_in_scope_code_reference = false;
    for posting in postings {
        if let Some(file) = content_index.files.get(posting.file_id as usize) {
            // Compare by filename only (call tree stores filenames, not full paths).
            // Known limitation (A4): if two files in different directories share the
            // same filename and one is in the call tree, the other is also excluded.
            // This is a rare edge case; a proper fix would require storing full paths
            // in call tree nodes.
            let fname = Path::new(file).file_name()
                .and_then(|f| f.to_str())
                .unwrap_or(file);
            if !tree_files.contains(fname) && !definition_file_names.contains(fname) {
                if caller_ctx.passes_file_filters(file)
                    && def_index.path_to_id.contains_key(&crate::path_identity_key(Path::new(file)))
                {
                    has_in_scope_code_reference = true;
                }
                grep_refs.push(json!({
                    "file": file,
                    "tokenCount": posting.lines.len(),
                }));
            }
        }
    }
    (grep_refs, has_in_scope_code_reference)
}

// ─── Internal helpers ───────────────────────────────────────────────

/// Methods already expanded in one call tree.
///
/// A key without a definition covers every method with that key. Otherwise only the
/// listed definitions are covered, because the key (class, method and line) can be
/// the same for methods in different files.
#[derive(Default)]
struct VisitedMethods {
    methods: HashMap<String, Option<HashSet<u32>>>,
    /// C# method the whole `up` query starts from, when it is one exact definition.
    exact_csharp_root: Option<u32>,
    exact_ts_definition: Option<u32>,
}

impl VisitedMethods {
    /// Returns `false` if the method was already expanded.
    fn insert(&mut self, key: String, definition: Option<u32>) -> bool {
        match self.methods.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(definition.map(|index| HashSet::from([index])));
                true
            }
            Entry::Occupied(mut entry) => match (entry.get_mut(), definition) {
                (Some(definitions), Some(index)) => definitions.insert(index),
                _ => false,
            },
        }
    }

    fn len(&self) -> usize {
        self.methods.values().map(|definitions| definitions.as_ref().map_or(1, HashSet::len)).sum()
    }
}

/// The exact C# root or a caller below it with the same class and method name.
struct CSharpNamesake {
    definition: u32,
    /// Other methods with this name in the same type.
    other_overloads: Vec<u32>,
    /// Other types that declare this method with the same parameters.
    types_with_same_shape: HashSet<CSharpStringId>,
    /// Lowercase short names of base types and interfaces whose calls can run this method.
    reaching_types: HashSet<String>,
}

fn is_typescript_definition(def_idx: &DefinitionIndex, definition: u32) -> bool {
    def_idx.definitions.get(definition as usize)
        .and_then(|definition| def_idx.files.get(definition.file_id as usize))
        .and_then(|file| Path::new(file).extension())
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("ts") || extension.eq_ignore_ascii_case("tsx")
        })
}

/// CALL-V-001: build the lowercase lookup map from
/// `def_idx.extension_methods` (`method_lower → [class_lower, ...]`).
/// Called once per `xray_callers` request before the recursive tree build.
fn build_extension_methods_lower(
    def_idx: &DefinitionIndex,
) -> HashMap<String, Vec<String>> {
    def_idx
        .extension_methods
        .iter()
        .map(|(method, classes)| {
            (
                method.to_lowercase(),
                classes.iter().map(|c| c.to_lowercase()).collect(),
            )
        })
        .collect()
}

struct CallerLimits {
    max_callers_per_level: usize,
    max_total_nodes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolutionPolicy {
    DirectOnly,
    ExpandInterfaceImplementations,
}

impl ResolutionPolicy {
    fn expands_interface_implementations(self) -> bool {
        matches!(self, Self::ExpandInterfaceImplementations)
    }
}

impl From<bool> for ResolutionPolicy {
    fn from(resolve_interfaces: bool) -> Self {
        if resolve_interfaces {
            Self::ExpandInterfaceImplementations
        } else {
            Self::DirectOnly
        }
    }
}


fn try_reserve_graph_node(
    node_count: &AtomicUsize,
    max_total_nodes: usize,
    total_limit_hit: &mut bool,
) -> bool {
    let mut current = node_count.load(std::sync::atomic::Ordering::Relaxed);
    loop {
        if current >= max_total_nodes {
            // Filling the cap remains complete until another eligible node is found.
            *total_limit_hit = true;
            return false;
        }
        match node_count.compare_exchange_weak(
            current,
            current + 1,
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
        ) {
            Ok(_) => return true,
            Err(observed) => current = observed,
        }
    }
}

/// Shared context for caller/callee tree building.
/// Reduces parameter count from 13 to 6 in build_caller_tree.
struct CallerTreeContext<'a> {
    content_index: &'a ContentIndex,
    def_idx: &'a DefinitionIndex,
    ext_filter: &'a str,
    resolution_policy: ResolutionPolicy,
    limits: &'a CallerLimits,
    node_count: &'a AtomicUsize,
    include_body: bool,
    include_doc_comments: bool,
    max_body_lines: usize,
    max_total_body_lines: usize,
    impact_analysis: bool,
    /// Set to true when impact_analysis collection was truncated due to cap
    impact_analysis_truncated: &'a AtomicBool,
    /// Pre-computed exclude dir patterns (avoids per-file allocations)
    exclude_patterns: super::utils::ExcludePatterns,
    /// Pre-lowercased, separator-normalized exclude file substrings
    exclude_file_lower: Vec<String>,
    /// Pre-split extension filter list
    ext_filter_list: Vec<String>,
    /// CALL-V-001: pre-computed lowercase extension-method lookup
    /// (`method_lower → [class_lower, ...]`). Built once per request from
    /// `def_idx.extension_methods` to make the hot-path verify check O(1)
    /// instead of an O(N) linear scan over every extension method in the
    /// index. On C# repos with thousands of extension methods this dominated
    /// `xray_callers` latency. Owned because the multi-method handler also
    /// clones `exclude_patterns`/`ext_filter_list` per method, and the
    /// per-iteration cost is small (≤5 ms on a 5 k-extension index).
    extension_methods_lower: HashMap<String, Vec<String>>,
    production_only: bool,
}

fn passes_caller_file_filters(
    file_path: &str,
    production_only: bool,
    exclude_patterns: &super::utils::ExcludePatterns,
    exclude_file_lower: &[String],
    ext_filter_list: &[String],
) -> bool {
    if production_only && is_test_file(file_path) {
        return false;
    }

    let matches_ext = std::path::Path::new(file_path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ext_filter_list.iter().any(|allowed| extension.eq_ignore_ascii_case(allowed))
        });
    if !matches_ext {
        return false;
    }

    if !exclude_patterns.is_empty() || !exclude_file_lower.is_empty() {
        let path_lower = utils::normalize_path_sep(file_path).to_lowercase();
        if exclude_patterns.matches(&path_lower) {
            return false;
        }
        if exclude_file_lower.iter().any(|excluded| path_lower.contains(excluded.as_str())) {
            return false;
        }
    }

    true
}

#[cfg(test)]
impl CallerTreeContext<'_> {
    /// Test-only default with "cs" ext filter and empty excludes.
    /// Override specific fields with struct update syntax:
    /// `CallerTreeContext { ext_filter: "ts", ..CallerTreeContext::test_default(&ci, &di, &l, &nc) }`
    fn test_default<'a>(
        content_index: &'a ContentIndex,
        def_idx: &'a DefinitionIndex,
        limits: &'a CallerLimits,
        node_count: &'a AtomicUsize,
        impact_truncated: &'a AtomicBool,
    ) -> CallerTreeContext<'a> {
        CallerTreeContext {
            content_index,
            def_idx,
            ext_filter: "cs",
            resolution_policy: ResolutionPolicy::ExpandInterfaceImplementations,
            limits,
            node_count,
            include_body: false,
            include_doc_comments: false,
            max_body_lines: 0,
            max_total_body_lines: 0,
            impact_analysis: false,
            impact_analysis_truncated: impact_truncated,
            exclude_patterns: super::utils::ExcludePatterns::from_dirs(&[]),
            exclude_file_lower: vec![],
            ext_filter_list: super::utils::prepare_ext_filter("cs"),
            extension_methods_lower: build_extension_methods_lower(def_idx),
            production_only: false,
        }
    }
}

impl CallerTreeContext<'_> {
    /// Optimized file filter using pre-computed patterns.
    fn passes_file_filters(&self, file_path: &str) -> bool {
        passes_caller_file_filters(
            file_path,
            self.production_only,
            &self.exclude_patterns,
            &self.exclude_file_lower,
            &self.ext_filter_list,
        )
    }
}

/// Find the containing method for a given file_id and line number in the definition index.
/// Returns `(name, parent, line_start, definition_index)`.
pub(crate) fn find_containing_method(
    def_idx: &DefinitionIndex,
    file_id: u32,
    line: u32,
) -> Option<(String, Option<String>, u32, u32)> {
    let def_indices = def_idx.file_index.get(&file_id)?;

    let mut best: Option<(u32, &DefinitionEntry)> = None;
    for &di in def_indices {
        if let Some(def) = def_idx.definitions.get(di as usize) {
            if def_idx.ts_method_declaration(file_id, di).is_some() {
                continue;
            }
            match def.kind {
                DefinitionKind::Method | DefinitionKind::Constructor | DefinitionKind::Property | DefinitionKind::Function
                | DefinitionKind::StoredProcedure | DefinitionKind::SqlFunction => {}
                _ => continue,
            }
            if def.line_start <= line && def.line_end >= line {
                if let Some((_, current_best)) = best {
                    if (def.line_end - def.line_start) < (current_best.line_end - current_best.line_start) {
                        best = Some((di, def));
                    }
                } else {
                    best = Some((di, def));
                }
            }
        }
    }

    best.map(|(di, d)| (d.name.clone(), d.parent.clone(), d.line_start, di))
}

/// Pre-compute which content index file_ids contain the parent class token.
/// Filters out files that use the same method name but from a different class.
/// Handles class name, interface name (IClassName), DI implementations, and trigram substring matching.
fn resolve_parent_file_ids(
    parent_class: &str,
    ctx: &CallerTreeContext,
) -> Option<HashSet<u32>> {
    let content_index = ctx.content_index;
    let def_idx = ctx.def_idx;

    let cls_lower = parent_class.to_lowercase();
    let mut file_ids: HashSet<u32> = HashSet::new();

    // Add files containing the class name directly
    if let Some(postings) = content_index.index.get(&cls_lower) {
        file_ids.extend(postings.iter().map(|p| p.file_id));
    }

    if let Some(indices) = def_idx.name_index.get(&cls_lower) {
        for &index in indices {
            let Some(definition) = def_idx.definitions.get(index as usize) else { continue };
            if !matches!(
                definition.kind,
                DefinitionKind::Class | DefinitionKind::Struct | DefinitionKind::Record
            ) {
                continue;
            }
            for base_type in &definition.base_types {
                let base_type_lower = base_type
                    .split('<')
                    .next()
                    .unwrap_or(base_type)
                    .trim()
                    .to_lowercase();
                let simple_base_type = base_type_lower
                    .rsplit('.')
                    .next()
                    .unwrap_or(&base_type_lower);
                if let Some(postings) = content_index.index.get(simple_base_type) {
                    file_ids.extend(postings.iter().map(|posting| posting.file_id));
                }
            }
        }
    }

    // Also check for interface name (IClassName pattern for DI)
    let interface_name = format!("i{}", cls_lower);
    if let Some(postings) = content_index.index.get(&interface_name) {
        file_ids.extend(postings.iter().map(|p| p.file_id));
    }

    // Fuzzy DI: find implementations of I{ClassName} via base_type_index
    // and add files containing those implementation class names
    let impls = find_implementations_of_interface(def_idx, &interface_name);
    for impl_lower in &impls {
        if let Some(postings) = content_index.index.get(impl_lower) {
            file_ids.extend(postings.iter().map(|p| p.file_id));
        }
    }
    // Also find implementations of the class itself (if cls IS an interface)
    let impls_of_cls = find_implementations_of_interface(def_idx, &cls_lower);
    for impl_lower in &impls_of_cls {
        if let Some(postings) = content_index.index.get(impl_lower) {
            file_ids.extend(postings.iter().map(|p| p.file_id));
        }
    }

    // Trigram substring matching: find files where class name appears as a
    // SUBSTRING of another token (e.g. m_storageIndexManager, _storageIndexManager).
    collect_substring_file_ids(&cls_lower, content_index, &mut file_ids);
    collect_substring_file_ids(&interface_name, content_index, &mut file_ids);

    if file_ids.is_empty() { None } else { Some(file_ids) }
}

/// Expand caller tree via interface implementations (direction = "up", depth == 0 only).
/// Finds related interfaces for the target class, then recursively searches for callers
/// of the method through interface implementations.
struct CallerTreeBuilder<'a> {
    ctx: &'a CallerTreeContext<'a>,
    max_depth: usize,
    visited: VisitedMethods,
    file_cache: HashMap<String, Option<super::utils::BodySource>>,
    total_body_lines_emitted: usize,
    /// Callers already counted at the root. Interface expansion can find them again.
    root_accounted_callers: HashSet<u32>,
    total_limit_hit: bool,
    tests_found: Vec<Value>,
    /// MINOR-7: counts callers dropped by per-level `maxCallersPerLevel` truncation.
    /// Exposed in the summary as `perLevelTruncated` / `callersDroppedPerLevel` so
    /// LLM clients can distinguish "full result set" from "result set that was capped".
    per_level_dropped: usize,
    root_page_offset: usize,
    root_page_size: usize,
    root_total_candidates: usize,
    /// Per-class cache of `interfaces_declaring_method` results. Keyed by
    /// `(class_lower, method_lower)`. Mid-tree interface expansion calls this
    /// once per (class, method) node to gate interface expansion; the
    /// cache keeps cost O(unique pairs) instead of O(nodes).
    interface_lookup_cache: HashMap<(String, String), Vec<String>>,
    unresolved_call_reasons: std::collections::BTreeMap<String, usize>,
    unverified_member_sites: HashSet<(u32, usize)>,
}

impl CallerTreeBuilder<'_> {
    /// Cached lookup over `interfaces_declaring_method`. Used by mid-tree
    /// interface expansion to gate the implementation walk per node — the
    /// helper itself is cheap, but skipping the call when the gate would be
    /// empty avoids the heavier work of scanning `name_index[method_lower]`
    /// for popular method names.
    fn cached_interfaces_declaring(
        &mut self,
        class: &str,
        method_lower: &str,
    ) -> &Vec<String> {
        let key = (class.to_lowercase(), method_lower.to_string());
        if !self.interface_lookup_cache.contains_key(&key) {
            let v = interfaces_declaring_method(class, method_lower, self.ctx.def_idx);
            self.interface_lookup_cache.insert(key.clone(), v);
        }
        &self.interface_lookup_cache[&key]
    }
}

/// Sibling searches share a visible depth, but not their caller limits or ordering.
#[derive(Default)]
struct InterfaceWalk {
    pending: Vec<u32>,
    interfaces: Option<HashMap<String, usize>>,
    definition_locations: Option<HashSet<(u32, u32)>>,
    definition_files: HashMap<u32, Option<u32>>,
    overload: Option<CSharpNamesake>,
    excluded_calls: HashMap<(u32, usize), bool>,
    containing_methods: HashMap<(u32, u32), Option<u32>>,
    exact_ts_graph_root: Option<u32>,
    unverified_ts_overloads: HashSet<(u32, usize)>,
    unverified_ts_dispatch: HashSet<(u32, usize)>,
}

impl InterfaceWalk {
    fn declaring_interfaces(def_idx: &DefinitionIndex, method_lower: &str) -> HashMap<String, usize> {
        let mut interfaces = HashMap::new();
        let mut generic = HashMap::new();
        for (order, &di) in def_idx.name_index.get(method_lower).into_iter().flatten().enumerate() {
            let Some(def) = def_idx.definitions.get(di as usize) else { continue };
            if !matches!(def.kind, DefinitionKind::Method | DefinitionKind::Constructor
                | DefinitionKind::Function | DefinitionKind::StoredProcedure | DefinitionKind::SqlFunction)
            {
                continue;
            }
            let Some(parent) = &def.parent else { continue };
            let name = parent.to_lowercase();
            if interfaces.contains_key(&name) { continue; }
            for &index in def_idx.name_index.get(&name).into_iter().flatten() {
                let Some(owner) = def_idx.definitions.get(index as usize) else { continue };
                if owner.kind != DefinitionKind::Interface { continue; }
                interfaces.insert(name.clone(), order);
                if csharp_type_definition_is_generic(owner) {
                    generic.insert(name.clone(), order);
                }
            }
        }
        // Keep constructed bases distinct. Only an open interface query spans all
        // type arguments; a concrete class reaches just the bases it declares.
        if !generic.is_empty() {
            for base in def_idx.base_type_index.keys() {
                if let Some((owner, _)) = base.split_once('<')
                    && let Some(&order) = generic.get(owner)
                {
                    interfaces.insert(base.clone(), order);
                }
            }
        }
        interfaces
    }

    fn schedule(
        &mut self,
        def_idx: &DefinitionIndex,
        method_lower: &str,
        parent_class: Option<&str>,
    ) {
        // Consume each interface once even if several implementations lead back to it.
        let interfaces = self.interfaces.get_or_insert_with(|| Self::declaring_interfaces(def_idx, method_lower));
        if interfaces.is_empty() { return; }

        // Pre-compute which interfaces are related to the target class
        let mut next = if let Some(pc) = parent_class {
            let pc_lower = pc.to_lowercase();
            let mut related = HashSet::new();
            // I-prefix variant: Foo → IFoo
            related.insert(format!("i{}", pc_lower));
            // Reverse: if target is IFoo, also consider Foo-related interfaces
            if pc_lower.starts_with('i') && pc_lower.len() > 1 {
                related.insert(pc_lower[1..].to_string());
            }
            // Target class's own base_types (interfaces it implements)
            if let Some(indices) = def_idx.name_index.get(&pc_lower) {
                for &idx in indices {
                    if let Some(d) = def_idx.definitions.get(idx as usize)
                        && matches!(d.kind, DefinitionKind::Class | DefinitionKind::Struct | DefinitionKind::Record) {
                            related.extend(d.base_types.iter().map(|bt| bt.to_lowercase()));
                        }
                }
            }
            // Find implementations of the target class via base_type_index
            related.extend(find_implementations_of_interface(def_idx, &pc_lower));
            // Also find implementations of I{ClassName}
            let iface_name = format!("i{}", pc_lower);
            related.extend(find_implementations_of_interface(def_idx, &iface_name));
            // Also include the target class itself (it could be an interface)
            if interfaces.contains_key(&pc_lower) {
                related.extend(interfaces.keys().filter(|name| {
                    name.split_once('<').is_some_and(|(owner, _)| owner == pc_lower)
                }).cloned());
            }
            related.insert(pc_lower);
            related.into_iter().filter_map(|name| {
                interfaces.remove(&name).map(|order| (name, order))
            }).collect::<Vec<_>>()
        } else {
            interfaces.drain().collect()
        };

        // All constructions share their declaration's order. A later implementation
        // of both IHandler<Foo> and IHandler<Bar> must not bridge Foo to Bar.
        let selected_generics: HashSet<_> = next.iter()
            .filter_map(|(name, order)| name.contains('<').then_some(*order))
            .collect();
        if !selected_generics.is_empty() {
            interfaces.retain(|name, order| !name.contains('<') || !selected_generics.contains(order));
        }

        // Reverse pushes preserve depth-first order for pagination.
        next.sort_unstable_by(|(a, i), (b, j)| i.cmp(j).then_with(|| a.cmp(b)));
        for (name, _) in next.into_iter().rev() {
            let Some(implementations) = def_idx.base_type_index.get(&name) else { continue };
            self.pending.extend(implementations.iter().rev().copied().filter(|&di| {
                def_idx.definitions.get(di as usize).is_some_and(|def| {
                    matches!(def.kind, DefinitionKind::Class | DefinitionKind::Struct)
                })
            }));
        }
    }
}

/// Collect file_ids from the content index where `term` appears as a SUBSTRING of
/// another token. Uses the trigram index for fast O(k) lookup.
/// Handles field naming patterns like m_storageIndexManager, _storageIndexManager, etc.
/// No-op if the trigram index is empty or the term is shorter than 3 chars.
fn collect_substring_file_ids(
    term: &str,
    content_index: &ContentIndex,
    file_ids: &mut HashSet<u32>,
) {
    let trigram_idx = &content_index.trigram;
    if term.chars().count() < 3 { return; }
    for tok in find_matching_tokens_for_term(term, trigram_idx) {
        if tok.len() > term.len() && let Some(postings) = content_index.index.get(tok) {
            file_ids.extend(postings.iter().map(|p| p.file_id));
        }
    }
}

/// Verifies that a call on a specific line actually targets the expected class.
/// Uses pre-computed call-site data from the definition index.
///
/// Returns true if:
/// - The call-site has a receiver_type matching target_class (direct, interface I-prefix, or inheritance)
/// - The call-site has no receiver_type AND the caller is in the same class or inherits from target
/// - No call-site data exists (graceful fallback — don't filter what we can't verify)
/// - target_class is None (no filtering needed)
///
/// Returns false if:
/// - The call-site has a receiver_type that does NOT match target_class
enum ExactTargetReferenceResolution {
    Exact,
    Ambiguous(Vec<u32>),
    TypeScript { confirmed: bool, overloads: Vec<usize>, dispatch: Vec<usize> },
    NotFound,
}

enum PartialReceiver<'a> {
    Typed(CSharpStringId, &'a str),
    Uncertain,
}

// Join the active declarations at query time: editing one part must not leave
// a stale inferred type on calls in unchanged files.
fn partial_receiver(
    index: &DefinitionIndex,
    caller: u32,
    ordinal: usize,
) -> Option<PartialReceiver<'_>> {
    let semantics = &index.csharp_semantics;
    let file = index.definitions.get(caller as usize)?.file_id;
    let receivers = semantics.partial_receivers.get(&file)?;
    let shape = semantics.call_shape(caller, ordinal)?;
    let shadowed = receivers.get(&(shape.source_start, shape.source_end))?;
    let owner = semantics.callable_for_definition(caller)?.qualified_parent;
    let name = index.method_calls.get(&caller)?.get(ordinal)?.receiver_type.as_deref()?;
    let mut fields = index.name_index.get(&name.to_lowercase())?.iter().filter_map(|id| {
        let &(parent, ty) = semantics.partial_fields.get(id)?;
        let field = index.definitions.get(*id as usize)?;
        (parent == owner && field.name == name && field.file_id != file).then_some(ty)
    });
    let Some(ty) = fields.next()? else { return Some(PartialReceiver::Uncertain) };
    if *shadowed || fields.next().is_some() {
        return Some(PartialReceiver::Uncertain);
    }
    Some(PartialReceiver::Typed(ty, semantics.strings.get(ty)?))
}

fn with_field_type(call: &CallSite, ty: &str) -> CallSite {
    CallSite {
        receiver_type: Some(ty.to_string()),
        receiver_is_generic: csharp_type_owner_name(ty).1,
        ..call.clone()
    }
}

fn resolve_exact_target_reference(
    def_idx: &DefinitionIndex,
    caller_di: u32,
    call_line: u32,
    method_name: &str,
    target: (u32, Option<u32>),
    policy: ResolutionPolicy,
    production_only: bool,
) -> ExactTargetReferenceResolution {
    let (target_definition, selected_ts) = target;
    let Some(call_sites) = def_idx.method_calls.get(&caller_di) else {
        return ExactTargetReferenceResolution::NotFound;
    };
    let caller_parent = def_idx.definitions.get(caller_di as usize)
        .and_then(|definition| definition.parent.as_deref());
    let method_name_lower = method_name.to_lowercase();
    let mut ambiguous = Vec::new();
    let mut confirmed_ts = false;
    let mut unverified_overloads = Vec::new();
    let mut unverified_dispatch = Vec::new();
    for (ordinal, call) in call_sites.iter().enumerate().filter(|(_, call)| {
        call.line == call_line && call.method_name.to_lowercase() == method_name_lower
    }) {
        if selected_ts.is_some() {
            let target = &def_idx.definitions[target_definition as usize];
            if target.kind == DefinitionKind::Constructor && def_idx.ts_overload_group(target_definition).is_none() {
                if let Some(owner_line) = def_idx.ts_invocation_shape(caller_di, ordinal)
                    .and_then(|shape| shape.constructor_owner_line)
                    && def_idx.definitions[caller_di as usize].file_id == target.file_id
                    && target.parent.as_deref() == Some(call.method_name.as_str())
                    && def_idx.file_index.get(&target.file_id).into_iter().flatten().any(|&id| {
                        let owner = &def_idx.definitions[id as usize];
                        owner.kind == DefinitionKind::Class && owner.name == call.method_name
                            && owner.line_start == owner_line && owner.line_start <= target.line_start
                            && owner.line_end >= target.line_end
                    })
                {
                    confirmed_ts = true;
                }
                continue;
            }
        }
        match resolve_call_site_for_graph(
            call,
            def_idx,
            caller_di,
            ordinal,
            caller_parent,
            policy,
            production_only,
        ) {
            CSharpCallResolution::Resolved(candidates) if candidates.contains(&target_definition) => {
                if let Some(selected) = selected_ts {
                    match def_idx.ts_symbol_overload_matches(selected, target_definition, caller_di, ordinal) {
                        Some(true) => {}
                        Some(false) => continue,
                        None => {
                            unverified_overloads.push(ordinal);
                            continue;
                        }
                    }
                    let direct = |id: u32| {
                        let definition = &def_idx.definitions[id as usize];
                        is_typescript_definition(def_idx, id) && call.receiver_type.as_deref()
                            .and_then(|receiver| receiver.split('<').next()) == definition.parent.as_deref()
                            && definition.parent.is_some()
                    };
                    let unique = candidates.len() == 1
                        && (call.call_kind != CallSiteKind::TypeScriptMember || call.receiver_type.is_none());
                    let declared = direct(target_definition)
                        && candidates.iter().copied().filter(|&id| direct(id)).count() == 1;
                    if !unique && !declared {
                        unverified_dispatch.push(ordinal);
                        continue;
                    }
                    confirmed_ts = true;
                } else {
                    return ExactTargetReferenceResolution::Exact;
                }
            }
            CSharpCallResolution::Ambiguous(candidates) if candidates.contains(&target_definition) => {
                if let Some(selected) = selected_ts {
                    match def_idx.ts_symbol_overload_matches(selected, target_definition, caller_di, ordinal) {
                        Some(true) => unverified_dispatch.push(ordinal),
                        Some(false) => {}
                        None => unverified_overloads.push(ordinal),
                    }
                } else {
                    ambiguous.extend(candidates);
                }
            }
            _ => {}
        }
    }
    if selected_ts.is_some() {
        ExactTargetReferenceResolution::TypeScript {
            confirmed: confirmed_ts, overloads: unverified_overloads, dispatch: unverified_dispatch,
        }
    } else if ambiguous.is_empty() {
        ExactTargetReferenceResolution::NotFound
    } else {
        ambiguous.sort_unstable();
        ambiguous.dedup();
        ExactTargetReferenceResolution::Ambiguous(ambiguous)
    }
}


#[cfg(test)]
fn verify_call_site_target(
    def_idx: &DefinitionIndex,
    caller_di: u32,
    call_line: u32,
    method_name: &str,
    target_class: Option<&str>,
    extension_methods_lower: Option<&HashMap<String, Vec<String>>>,
) -> bool {
    verify_call_site_target_with_policy(
        def_idx,
        caller_di,
        call_line,
        method_name,
        target_class,
        |_, _| true,
        false,
        extension_methods_lower,
        ResolutionPolicy::ExpandInterfaceImplementations,
    )
}

#[allow(clippy::too_many_arguments)]
fn verify_call_site_target_with_policy(
    def_idx: &DefinitionIndex,
    caller_di: u32,
    call_line: u32,
    method_name: &str,
    target_class: Option<&str>,
    mut accepts_call: impl FnMut(usize, &CallSite) -> bool,
    production_only: bool,
    // CALL-V-001: optional pre-computed lowercase lookup
    // (`method_lower → [class_lower, ...]`) for `def_idx.extension_methods`.
    // When `Some`, the extension-method check is O(1); when `None`, falls
    // back to the original O(N) linear scan. Builder hot-path passes
    // `Some(&context.extension_methods_lower)`; unit tests pass `None`
    // to keep their fixtures one-liners.
    extension_methods_lower: Option<&HashMap<String, Vec<String>>>,
    policy: ResolutionPolicy,
) -> bool {
    // Get call sites for the caller method from the definition index
    let call_sites = match def_idx.method_calls.get(&caller_di) {
        Some(cs) => cs,
        None => return false, // no call-site data → reject (parser covers all patterns now)
    };

    // Find call sites on the specified line with the matching method name
    let method_name_lower = method_name.to_lowercase();
    let matching_calls: Vec<_> = call_sites
        .iter()
        .enumerate()
        .filter(|(_, cs)| {
            cs.line == call_line && cs.method_name.to_lowercase() == method_name_lower
                && cs.call_kind.typescript_import().is_none() && cs.call_kind.jsx_column().is_none()
        })
        .collect();

    // If no call-site data found on this line, the content index matched a
    // declaration, comment, string, or another non-call occurrence.
    if matching_calls.is_empty() {
        return false;
    }

    // Unscoped TypeScript queries still require a parser-resolved target.
    // This rejects imported, dynamic, unresolved-local, and unknown-global
    // bare calls even when no matching root definition exists.
    let target_class = match target_class {
        Some(target_class) => target_class,
        None => {
            let typed_typescript_call = matching_calls.iter().any(|(_, call)| {
                matches!(
                    call.call_kind,
                    CallSiteKind::TypeScriptSameFile { .. }
                        | CallSiteKind::TypeScriptLocalCallable { .. }
                        | CallSiteKind::TypeScriptMember
                        | CallSiteKind::TypeScriptAnalysisIncomplete
                        | CallSiteKind::TypeScriptDynamicCallableParameter
                        | CallSiteKind::TypeScriptUnresolvedLocal
                        | CallSiteKind::TypeScriptUnknownGlobal
                )
            });
            if !typed_typescript_call {
                return true;
            }
            let caller_parent = def_idx
                .definitions
                .get(caller_di as usize)
                .and_then(|definition| definition.parent.as_deref());
            return matching_calls.into_iter()
                .any(|(ordinal, call)| {
                    matches!(
                        resolve_call_site_for_graph(
                            call,
                            def_idx,
                            caller_di,
                            ordinal,
                            caller_parent,
                            policy,
                            production_only,
                        ),
                        CSharpCallResolution::Resolved(candidates) if !candidates.is_empty()
                    )
                });
        }
    };

    let target_lower = target_class.to_lowercase();
    let target_is_interface = is_interface_type(def_idx, &target_lower);
    // Also prepare interface variant: "IFoo" for "Foo"
    let target_interface = format!("i{}", target_lower);

    // Get the caller method's definition to check parent class
    let caller_def = match def_idx.definitions.get(caller_di as usize) {
        Some(d) => d,
        None => return true,
    };
    let caller_parent = caller_def.parent.as_deref();

    // Get target class's base_types for inheritance check
    let target_base_types: Vec<String> = def_idx
        .name_index
        .get(&target_lower)
        .map(|indices| {
            indices
                .iter()
                .filter_map(|&di| def_idx.definitions.get(di as usize))
                .filter(|d| {
                    matches!(
                        d.kind,
                        DefinitionKind::Class | DefinitionKind::Struct | DefinitionKind::Record
                    )
                })
                .flat_map(|d| d.base_types.iter().map(|bt| bt.to_lowercase()))
                .collect()
        })
        .unwrap_or_default();

    // Check if the target class is an extension class for this method.
    // Extension methods can be called on any type (e.g., token.IsValidClrValue()
    // where IsValidClrValue is defined in static class TokenExtensions).
    // If the target class defines this method as an extension method, accept
    // any call site with a matching method name regardless of receiver type.
    //
    // CALL-V-001: prefer the pre-computed lowercase lookup when the builder
    // supplies one — that turns the per-call-site check from O(N) over every
    // extension method in the index into O(1). Tests can still call with
    // `None` and pay the linear scan to keep their fixtures small.
    let extension = if let Some(lookup) = extension_methods_lower {
        lookup.get(&method_name_lower).is_some_and(|classes| classes.contains(&target_lower))
    } else {
        def_idx.extension_methods.iter().any(|(ext_method, ext_classes)| {
            ext_method.eq_ignore_ascii_case(method_name)
                && ext_classes.iter().any(|c| c.eq_ignore_ascii_case(target_class))
        })
    };

    let receiver_matches = |cs: &CallSite| {
        match &cs.receiver_type {
            Some(rt) => {
                let (rt_owner, _) = csharp_type_owner_name(rt);
                let rt_owner = rt_owner.rsplit('.').next().unwrap_or(&rt_owner);
                let rt_lower = rt_owner.to_lowercase();
                // Direct match
                if rt_lower == target_lower {
                    return true;
                }
                // DirectOnly excludes interface↔implementation matching but preserves
                // ordinary concrete inheritance checks below.
                if !policy.expands_interface_implementations()
                    && target_is_interface != is_interface_type(def_idx, &rt_lower)
                {
                    return false;
                }
                // Interface match: receiver is IFoo, target is Foo
                if rt_lower == target_interface {
                    return true;
                }
                // Reverse interface: receiver is Foo, target is IFoo.
                // CALL-V-004: use `strip_prefix` instead of byte-index `[1..]`
                // to stay safe if `target_lower` ever contains a multi-byte
                // character that lowercases to one starting with 'i' (Turkish
                // dotless-İ → i\u{307} edge case). Behavior identical for the
                // ASCII identifiers we see today.
                if target_lower.strip_prefix('i').is_some_and(|s| rt_lower == s)
                {
                    return true;
                }
                // Inheritance: target class has base_types containing the receiver_type
                if target_base_types.contains(&rt_lower) {
                    return true;
                }
                // Fuzzy DI interface matching: IDataModelService → DataModelWebService
                // Check if target_class is an implementation of the receiver interface
                // NOTE: pass original-case values — is_implementation_of checks for
                // uppercase 'I' prefix and would always fail on lowercased inputs.
                if is_implementation_of(target_class, rt_owner) {
                    return true;
                }
                // Reverse: receiver is the implementation, target is the interface
                if is_implementation_of(rt_owner, target_class) {
                    return true;
                }
            }
            None => {
                // No receiver type — accept if caller is in the same class or a subclass
                if let Some(cp) = caller_parent {
                    let cp_lower = cp.to_lowercase();
                    if cp_lower == target_lower || cp_lower == target_interface {
                        return true;
                    }
                    if !policy.expands_interface_implementations() && target_is_interface {
                        return false;
                    }
                    // Check if caller's class inherits from target
                    let caller_inherits = def_idx
                        .name_index
                        .get(&cp_lower)
                        .map(|indices| {
                            indices.iter().any(|&di| {
                                def_idx
                                    .definitions
                                    .get(di as usize)
                                    .is_some_and(|d| {
                                        matches!(
                                            d.kind,
                                            DefinitionKind::Class
                                                | DefinitionKind::Struct
                                                | DefinitionKind::Record
                                        ) && d
                                            .base_types
                                            .iter()
                                            .any(|bt| bt.to_lowercase() == target_lower)
                                    })
                            })
                        })
                        .unwrap_or(false);
                    if caller_inherits {
                        return true;
                    }
                }
                // No receiver + different class + no inheritance → false positive
            }
        }
        false
    };
    // Resolve overloads only for a matching receiver, and on that same call even
    // when the line contains several invocations of the method.
    matching_calls.into_iter().any(|(ordinal, call)| {
        let typed;
        let call = match partial_receiver(def_idx, caller_di, ordinal) {
            Some(PartialReceiver::Typed(_, ty)) => {
                typed = with_field_type(call, ty);
                &typed
            }
            Some(PartialReceiver::Uncertain) => return extension && accepts_call(ordinal, call),
            None => call,
        };
        (extension || receiver_matches(call)) && accepts_call(ordinal, call)
    })
}

/// Build a JSON object describing the root method (the method being searched for).
/// Includes body if includeBody is true. Returns None if the method is not found in the definition index.
#[allow(clippy::too_many_arguments)]
fn build_root_method_info(
    method_lower: &str,
    class_filter: Option<&str>,
    def_idx: &DefinitionIndex,
    root_definition: Option<u32>,
    file_cache: &mut HashMap<String, Option<super::utils::BodySource>>,
    total_body_lines_emitted: &mut usize,
    max_body_lines: usize,
    max_total_body_lines: usize,
    include_doc_comments: bool,
    body_line_start: Option<u32>,
    body_line_end: Option<u32>,
) -> Option<Value> {
    let exact_indices = root_definition.map(|definition| vec![definition]);
    let name_indices = match exact_indices.as_deref() {
        Some(indices) => indices,
        None => def_idx.name_index.get(method_lower)?,
    };

    // Find the best matching method definition
    for &di in name_indices {
        let def = match def_idx.definitions.get(di as usize) {
            Some(d) => d,
            None => continue, // tombstone or invalid index — skip
        };
        if !matches!(def.kind, DefinitionKind::Method | DefinitionKind::Constructor | DefinitionKind::Function
            | DefinitionKind::Field | DefinitionKind::Variable
            | DefinitionKind::StoredProcedure | DefinitionKind::SqlFunction) {
            continue;
        }
        if matches!(def.kind, DefinitionKind::Field | DefinitionKind::Variable)
            && !def.modifiers.iter().any(|modifier| modifier == "callable")
        {
            continue;
        }
        // Apply class filter if provided
        if let Some(cls) = class_filter
            && !def.parent.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(cls)) {
                continue;
            }

        let file_path = def_idx.files.get(def.file_id as usize)?;
        let mut node = json!({
            "nodeKind": "root",
            "method": def.name,
            "line": def.line_start,
        });
        if let Some(ref parent) = def.parent {
            node["class"] = json!(parent);
        }
        if let Some(fname) = Path::new(file_path.as_str()).file_name().and_then(|f| f.to_str()) {
            node["file"] = json!(fname);
        }

        inject_body_into_obj(
            &mut node,
            file_path,
            def.line_start,
            def.line_end,
            file_cache,
            total_body_lines_emitted,
            max_body_lines,
            max_total_body_lines,
            include_doc_comments,
            body_line_start, body_line_end,
        );

        return Some(node);
    }
    None
}

/// Classify active, in-scope TypeScript roots without hiding mixed-language candidates.
/// Public and private roots stay separate because upward private-name queries aggregate exact
/// call-site edges, while downward traversal must select or reject a concrete root.
#[derive(Default)]
struct TypeScriptRootCandidates {
    public: Vec<u32>,
    private: Vec<u32>,
    non_typescript: Vec<u32>,
    mixed_language: bool,
}

impl TypeScriptRootCandidates {
    fn selected(&self, direction: &str) -> &[u32] {
        if self.mixed_language {
            &[]
        } else if !self.public.is_empty() {
            &self.public
        } else if direction == "down" {
            &self.private
        } else {
            &[]
        }
    }

    fn has_typescript(&self) -> bool {
        !self.public.is_empty() || !self.private.is_empty()
    }

    fn root_body_definition(&self, selected: &[u32]) -> Option<u32> {
        selected.first().copied().or_else(|| {
            (self.mixed_language || !self.has_typescript())
                .then(|| self.non_typescript.first().copied())
                .flatten()
        })
    }
}


fn find_typescript_root_definitions(
    def_idx: &DefinitionIndex,
    method_name: &str,
    parent_class: Option<&str>,
    production_only: bool,
    ext_filter: &[String],
) -> TypeScriptRootCandidates {
    let is_typescript_extension = |extension: &str| {
        extension.eq_ignore_ascii_case("ts") || extension.eq_ignore_ascii_case("tsx")
    };
    let query_allows_typescript = ext_filter.is_empty()
        || ext_filter
            .iter()
            .any(|extension| is_typescript_extension(extension));
    if !query_allows_typescript {
        return TypeScriptRootCandidates::default();
    }
    let query_is_typescript_only = !ext_filter.is_empty()
        && ext_filter
            .iter()
            .all(|extension| is_typescript_extension(extension));

    let method_lower = method_name.to_lowercase();
    let Some(candidates) = def_idx.name_index.get(&method_lower) else {
        return TypeScriptRootCandidates::default();
    };
    let mut public = Vec::new();
    let mut private = Vec::new();
    let mut non_typescript = Vec::new();
    for &definition_index in candidates {
        let Some(definition) = def_idx.definitions.get(definition_index as usize) else {
            continue;
        };
        if !matches!(
            definition.kind,
            DefinitionKind::Method
                | DefinitionKind::Constructor
                | DefinitionKind::Function
                | DefinitionKind::Field
                | DefinitionKind::Variable
                | DefinitionKind::StoredProcedure
                | DefinitionKind::SqlFunction
        ) {
            continue;
        }
        if matches!(definition.kind, DefinitionKind::Field | DefinitionKind::Variable)
            && !definition
                .modifiers
                .iter()
                .any(|modifier| modifier == "callable")
        {
            continue;
        }
        if let Some(parent) = parent_class
            && !definition
                .parent
                .as_deref()
                .is_some_and(|candidate| candidate.eq_ignore_ascii_case(parent))
        {
            continue;
        }
        let active = def_idx
            .file_index
            .get(&definition.file_id)
            .is_some_and(|definitions| definitions.binary_search(&definition_index).is_ok());
        let Some(file) = def_idx.files.get(definition.file_id as usize) else {
            continue;
        };
        if !active || (production_only && excluded_from_production(definition, file)) {
            continue;
        }
        let Some(extension) = std::path::Path::new(file)
            .extension()
            .and_then(|extension| extension.to_str())
        else {
            continue;
        };
        let in_extension_scope = ext_filter.is_empty()
            || ext_filter
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(extension));
        if !in_extension_scope {
            continue;
        }
        if !is_typescript_extension(extension) {
            non_typescript.push((definition.file_id, definition.line_start, definition_index));
            continue;
        }
        if def_idx.ts_is_secondary_signature(definition.file_id, definition_index) {
            continue;
        }
        let is_local = definition
            .modifiers
            .iter()
            .any(|modifier| modifier == "local")
            || (definition.parent.is_none()
                && !definition
                    .modifiers
                    .iter()
                    .any(|modifier| modifier == "export"));
        let target = if is_local { &mut private } else { &mut public };
        target.push((definition.file_id, definition.line_start, definition_index));
    }
    public.sort_unstable();
    private.sort_unstable();
    non_typescript.sort_unstable();
    let has_typescript = !public.is_empty() || !private.is_empty();
    let mixed_language = has_typescript
        && !non_typescript.is_empty()
        && !query_is_typescript_only;
    TypeScriptRootCandidates {
        public: public
            .into_iter()
            .map(|(_, _, definition_index)| definition_index)
            .collect(),
        private: private
            .into_iter()
            .map(|(_, _, definition_index)| definition_index)
            .collect(),
        non_typescript: non_typescript
            .into_iter()
            .map(|(_, _, definition_index)| definition_index)
            .collect(),
        mixed_language,
    }
}


fn find_target_line(
    def_idx: &DefinitionIndex,
    method_lower: &str,
    parent_class: Option<&str>,
) -> Option<u32> {
    def_idx.name_index.get(method_lower)
        .and_then(|indices| indices.iter().find_map(|&di| {
            def_idx.definitions.get(di as usize).and_then(|d| {
                if !matches!(d.kind, DefinitionKind::Method | DefinitionKind::Constructor | DefinitionKind::Function
                    | DefinitionKind::StoredProcedure | DefinitionKind::SqlFunction) {
                    return None;
                }
                if let Some(cls) = parent_class {
                    if d.parent.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(cls)) {
                        return Some(d.line_start);
                    }
                    None
                } else {
                    Some(d.line_start)
                }
            })
        }))
}


fn is_sql_routine_query(
    def_idx: &DefinitionIndex,
    method_name: &str,
    parent_class: Option<&str>,
) -> bool {
    def_idx
        .name_index
        .get(&method_name.to_lowercase())
        .into_iter()
        .flatten()
        .filter_map(|definition_idx| def_idx.definitions.get(*definition_idx as usize))
        .any(|definition| {
            matches!(
                definition.kind,
                DefinitionKind::StoredProcedure | DefinitionKind::SqlFunction
            ) && parent_class.is_none_or(|parent| {
                definition
                    .parent
                    .as_deref()
                    .is_some_and(|candidate| candidate.eq_ignore_ascii_case(parent))
            })
        })
}

fn collect_sql_call_site_postings(
    ctx: &CallerTreeContext<'_>,
    method_name: &str,
) -> Vec<crate::Posting> {
    let content_file_ids: HashMap<_, _> = ctx.content_index.files
        .iter()
        .enumerate()
        .map(|(file_id, path)| {
            (crate::path_identity_key(std::path::Path::new(path)), file_id as u32)
        })
        .collect();
    let mut lines_by_file: HashMap<u32, Vec<u32>> = HashMap::new();
    let active_definition_indices: HashSet<_> = ctx.def_idx.file_index
        .values()
        .flatten()
        .copied()
        .collect();

    for (&caller_index, calls) in &ctx.def_idx.method_calls {
        if !active_definition_indices.contains(&caller_index) {
            continue;
        }
        let caller = match ctx.def_idx.definitions.get(caller_index as usize) {
            Some(caller) => caller,
            None => continue,
        };
        let definition_path = match ctx.def_idx.files.get(caller.file_id as usize) {
            Some(path) if std::path::Path::new(path)
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("sql")) => path,
            _ => continue,
        };
        let content_file_id = match content_file_ids
            .get(&crate::path_identity_key(std::path::Path::new(definition_path)))
        {
            Some(file_id) => *file_id,
            None => continue,
        };

        for call in calls {
            if call.method_name.eq_ignore_ascii_case(method_name) {
                lines_by_file.entry(content_file_id).or_default().push(call.line);
            }
        }
    }

    let mut postings: Vec<_> = lines_by_file
        .into_iter()
        .map(|(file_id, mut lines)| {
            lines.sort_unstable();
            lines.dedup();
            crate::Posting { file_id, lines }
        })
        .collect();
    postings.sort_unstable_by_key(|posting| posting.file_id);
    postings
}

/// Collect all (file_id, line_start) pairs for method definitions matching `method_lower`.
/// A declaration alone is not evidence of a call.
fn collect_definition_locations(
    def_idx: &DefinitionIndex,
    method_lower: &str,
) -> HashSet<(u32, u32)> {
    let mut locations: HashSet<(u32, u32)> = HashSet::new();
    if let Some(name_indices) = def_idx.name_index.get(method_lower) {
        for &di in name_indices {
            if let Some(def) = def_idx.definitions.get(di as usize)
                && matches!(def.kind, DefinitionKind::Method | DefinitionKind::Constructor | DefinitionKind::Function
                    | DefinitionKind::StoredProcedure | DefinitionKind::SqlFunction) {
                    locations.insert((def.file_id, def.line_start));
                }
        }
    }
    locations
}

fn verify_unscoped_sql_call_site_resolution(
    def_idx: &DefinitionIndex,
    caller_di: u32,
    call_line: u32,
    method_name: &str,
    caller_parent: Option<&str>,
) -> bool {
    def_idx
        .method_calls
        .get(&caller_di)
        .into_iter()
        .flatten()
        .filter(|call| {
            call.line == call_line && call.method_name.eq_ignore_ascii_case(method_name)
        })
        .flat_map(|call| resolve_call_site(call, def_idx, caller_parent))
        .any(|definition_idx| {
            def_idx
                .definitions
                .get(definition_idx as usize)
                .is_some_and(|definition| {
                    matches!(
                        definition.kind,
                        DefinitionKind::StoredProcedure | DefinitionKind::SqlFunction
                    )
                })
        })
}


/// Build a JSON node for a single caller in the call tree.
/// Includes method name, definition line, call site line(s), optional class, optional file name,
/// and optional sub-callers array.
/// When `call_site_lines` has more than 1 entry, includes `callSites` array with all call lines.
fn build_caller_node(
    caller_name: &str,
    caller_parent: Option<&str>,
    caller_line: u32,
    call_site_lines: &[u32],
    file_path: &str,
    sub_callers: Vec<Value>,
) -> Value {
    let first_call_site = call_site_lines.first().copied().unwrap_or(0);
    let mut node = json!({
        "nodeKind": "caller",
        "method": caller_name,
        "line": caller_line,
        "callSite": first_call_site,
    });
    // Include callSites array only when there are multiple call sites (saves tokens)
    if call_site_lines.len() > 1 {
        node["callSites"] = json!(call_site_lines);
    }
    if let Some(parent) = caller_parent {
        node["class"] = json!(parent);
    }
    if let Some(fname) = Path::new(file_path).file_name().and_then(|f| f.to_str()) {
        node["file"] = json!(fname);
    }
    if !sub_callers.is_empty() {
        node["callers"] = json!(sub_callers);
    }
    node
}

/// Build a caller tree recursively (direction = "up").
/// `parent_class` is used to disambiguate common method names -- when recursing,
/// we pass the parent class of the method being searched so that we only find
/// callers that actually reference that specific class (not any unrelated class
/// with a method of the same name).
impl CallerTreeBuilder<'_> {
    fn build(
        &mut self,
        method_name: &str,
        parent_class: Option<&str>,
        current_depth: usize,
        call_chain: &[String],
    ) -> Vec<Value> {
        self.build_with_root(method_name, parent_class, current_depth, call_chain, None)
    }

    fn build_exact_root(
        &mut self,
        method_name: &str,
        parent_class: Option<&str>,
        current_depth: usize,
        call_chain: &[String],
        root_definition: u32,
    ) -> Vec<Value> {
        if !is_typescript_definition(self.ctx.def_idx, root_definition) {
            self.visited.exact_csharp_root = Some(root_definition);
        }
        self.build_with_root(
            method_name,
            parent_class,
            current_depth,
            call_chain,
            Some(root_definition),
        )
    }

    /// An overload of the exact C# root, or a method of another class with the same name.
    /// A search by class and method name cannot tell it from the root.
    fn shares_name_with_exact_root(&self, definition: u32) -> bool {
        let find = |index: u32| self.ctx.def_idx.definitions.get(index as usize);
        self.visited.exact_csharp_root
            .and_then(find)
            .zip(find(definition))
            .is_some_and(|(root, other)| {
                root.name.eq_ignore_ascii_case(&other.name)
                    && root.parent.as_deref().unwrap_or("")
                        .eq_ignore_ascii_case(other.parent.as_deref().unwrap_or(""))
            })
    }

    fn describe_csharp_namesake(
        &self,
        definition: u32,
        method_lower: &str,
        class: Option<&str>,
    ) -> CSharpNamesake {
        let def_idx = self.ctx.def_idx;
        let parent = |index: u32| def_idx.definitions.get(index as usize)
            .and_then(|definition| definition.parent.as_deref());
        let qualified_parent = |index: u32| def_idx.csharp_semantics
            .callable_for_definition(index)
            .map(|callable| callable.qualified_parent);
        let target = def_idx.csharp_semantics.callable_for_definition(definition);
        let mut other_overloads = Vec::new();
        let mut types_with_same_shape = HashSet::new();
        for index in def_idx.name_index.get(method_lower).into_iter().flatten().copied() {
            if index == definition { continue; }
            if parent(index) == parent(definition)
                && qualified_parent(index) == qualified_parent(definition)
                && csharp_same_declaring_type(def_idx, index, definition)
            {
                other_overloads.push(index);
            } else if target
                .is_some_and(|target| csharp_callable_matches_candidate(def_idx, index, target))
            {
                types_with_same_shape.extend(qualified_parent(index));
            }
        }

        let base_names = |type_name: &str| -> Vec<String> {
            CSharpReceiverTypes::new(def_idx, type_name, true).base_names()
                .map(str::to_lowercase)
                .collect()
        };
        let expands_interfaces = self.ctx.resolution_policy.expands_interface_implementations();
        let mut reaching_types: HashSet<String> = HashSet::new();
        if let Some(class) = class {
            if csharp_definition_has_modifier(def_idx, definition, "override") {
                reaching_types.extend(base_names(class));
                if !expands_interfaces {
                    let interfaces: Vec<String> = reaching_types.iter()
                        .filter(|name| is_interface_type(def_idx, name))
                        .cloned()
                        .collect();
                    for interface in interfaces {
                        for base in base_names(&interface) { reaching_types.remove(&base); }
                        reaching_types.remove(&interface);
                    }
                }
            } else if expands_interfaces {
                let class_types = def_idx.name_index.get(&class.to_lowercase())
                    .into_iter()
                    .flatten()
                    .filter_map(|&index| def_idx.definitions.get(index as usize))
                    .filter(|definition| {
                        matches!(
                            definition.kind,
                            DefinitionKind::Class | DefinitionKind::Struct | DefinitionKind::Record
                        )
                    });
                for base in class_types.flat_map(|definition| &definition.base_types) {
                    let (owner, _) = csharp_type_owner_name(base);
                    let name = owner.rsplit('.').next().unwrap_or(&owner);
                    if is_interface_type(def_idx, &name.to_lowercase()) {
                        reaching_types.insert(name.to_lowercase());
                        reaching_types.extend(base_names(name));
                    }
                }
            }
        }
        CSharpNamesake { definition, other_overloads, types_with_same_shape, reaching_types }
    }

    /// A call on a base type or interface that can run the namesake. The search by name
    /// only knows the direct base types.
    fn calls_namesake_through_base(
        &self,
        caller_di: u32,
        call_line: u32,
        method_lower: &str,
        namesake: &CSharpNamesake,
    ) -> bool {
        let def_idx = self.ctx.def_idx;
        if namesake.reaching_types.is_empty() { return false; }
        let Some(call_sites) = def_idx.method_calls.get(&caller_di) else { return false; };
        call_sites.iter().enumerate()
            .filter(|(_, call)| {
                call.line == call_line && call.method_name.to_lowercase() == method_lower
            })
            .any(|(ordinal, call)| {
                let shape = def_idx.csharp_semantics.call_shape(caller_di, ordinal);
                if shape.is_some_and(|shape| shape.base_receiver) { return false; }
                let receiver = call.receiver_type.as_deref().or_else(|| {
                    let shape = shape?;
                    match shape.receiver {
                        CSharpTypeEvidence::Exact(receiver) => {
                            def_idx.csharp_semantics.strings.get(receiver)
                        }
                        _ if shape.self_receiver
                            || shape.receiver_form == CSharpReceiverForm::Implicit =>
                        {
                            def_idx.definitions.get(caller_di as usize)?.parent.as_deref()
                        }
                        _ => None,
                    }
                });
                receiver.is_some_and(|receiver| {
                    let (owner, _) = csharp_type_owner_name(receiver);
                    let name = owner.rsplit('.').next().unwrap_or(&owner);
                    namesake.reaching_types.contains(&name.to_lowercase())
                })
            })
    }

    /// The search by name takes `Instance` in `Settings.Instance.Run()` for a type. The
    /// resolver can still find the method when no type has that name.
    fn resolves_to_namesake(
        &self,
        caller_di: u32,
        call_line: u32,
        method_lower: &str,
        namesake: &CSharpNamesake,
    ) -> bool {
        let def_idx = self.ctx.def_idx;
        let has_unknown_receiver = def_idx.method_calls.get(&caller_di).into_iter().flatten()
            .enumerate()
            .filter(|(_, call)| {
                call.line == call_line && call.method_name.to_lowercase() == method_lower
            })
            .any(|(ordinal, call)| {
                let names_a_type = || call.receiver_type.as_ref().is_some_and(|name| {
                    def_idx.name_index.get(&name.to_lowercase()).into_iter().flatten()
                        .filter_map(|&index| def_idx.definitions.get(index as usize))
                        .any(|definition| matches!(
                            definition.kind,
                            DefinitionKind::Class | DefinitionKind::Interface
                                | DefinitionKind::Struct | DefinitionKind::Record
                        ))
                });
                def_idx.csharp_semantics.call_shape(caller_di, ordinal).is_some_and(|shape| {
                    matches!(
                        shape.receiver_form,
                        CSharpReceiverForm::Value | CSharpReceiverForm::Name
                    ) && !shape.self_receiver
                        && !matches!(shape.receiver, CSharpTypeEvidence::Exact(_))
                }) && !names_a_type()
            });
        has_unknown_receiver
            && matches!(
                resolve_exact_target_reference(
                    def_idx,
                    caller_di,
                    call_line,
                    method_lower,
                    (namesake.definition, None),
                    self.ctx.resolution_policy,
                    self.ctx.production_only,
                ),
                ExactTargetReferenceResolution::Exact
            )
    }

    /// Every matching call on the line certainly goes to another overload of the namesake
    /// or to a method of another class with the same name.
    fn calls_only_other_namesakes(
        &self,
        caller_di: u32,
        call_line: u32,
        method_lower: &str,
        namesake: &CSharpNamesake,
    ) -> bool {
        let def_idx = self.ctx.def_idx;
        let Some(call_sites) = def_idx.method_calls.get(&caller_di) else { return false; };
        call_sites.iter().enumerate()
            .filter(|(_, call)| {
                call.line == call_line && call.method_name.to_lowercase() == method_lower
            })
            .all(|(ordinal, call)| self.calls_other_overload(caller_di, ordinal, call, namesake))
    }

    fn calls_other_overload(
        &self,
        caller_di: u32,
        ordinal: usize,
        call: &CallSite,
        namesake: &CSharpNamesake,
    ) -> bool {
        let def_idx = self.ctx.def_idx;
        let caller_parent = def_idx.definitions.get(caller_di as usize)
            .and_then(|definition| definition.parent.as_deref());
        let callable = |index: u32| def_idx.csharp_semantics.callable_for_definition(index);
        // Different parameter types alone prove nothing: `IJob<T>.Run(T)` is implemented
        // by `Run(int)`.
        let is_for_other_overload = |candidate: u32| {
            let (Some(target), Some(called)) = (callable(namesake.definition), callable(candidate))
            else {
                return false;
            };
            target.parameters.len() != called.parameters.len()
                || target.generic_arity != called.generic_arity
                || (!csharp_callable_member_shapes_match(target, called)
                    && (namesake.types_with_same_shape.contains(&called.qualified_parent)
                        || namesake.other_overloads.iter()
                            .any(|&other| csharp_callable_matches_candidate(def_idx, other, called))))
        };
        let resolution = resolve_call_site_for_graph(
            call, def_idx, caller_di, ordinal, caller_parent,
            self.ctx.resolution_policy, self.ctx.production_only,
        );
        let is_resolved = matches!(resolution, CSharpCallResolution::Resolved(_));
        let (CSharpCallResolution::Resolved(candidates)
        | CSharpCallResolution::Ambiguous(candidates)) = resolution;
        if candidates.is_empty() || candidates.contains(&namesake.definition) {
            return false;
        }
        // A call through an interface resolves to its method and the implementations.
        (is_resolved && candidates.iter().any(|index| namesake.other_overloads.contains(index)))
            || candidates.iter().all(|&index| {
                is_for_other_overload(index) || self.shares_name_with_exact_root(index)
            })
    }

    fn record_unverified_member_targets(
        &mut self,
        caller_di: u32,
        call_line: u32,
        method_name_lower: &str,
        parent_class: Option<&str>,
        root_definition: Option<u32>,
    ) {
        let def_idx = self.ctx.def_idx;
        let Some(call_sites) = def_idx.method_calls.get(&caller_di) else { return };
        let caller_parent = def_idx.definitions.get(caller_di as usize)
            .and_then(|definition| definition.parent.as_deref());
        for (ordinal, call) in call_sites.iter().enumerate().filter(|(_, call)| {
            call.line == call_line && call.method_name.to_lowercase() == method_name_lower
        }) {
            if self.unverified_member_sites.contains(&(caller_di, ordinal))
                || !has_unverified_typescript_receiver(call, def_idx)
            {
                continue;
            }
            let resolution = resolve_call_site_with_evidence(
                call, def_idx, Some(caller_di), caller_parent, self.ctx.resolution_policy,
            );
            let relevant = resolution.unverified_member_targets.iter().any(|&candidate| {
                if root_definition.is_some_and(|root| root != candidate) { return false; }
                def_idx.definitions.get(candidate as usize).is_some_and(|definition| {
                    parent_class.is_none_or(|class| definition.parent.as_deref()
                        .is_some_and(|parent| parent.eq_ignore_ascii_case(class)))
                })
            });
            if relevant && self.unverified_member_sites.insert((caller_di, ordinal)) {
                *self.unresolved_call_reasons
                    .entry(UNVERIFIED_TYPESCRIPT_MEMBER_TARGET.to_string()).or_insert(0) += 1;
            }
        }
    }

    fn record_unresolved_call_reasons(
        &mut self,
        caller_di: u32,
        call_line: u32,
        method_name_lower: &str,
    ) {
        let Some(call_sites) = self.ctx.def_idx.method_calls.get(&caller_di) else {
            return;
        };
        for call in call_sites.iter().filter(|call| {
            call.line == call_line && call.method_name.to_lowercase() == method_name_lower
        }) {
            if let Some(reason) = call.call_kind.unresolved_reason() {
                *self
                    .unresolved_call_reasons
                    .entry(reason.to_string())
                    .or_insert(0) += 1;
            }
        }
    }

    fn record_rust_analysis_gaps(&mut self) {
        // A skipped macro can generate a call without spelling the target name,
        // so upward completeness must include eligible callers without postings.
        for (&owner, calls) in &self.ctx.def_idx.method_calls {
            let Some(definition) = self.ctx.def_idx.definitions.get(owner as usize) else { continue };
            let Some(file) = self.ctx.def_idx.files.get(definition.file_id as usize) else { continue };
            if !Path::new(file).extension().and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("rs"))
                || !self.ctx.passes_file_filters(file)
                || (self.ctx.production_only && is_test_caller(self.ctx.def_idx, owner, file))
            {
                continue;
            }
            for call in calls {
                if matches!(call.call_kind, CallSiteKind::RustUnexpandedMacro | CallSiteKind::RustAnalysisIncomplete
                    | CallSiteKind::RustUnindexedNestedCallable)
                    && let Some(reason) = call.call_kind.unresolved_reason()
                {
                    *self.unresolved_call_reasons.entry(reason.to_string()).or_insert(0) += 1;
                }
            }
        }
    }

    fn build_with_root(
        &mut self,
        method_name: &str,
        parent_class: Option<&str>,
        current_depth: usize,
        call_chain: &[String],
        root_definition: Option<u32>,
    ) -> Vec<Value> {
        if current_depth >= self.max_depth || self.total_limit_hit {
            return Vec::new();
        }
        let method_lower = method_name.to_lowercase();

        if current_depth == 0 {
            self.record_rust_analysis_gaps();
        }

        let mut walk = InterfaceWalk {
            exact_ts_graph_root: root_definition.filter(|_| current_depth == 0 && self.visited.exact_ts_definition.is_some()),
            ..InterfaceWalk::default()
        };
        let mut callers = self.build_for_target(
            &method_lower, parent_class, current_depth, call_chain, root_definition, &mut walk,
        );
        if !walk.pending.is_empty() && current_depth == 0 {
            walk.overload = self.visited.exact_csharp_root.map(|definition| {
                self.describe_csharp_namesake(definition, &method_lower, parent_class)
            });
        }
        while let Some(di) = walk.pending.pop() {
            if self.total_limit_hit { break; }
            let definition = &self.ctx.def_idx.definitions[di as usize];
            if walk.exact_ts_graph_root.is_some() && (!is_typescript_definition(self.ctx.def_idx, di)
                || parent_class.is_some_and(|class| class == definition.name))
            {
                continue;
            }
            let class = &definition.name;
            callers.extend(self.build_for_target(
                &method_lower, Some(class), current_depth, call_chain, None, &mut walk,
            ));
        }
        callers
    }

    fn build_for_target(
        &mut self,
        method_lower: &str,
        parent_class: Option<&str>,
        current_depth: usize,
        call_chain: &[String],
        root_definition: Option<u32>,
        walk: &mut InterfaceWalk,
    ) -> Vec<Value> {
        let target_line = root_definition
            .and_then(|definition| self.ctx.def_idx.definitions.get(definition as usize))
            .map(|definition| definition.line_start)
            .or_else(|| find_target_line(self.ctx.def_idx, method_lower, parent_class));

        // Keep root discovery independent from recursive traversal state.
        let visited_key = if let Some(cls) = parent_class {
            format!("{}.{}.{}", cls.to_lowercase(), method_lower, target_line.unwrap_or(0))
        } else {
            format!("{}.{}", method_lower, target_line.unwrap_or(0))
        };
        // Recursion passes the exact caller for TypeScript and for C# methods that share
        // their name with the exact root. Everything else recurses by name.
        let visited_definition = root_definition
            .filter(|&definition| is_typescript_definition(self.ctx.def_idx, definition));
        // Below the root, a C# namesake of the root is searched by name with exact exclusions.
        let csharp_namesake = root_definition
            .filter(|_| current_depth > 0 && visited_definition.is_none());
        let first_visit = if current_depth == 0 {
            self.visited.insert(visited_key.clone(), visited_definition);
            // The exact lookup can miss ambiguous interface calls. Allow one
            // receiver-based search even when the selected overload is first.
            let prefix = if walk.overload.is_some() { "implementation" } else { "root" };
            self.visited.insert(format!("{prefix}:{visited_key}"), None)
        } else if let Some(definition) = csharp_namesake {
            self.visited.exact_csharp_root != Some(definition)
                && self.visited.insert(format!("definition:{definition}"), None)
        } else {
            self.visited.insert(visited_key, visited_definition)
        };
        if !first_visit {
            return Vec::new();
        }

        let selected_ts = (current_depth == 0).then_some(self.visited.exact_ts_definition).flatten();
        let constructor_name = root_definition.filter(|&id| selected_ts.is_some() || self.ctx.def_idx.ts_overload_group(id).is_some())
            .and_then(|id| self.ctx.def_idx.definitions.get(id as usize))
            .filter(|def| def.kind == DefinitionKind::Constructor)
            .and_then(|def| def.parent.as_ref()).map(|owner| owner.to_lowercase());
        let call_name = constructor_name.as_deref().unwrap_or(method_lower);
        let fallback_postings;
        let postings = match self.ctx.content_index.index.get(call_name) {
            Some(postings) => postings.as_slice(),
            None if is_sql_routine_query(self.ctx.def_idx, method_lower, parent_class) => {
                fallback_postings = collect_sql_call_site_postings(self.ctx, method_lower);
                if fallback_postings.is_empty() {
                    return Vec::new();
                }
                fallback_postings.as_slice()
            }
            None => &[],
        };

        let mut parent_file_ids: Option<HashSet<u32>> = parent_class.and_then(|cls| {
            resolve_parent_file_ids(cls, self.ctx)
        });
        let namesake = csharp_namesake.map(|definition| {
            self.describe_csharp_namesake(definition, method_lower, parent_class)
        });
        let revisiting_exact_class = walk.overload.as_ref().is_some_and(|overload| {
            self.ctx.def_idx.definitions[overload.definition as usize].parent.as_deref() == parent_class
        });
        if let (Some(file_ids), Some(namesake)) = (&mut parent_file_ids, &namesake) {
            for postings in namesake.reaching_types.iter()
                .filter_map(|name| self.ctx.content_index.index.get(name))
            {
                file_ids.extend(postings.iter().map(|posting| posting.file_id));
            }
        }

        // Two-phase approach: first collect all call sites per caller, then build nodes.
        // This allows us to gather ALL call site lines for a single caller method.
        struct CallerInfo {
            name: String,
            parent: Option<String>,
            line: u32,
            di: u32,
            file_path: String,
            call_sites: Vec<u32>,
            has_import_edge: bool,
            jsx_sites: Vec<(u32, u32)>,
            jsx_sites_truncated: bool,
            ambiguous_call_sites: Vec<u32>,
            ambiguous_candidates: Vec<u32>,
        }

        let mut caller_map: HashMap<u32, CallerInfo> = HashMap::new();
        let mut caller_order: Vec<u32> = Vec::new(); // preserve insertion order

        // Safety cap: collect more callers than needed so we can sort test vs non-test
        // before truncating. This avoids scanning ALL postings for popular tokens.
        // Impact analysis uses a higher but still bounded limit to prevent latency
        // blow-up on popular method names in large indexes.
        let collection_limit = if self.ctx.impact_analysis {
            self.ctx.limits.max_callers_per_level.saturating_mul(20).min(5000)
        } else {
            self.ctx.limits.max_callers_per_level.saturating_mul(3)
        }
        .max(1);

        let definition_locations = walk.definition_locations.get_or_insert_with(|| {
            collect_definition_locations(self.ctx.def_idx, method_lower)
        });
        let mut collection_capped = false;
        if !self.ctx.def_idx.typescript_inputs.is_empty() && (selected_ts.is_none() || root_definition.is_some()) {
            let index = self.ctx.def_idx;
            let imports = index.typescript_import_graph();
            let eligible_file = |caller: u32| -> Option<&String> {
                let file = index.files.get(index.definitions.get(caller as usize)?.file_id as usize)?;
                (self.ctx.passes_file_filters(file)
                    && (!self.ctx.production_only || !is_test_caller(index, caller, file))).then_some(file)
            };
            let targets = root_definition.as_slice();
            let targets = if targets.is_empty() {
                index.name_index.get(method_lower).map_or(&[][..], Vec::as_slice)
            } else {
                targets
            };
            let eligible_definition = |target: u32| {
                let definition = &index.definitions[target as usize];
                let file = &index.files[definition.file_id as usize];
                self.ctx.passes_file_filters(file)
                    && (!self.ctx.production_only || !excluded_from_production(definition, file))
            };
            let eligible_target = |target: u32| {
                eligible_definition(target) && parent_class.is_none_or(|class| {
                    index.definitions[target as usize].parent.as_deref()
                        .is_some_and(|parent| parent.eq_ignore_ascii_case(class))
                })
            };
            if let Some(sites) = imports.partial_by_name.get(method_lower) {
                let typescript_targets: Vec<_> = targets.iter().copied().filter(|&target| {
                    is_typescript_definition(index, target) && eligible_target(target)
                }).collect();
                let classes = |name: &str| {
                    index.name_index.get(&name.to_lowercase()).into_iter().flatten().copied()
                        .filter(|&id| is_typescript_definition(index, id) && eligible_definition(id)
                            && index.definitions[id as usize].kind == DefinitionKind::Class)
                        .collect::<Vec<_>>()
                };
                let named_classes: Vec<_> = parent_class.into_iter()
                    .filter(|_| root_definition.is_none_or(|id| is_typescript_definition(index, id)))
                    .flat_map(classes).collect();
                let scoped_classes: Vec<_> = named_classes.iter().copied()
                    .filter(|&id| root_definition.is_none_or(|root| {
                        index.definitions[id as usize].file_id == index.definitions[root as usize].file_id
                    })).collect();
                // Indexed heritage names are a hint for diagnostics, not resolved ancestry.
                let inherited_members: Vec<_> = index.name_index.get(method_lower).into_iter().flatten()
                    .copied().filter(|&id| root_definition.is_none()
                        && !scoped_classes.is_empty()
                        && is_typescript_definition(index, id) && eligible_definition(id)
                        && index.definitions[id as usize].parent.as_ref().is_some_and(|owner| {
                            let owner_classes = classes(owner);
                            owner_classes.len() == 1
                                && index.definitions[owner_classes[0] as usize].file_id
                                    == index.definitions[id as usize].file_id
                                && scoped_classes.iter().any(|&class| {
                                    index.definitions[class as usize].base_types.contains(owner)
                                })
                        })).collect();
                for &(caller, ordinal) in sites {
                    if eligible_file(caller).is_none() { continue; }
                    let Some(ImportResolution::Partial { reason, receiver, .. }) =
                        imports.by_site.get(&(caller, ordinal)).map(AsRef::as_ref)
                    else { continue };
                    if parent_class.is_some() {
                        if scoped_classes.is_empty() && typescript_targets.is_empty() { continue; }
                        let call = &index.method_calls[&caller][ordinal];
                        let CallSiteKind::TypeScriptModuleCall { binding, member: true } = call.call_kind
                        else { continue };
                        let Some(fact) = index.typescript_import_fact(caller, binding) else { continue };
                        if fact.kind == ImportKind::Namespace || *reason == ResolutionReason::TypeOnly {
                            continue;
                        }
                        let declared = typescript_targets.iter().map(|&id| &index.definitions[id as usize])
                            .filter(|def| def.name == call.method_name);
                        let inherited = inherited_members.iter().map(|&id| &index.definitions[id as usize])
                            .filter(|def| def.name == call.method_name);
                        let is_static = |def: &DefinitionEntry| def.modifiers.iter().any(|m| m == "static");
                        let receiver_matches = receiver.as_ref().is_some_and(|evidence| {
                            let can_be_static = declared.clone().chain(inherited.clone()).any(is_static)
                                || (typescript_targets.is_empty() && inherited_members.is_empty());
                            let matches_class = can_be_static && evidence.classes.iter()
                                .any(|id| scoped_classes.contains(id));
                            let matches_owner = named_classes.len() == 1 && scoped_classes.len() == 1
                                && declared.clone().any(is_static)
                                && evidence.classes.iter().any(|&id| {
                                    index.definitions[id as usize].base_types
                                        .contains(&index.definitions[scoped_classes[0] as usize].name)
                                });
                            let matches_instance = evidence.may_be_instance
                                && declared.clone().chain(inherited.clone()).any(|def| !is_static(def));
                            matches_class || matches_owner || matches_instance
                        });
                        let unresolved_matches = receiver.as_ref().is_none_or(|evidence| evidence.incomplete)
                            && (declared.chain(inherited).next().is_some()
                                || (typescript_targets.is_empty() && inherited_members.is_empty()))
                            && scoped_classes.iter().any(|&id| {
                                let name = &index.definitions[id as usize].name;
                                (fact.kind == ImportKind::Named && fact.name == *name)
                                    || call.receiver_type.as_ref().is_some_and(|receiver_type| {
                                        receiver_type != &fact.local && receiver_type == name
                                    })
                            });
                        if !receiver_matches && !unresolved_matches {
                            continue;
                        }
                    } else if !targets.is_empty() && typescript_targets.is_empty() {
                        continue;
                    }
                    if self.unverified_member_sites.insert((caller, ordinal)) {
                        *self.unresolved_call_reasons.entry(reason.code().to_string()).or_default() += 1;
                    }
                }
            }
            'targets: for target in targets {
                if !eligible_target(*target) { continue; }
                let Some(sites) = imports.by_target.get(target) else { continue };
                for &(caller, ordinal) in sites {
                    let Some(file) = eligible_file(caller) else { continue };
                    if let Some(selected) = selected_ts {
                        match index.ts_symbol_overload_matches(selected, *target, caller, ordinal) {
                            Some(true) => {}
                            Some(false) => continue,
                            None => {
                                if walk.unverified_ts_overloads.insert((caller, ordinal)) {
                                    *self.unresolved_call_reasons.entry("typescript_unverified_overload".into())
                                        .or_default() += 1;
                                }
                                continue;
                            }
                        }
                    }
                    let call = &index.method_calls[&caller][ordinal];
                    let line = call.line;
                    let jsx_site = call.call_kind.jsx_column().map(|column| (line, column));
                    if let Some(existing) = caller_map.get_mut(&caller) {
                        if !existing.call_sites.contains(&line) {
                            existing.call_sites.push(line);
                        }
                        if let Some(site) = jsx_site {
                            if existing.jsx_sites.len() < MAX_JSX_SITES_PER_EDGE {
                                existing.jsx_sites.push(site);
                            } else {
                                existing.jsx_sites_truncated = true;
                            }
                        }
                    } else if caller_map.len() < collection_limit {
                        let def = &index.definitions[caller as usize];
                        caller_order.push(caller);
                        caller_map.insert(caller, CallerInfo {
                            name: def.name.clone(), parent: def.parent.clone(),
                            line: def.line_start, di: caller, file_path: file.clone(),
                            call_sites: vec![line], has_import_edge: true, ambiguous_call_sites: Vec::new(),
                            jsx_sites: jsx_site.into_iter().collect(), jsx_sites_truncated: false,
                            ambiguous_candidates: Vec::new(),
                        });
                    } else {
                        collection_capped = true;
                        break 'targets;
                    }
                }
            }
        } else if postings.is_empty() {
            return Vec::new();
        }
        for posting in postings {
            if caller_map.len() >= collection_limit { collection_capped = true; break; }

            let parent_file_matches = parent_file_ids.as_ref()
                .is_none_or(|ids| ids.contains(&posting.file_id));

            let file_path = match self.ctx.content_index.files.get(posting.file_id as usize) {
                Some(p) => p,
                None => continue,
            };
            let extension = std::path::Path::new(file_path)
                .extension().and_then(|extension| extension.to_str());
            let is_typescript = extension.is_some_and(|extension| {
                extension.eq_ignore_ascii_case("ts") || extension.eq_ignore_ascii_case("tsx")
            });
            let is_rust = extension.is_some_and(|extension| extension.eq_ignore_ascii_case("rs"));
            let is_csharp = extension.is_some_and(|extension| extension.eq_ignore_ascii_case("cs"));
            if !parent_file_matches && !is_typescript && !is_csharp { continue; }

            let find_file = || {
                if !self.ctx.passes_file_filters(file_path) { return None; }
                self.ctx.def_idx.path_to_id.get(&crate::path_identity_key(Path::new(file_path))).copied()
            };
            let def_fid = if walk.interfaces.is_some() {
                *walk.definition_files.entry(posting.file_id).or_insert_with(find_file)
            } else {
                find_file()
            };
            let Some(def_fid) = def_fid else { continue };
            let partial_file = is_csharp
                && self.ctx.def_idx.csharp_semantics.partial_receivers.contains_key(&def_fid);
            if !parent_file_matches && !is_typescript && !partial_file { continue; }

            for &line in &posting.lines {
                if caller_map.len() >= collection_limit { break; }

                // Calls can share the declaration line with a callable body.
                let on_declaration = definition_locations.contains(&(def_fid, line));
                if on_declaration && !is_csharp && !is_typescript { continue; }

                let find_caller = || find_containing_method(self.ctx.def_idx, def_fid, line)
                    .map(|(_, _, _, di)| di);
                let caller_di = if walk.interfaces.is_some() {
                    *walk.containing_methods.entry((def_fid, line)).or_insert_with(find_caller)
                } else {
                    find_caller()
                };
                let Some(caller_di) = caller_di else { continue };
                let caller = &self.ctx.def_idx.definitions[caller_di as usize];

                if self.ctx.production_only && is_test_caller(self.ctx.def_idx, caller_di, file_path) {
                    continue;
                }

                // SQL caller queries always require parser-emitted call-site evidence,
                // including unscoped queries where textual definition hits would
                // otherwise be mistaken for self-callers.
                let is_sql = extension.is_some_and(|extension| {
                    extension.eq_ignore_ascii_case("sql")
                });
                if is_typescript {
                    self.record_unverified_member_targets(
                        caller_di, line, method_lower, parent_class, root_definition,
                    );
                }
                // A partial field's type token can occur only in the declaring file.
                let mut typed_partial = false;
                if partial_file && let Some(calls) = self.ctx.def_idx.method_calls.get(&caller_di) {
                    for (ordinal, _) in calls.iter().enumerate().filter(|(_, call)| {
                        call.line == line && call.method_name.to_lowercase() == method_lower
                    }) {
                        match partial_receiver(self.ctx.def_idx, caller_di, ordinal) {
                            Some(PartialReceiver::Typed(..)) => typed_partial = true,
                            Some(PartialReceiver::Uncertain) if self.unverified_member_sites.insert((caller_di, ordinal)) => {
                                *self.unresolved_call_reasons.entry(UNVERIFIED_PARTIAL_FIELD.to_string()).or_default() += 1;
                            }
                            _ => {}
                        }
                    }
                }
                if !parent_file_matches && !typed_partial { continue; }
                let requires_call_site_validation = root_definition.is_some()
                    || parent_class.is_some()
                    || on_declaration
                    || is_sql
                    || is_typescript
                    || is_rust;
                if is_typescript {
                    self.record_unresolved_call_reasons(caller_di, line, method_lower);
                }
                if root_definition.is_none() && let (Some(selected), Some(graph_root)) = (selected_ts, walk.exact_ts_graph_root) {
                    // The legacy name walk suggests dispatch but cannot prove that it reaches this declaration.
                    let index = self.ctx.def_idx;
                    if is_typescript && let Some(calls) = index.method_calls.get(&caller_di) {
                        for (ordinal, call) in calls.iter().enumerate().filter(|(_, call)| {
                            call.line == line && call.method_name.eq_ignore_ascii_case(method_lower)
                                && call.call_kind == CallSiteKind::TypeScriptMember
                                && call.receiver_type.as_deref().and_then(|receiver| receiver.split('<').next()) == parent_class
                        }) {
                            if index.ts_symbol_overload_matches(selected, graph_root, caller_di, ordinal) == Some(false) {
                                continue;
                            }
                            if matches!(resolve_call_site_for_graph(call, index, caller_di, ordinal,
                                caller.parent.as_deref(), self.ctx.resolution_policy, self.ctx.production_only),
                                CSharpCallResolution::Resolved(targets) | CSharpCallResolution::Ambiguous(targets)
                                    if targets.iter().any(|&id| index.definitions[id as usize].parent.as_deref() == parent_class))
                                && walk.unverified_ts_dispatch.insert((caller_di, ordinal))
                            {
                                *self.unresolved_call_reasons.entry("typescript_unverified_dispatch".into()).or_default() += 1;
                            }
                        }
                    }
                    continue;
                }
                let mut ambiguous_candidates = Vec::new();
                if requires_call_site_validation {
                    let mut matches_by_name = || verify_call_site_target_with_policy(
                        self.ctx.def_idx,
                        caller_di,
                        line,
                        method_lower,
                        parent_class,
                        |ordinal, call| {
                            let Some(overload) = &walk.overload else { return true };
                            // The exact pass already handled direct and virtual dispatch to
                            // this class. Only interface calls can need a second look here.
                            if revisiting_exact_class
                                && !call.receiver_type.as_deref().is_some_and(|receiver| {
                                    let (owner, _) = csharp_type_owner_name(receiver);
                                    let name = owner.rsplit('.').next().unwrap_or(&owner);
                                    is_interface_type(self.ctx.def_idx, &name.to_lowercase())
                                })
                            {
                                return false;
                            }
                            !*walk.excluded_calls.entry((caller_di, ordinal)).or_insert_with(|| {
                                self.calls_other_overload(caller_di, ordinal, call, overload)
                            })
                        },
                        self.ctx.production_only,
                        Some(&self.ctx.extension_methods_lower),
                        self.ctx.resolution_policy,
                    );
                    if let Some(namesake) = &namesake {
                        // The receiver check is cheap and comes before the call is resolved.
                        let is_related = matches_by_name()
                            || self.calls_namesake_through_base(
                                caller_di, line, method_lower, namesake,
                            );
                        let is_accepted = if is_related {
                            !self.calls_only_other_namesakes(
                                caller_di, line, method_lower, namesake,
                            )
                        } else {
                            self.resolves_to_namesake(caller_di, line, method_lower, namesake)
                        };
                        if !is_accepted { continue; }
                    } else if let Some(target_definition) = root_definition {
                        match resolve_exact_target_reference(
                            self.ctx.def_idx,
                            caller_di,
                            line,
                            call_name,
                            (target_definition, selected_ts),
                            self.ctx.resolution_policy,
                            self.ctx.production_only,
                        ) {
                            ExactTargetReferenceResolution::Exact => {}
                            ExactTargetReferenceResolution::Ambiguous(candidates) => {
                                ambiguous_candidates = candidates;
                            }
                            ExactTargetReferenceResolution::TypeScript { confirmed, overloads, dispatch } => {
                                for (ordinals, seen, reason) in [
                                    (overloads, &mut walk.unverified_ts_overloads, "typescript_unverified_overload"),
                                    (dispatch, &mut walk.unverified_ts_dispatch, "typescript_unverified_dispatch"),
                                ] {
                                    for ordinal in ordinals {
                                        if seen.insert((caller_di, ordinal)) {
                                            *self.unresolved_call_reasons.entry(reason.into()).or_default() += 1;
                                        }
                                    }
                                }
                                if !confirmed { continue; }
                            }
                            ExactTargetReferenceResolution::NotFound => continue,
                        }
                    } else if !matches_by_name() {
                        continue;
                    }
                }
                if is_sql
                    && parent_class.is_none()
                    && !verify_unscoped_sql_call_site_resolution(
                        self.ctx.def_idx,
                        caller_di,
                        line,
                        method_lower,
                        caller.parent.as_deref(),
                    )
                {
                    continue;
                }

                let is_ambiguous = !ambiguous_candidates.is_empty();
                if let Some(existing) = caller_map.get_mut(&caller_di) {
                    let call_sites = if is_ambiguous {
                        &mut existing.ambiguous_call_sites
                    } else {
                        &mut existing.call_sites
                    };
                    if !call_sites.contains(&line) {
                        call_sites.push(line);
                    }
                    existing.ambiguous_candidates.extend(ambiguous_candidates);
                    existing.ambiguous_candidates.sort_unstable();
                    existing.ambiguous_candidates.dedup();
                } else {
                    if caller_map.len() >= collection_limit { continue; }
                    caller_order.push(caller_di);
                    caller_map.insert(caller_di, CallerInfo {
                        name: caller.name.clone(),
                        parent: caller.parent.clone(),
                        line: caller.line_start,
                        di: caller_di,
                        file_path: file_path.clone(),
                        call_sites: if is_ambiguous { Vec::new() } else { vec![line] },
                        has_import_edge: false,
                        jsx_sites: Vec::new(),
                        jsx_sites_truncated: false,
                        ambiguous_call_sites: if is_ambiguous { vec![line] } else { Vec::new() },
                        ambiguous_candidates,
                    });
                }
            }
        }

        // MINOR-8: final check catches the edge case where the cap is reached on the
        // last posting via the inner-loop `continue` path (caller_map already at limit,
        // but we never re-entered the outer loop to trip `collection_capped = true`).
        if caller_map.len() >= collection_limit {
            collection_capped = true;
        }

        if collection_capped && self.ctx.impact_analysis {
            self.ctx.impact_analysis_truncated.store(true, std::sync::atomic::Ordering::Relaxed);
        }

        if current_depth == 0 {
            caller_order.retain(|&caller_di| self.root_accounted_callers.insert(caller_di));
        }

        // Phase 1.5: Sort callers — non-test first (primary), popularity DESC (secondary)
        // Then truncate to max_callers_per_level (with impactAnalysis exception for tests)
        // C2 fix: Precache popularity scores to avoid O(n log n) string allocations in sort closure
        let popularity_cache: HashMap<u32, usize> = caller_order.iter()
            .map(|key| {
                let info = &caller_map[key];
                (*key, caller_popularity(self.ctx.content_index, &info.name))
            })
            .collect();
        caller_order.sort_by(|a, b| {
            let info_a = &caller_map[a];
            let info_b = &caller_map[b];
            let is_test_a = is_test_caller(self.ctx.def_idx, info_a.di, &info_a.file_path);
            let is_test_b = is_test_caller(self.ctx.def_idx, info_b.di, &info_b.file_path);

            // Primary: non-test (false=0) before test (true=1)
            is_test_a.cmp(&is_test_b)
                // Secondary: more popular callers first (DESC)
                .then_with(|| {
                    let pop_a = popularity_cache.get(a).copied().unwrap_or(0);
                    let pop_b = popularity_cache.get(b).copied().unwrap_or(0);
                    pop_b.cmp(&pop_a)
                })
        });

        // Truncate: apply maxCallersPerLevel limit.
        // MINOR-7: count how many non-test callers get dropped so the summary can
        // report `perLevelTruncated` / `callersDroppedPerLevel` (instead of silently
        // returning a capped slice).
        let max_per_level = self.ctx.limits.max_callers_per_level;
        if self.ctx.impact_analysis {
            // When impactAnalysis is enabled, don't truncate test callers —
            // they're needed for the testsCovering array.
            // Keep: up to max_callers_per_level non-test callers + ALL test callers.
            let non_test_end = caller_order.iter()
                .position(|k| is_test_caller(self.ctx.def_idx, caller_map[k].di, &caller_map[k].file_path))
                .unwrap_or(caller_order.len());
            if non_test_end > max_per_level {
                self.per_level_dropped += non_test_end - max_per_level;
                // Too many non-test callers: truncate non-test portion, keep all tests
                let tests: Vec<u32> = caller_order.split_off(max_per_level);
                // tests now contains: remaining non-test (if any) + all test callers
                // We need to keep only test callers from `tests`
                let test_keys: Vec<u32> = tests.into_iter()
                    .filter(|k| is_test_caller(self.ctx.def_idx, caller_map[k].di, &caller_map[k].file_path))
                    .collect();
                caller_order.extend(test_keys);
            }
            // If non_test_end <= max_callers_per_level, all non-test fit + all tests stay
        } else if caller_order.len() > max_per_level {
            self.per_level_dropped += caller_order.len() - max_per_level;
            caller_order.truncate(max_per_level);
        }
        // Phase 2: Build nodes from collected caller info
        let mut callers: Vec<Value> = Vec::new();

        for caller_key in &caller_order {
            let info = match caller_map.get(caller_key) {
                Some(i) => i,
                None => continue,
            };

            let root_position = if current_depth == 0 {
                let position = self.root_total_candidates;
                if position < self.root_page_offset
                    || (self.root_page_size > 0
                        && position >= self.root_page_offset.saturating_add(self.root_page_size))
                {
                    self.root_total_candidates += 1;
                    continue;
                }
                Some(position)
            } else {
                None
            };

            if !try_reserve_graph_node(
                self.ctx.node_count,
                self.ctx.limits.max_total_nodes,
                &mut self.total_limit_hit,
            ) {
                break;
            }
            if root_position.is_some() {
                self.root_total_candidates += 1;
            }
            let mut sorted_call_sites = info.call_sites.clone();
            sorted_call_sites.sort();

            if sorted_call_sites.is_empty() && !info.ambiguous_call_sites.is_empty() {
                let mut ambiguous_call_sites = info.ambiguous_call_sites.clone();
                ambiguous_call_sites.sort_unstable();
                let mut node = build_caller_node(
                    &info.name,
                    info.parent.as_deref(),
                    info.line,
                    &ambiguous_call_sites,
                    &info.file_path,
                    Vec::new(),
                );
                node["nodeKind"] = json!("ambiguousCaller");
                node["resolution"] = csharp_ambiguous_call_resolution(
                    self.ctx.def_idx,
                    info.di,
                    &info.ambiguous_candidates,
                );
                callers.push(node);
                continue;
            }

            let add_jsx_sites = |node: &mut Value| {
                if !info.jsx_sites.is_empty() {
                    let index = self.ctx.def_idx;
                    let file = typescript_relative_path(index, &info.file_path);
                    for &(line, column) in &info.jsx_sites {
                        append_jsx_call_site(node, &file, line, column);
                    }
                    if info.jsx_sites_truncated {
                        node["jsxCallSitesTruncated"] = json!(true);
                    }
                    if let Some(id) = index.ts_symbol_id(info.di) {
                        node["symbolId"] = json!(id);
                    }
                }
            };
            // Impact analysis: check if this caller is a test method
            if self.ctx.impact_analysis {
                let caller_def = &self.ctx.def_idx.definitions[info.di as usize];
                if is_test_method(caller_def, &info.file_path) {
                    let mut chain = call_chain.to_vec();
                    chain.push(info.name.clone());
                    let mut test_info = json!({
                        "method": &info.name,
                        "line": info.line,
                        "file": &info.file_path,
                        "depth": current_depth + 1,
                        "callChain": chain,
                    });
                    if let Some(ref parent) = info.parent {
                        test_info["class"] = json!(parent);
                    }
                    self.tests_found.push(test_info);

                    let mut node = build_caller_node(
                        &info.name,
                        info.parent.as_deref(),
                        info.line,
                        &sorted_call_sites,
                        &info.file_path,
                        vec![], // no sub-callers — test is a leaf
                    );
                    node["nodeKind"] = json!("test");
                    node["isTest"] = json!(true);
                    if info.has_import_edge {
                        node["file"] = json!(typescript_relative_path(self.ctx.def_idx, &info.file_path));
                    }
                    add_jsx_sites(&mut node);

                    if self.ctx.include_body {
                        let caller_line_end = self.ctx.def_idx.definitions.get(info.di as usize)
                            .map(|d| d.line_end)
                            .unwrap_or(info.line);
                        inject_body_into_obj(
                            &mut node,
                            &info.file_path,
                            info.line,
                            caller_line_end,
                            &mut self.file_cache,
                            &mut self.total_body_lines_emitted,
                            self.ctx.max_body_lines,
                            self.ctx.max_total_body_lines,
                            self.ctx.include_doc_comments,
                            None, None,
                        );
                    }

                    callers.push(node);
                    continue;
                }
            }

            // Recurse with the CALLER's parent class as the class filter.
            let mut next_chain = call_chain.to_vec();
            next_chain.push(info.name.clone());
            let recursive_root = Some(info.di).filter(|&definition| {
                is_typescript_definition(self.ctx.def_idx, definition)
                    || self.shares_name_with_exact_root(definition)
            });
            let sub_callers = self.build_with_root(
                &info.name,
                info.parent.as_deref(),
                current_depth + 1,
                &next_chain,
                recursive_root,
            );

            let mut node = build_caller_node(
                &info.name,
                info.parent.as_deref(),
                info.line,
                &sorted_call_sites,
                &info.file_path,
                sub_callers,
            );
            if info.has_import_edge {
                node["file"] = json!(typescript_relative_path(self.ctx.def_idx, &info.file_path));
            }
            add_jsx_sites(&mut node);

            // Inject body if requested
            if self.ctx.include_body {
                let caller_line_end = self.ctx.def_idx.definitions.get(info.di as usize)
                    .map(|d| d.line_end)
                    .unwrap_or(info.line);
                inject_body_into_obj(
                    &mut node,
                    &info.file_path,
                    info.line,
                    caller_line_end,
                    &mut self.file_cache,
                    &mut self.total_body_lines_emitted,
                    self.ctx.max_body_lines,
                    self.ctx.max_total_body_lines,
                    self.ctx.include_doc_comments,
                    None, None,
                );
            }

            callers.push(node);
        }

        // Interface resolution: expand to find callers via interface implementations.
        //
        // Root (current_depth == 0): always expand. The inner loop is naturally
        // gated by `name_index[method_lower]` ∩ Interface parents, so noise from
        // unrelated interfaces (e.g., `IDisposable` for a `DoWork` query) is
        // already filtered there.
        //
        // Mid-tree (current_depth > 0): pre-gate via `interfaces_declaring_method`.
        // Without the gate, every node would pay the cost of scanning
        // `name_index[method_lower]` even when the caller's class implements
        // no interface declaring that method. Dedup via `visited` so the same
        // (class, method) pair is not re-expanded across multiple branches.
        //
        // A C# namesake of the exact root skips this: its own search already covers calls
        // through interfaces and base types, and the expansion would mix its overloads again.
        if self.ctx.resolution_policy.expands_interface_implementations()
            && csharp_namesake.is_none()
        {
            let should_expand = if current_depth == 0 {
                true
            } else if let Some(pc) = parent_class {
                let has_match = !self.cached_interfaces_declaring(pc, method_lower).is_empty();
                if !has_match {
                    false
                } else {
                    let dedup_key =
                        format!("iface_expand:{}:{}", pc.to_lowercase(), method_lower);
                    self.visited.insert(dedup_key, None)
                }
            } else {
                false
            };
            if should_expand && !self.total_limit_hit {
                walk.schedule(self.ctx.def_idx, method_lower, parent_class);
            }
        }

        callers
    }
}

/// Build a template callee tree (direction = "down"): find child components
/// referenced in Angular templates. Recursive — follows selector → class → template_children.
#[cfg(test)]
fn build_template_callee_tree(
    class_name: &str,
    max_depth: usize,
    current_depth: usize,
    def_idx: &DefinitionIndex,
    visited: &mut HashSet<String>,
) -> Vec<Value> {
    let exclude_patterns = super::utils::ExcludePatterns::from_dirs(&[]);
    let exclude_file_lower = Vec::new();
    let context = TemplateTraversalContext {
        def_idx,
        scope: TemplateTraversalScope {
            production_only: false,
            exclude_patterns: &exclude_patterns,
            exclude_file_lower: &exclude_file_lower,
            ext_filter_list: &def_idx.extensions,
        },
    };
    let mut reasons = std::collections::BTreeSet::new();
    build_template_callee_tree_with_reasons(
        class_name,
        None,
        max_depth,
        current_depth,
        &context,
        visited,
        &mut reasons,
    )
}

fn build_template_callee_tree_with_reasons(
    class_name: &str,
    exact_definition_index: Option<u32>,
    max_depth: usize,
    current_depth: usize,
    context: &TemplateTraversalContext<'_>,
    visited: &mut HashSet<String>,
    reasons: &mut std::collections::BTreeSet<String>,
) -> Vec<Value> {
    let def_idx = context.def_idx;
    if current_depth >= max_depth {
        return Vec::new();
    }
    let class_lower = class_name.to_lowercase();
    let matching_defs: Vec<u32> = if let Some(definition_index) = exact_definition_index {
        vec![definition_index]
    } else {
        def_idx
            .name_index
            .get(&class_lower)
            .map(|indices| {
                indices
                    .iter()
                    .filter(|&&definition_index| {
                        def_idx
                            .definitions
                            .get(definition_index as usize)
                            .is_some_and(|definition| definition.kind == DefinitionKind::Class)
                    })
                    .copied()
                    .collect()
            })
            .unwrap_or_default()
    };

    let mut results = Vec::new();
    for definition_index in matching_defs {
        if !context.includes_definition(definition_index) {
            continue;
        }
        record_angular_component_resolution_reasons(definition_index, def_idx, reasons);
        let Some(children) = def_idx.template_children.get(&definition_index) else {
            continue;
        };
        for child_selector in children {
            if !visited.insert(child_selector.clone()) {
                continue;
            }
            let mut node = json!({
                "nodeKind": "template_callee",
                "selector": child_selector,
                "templateUsage": true,
            });
            if let Some(child_def_indices) = def_idx.selector_index.get(child_selector) {
                let active_child_indices: Vec<_> = child_def_indices
                    .iter()
                    .copied()
                    .filter(|child_definition_index| {
                        let Some(definition) =
                            def_idx.definitions.get(*child_definition_index as usize)
                        else {
                            return false;
                        };
                        definition.kind == DefinitionKind::Class
                            && def_idx.file_index.get(&definition.file_id).is_some_and(
                                |definitions| definitions.contains(child_definition_index),
                            )
                    })
                    .collect();
                let valid_child_indices: Vec<_> = active_child_indices
                    .iter()
                    .copied()
                    .filter(|child_definition_index| {
                        context.includes_definition(*child_definition_index)
                    })
                    .collect();
                if !active_child_indices.is_empty() && valid_child_indices.is_empty() {
                    continue;
                }
                if let [child_definition_index] = valid_child_indices.as_slice()
                    && let Some(child_definition) =
                        def_idx.definitions.get(*child_definition_index as usize)
                {
                    record_angular_component_resolution_reasons(
                        *child_definition_index,
                        def_idx,
                        reasons,
                    );
                    node["class"] = json!(child_definition.name);
                    node["line"] = json!(child_definition.line_start);
                    if let Some(file) = def_idx.files.get(child_definition.file_id as usize)
                        && let Some(file_name) =
                            Path::new(file).file_name().and_then(|file| file.to_str())
                    {
                        node["file"] = json!(file_name);
                    }
                    let sub = build_template_callee_tree_with_reasons(
                        &child_definition.name,
                        Some(*child_definition_index),
                        max_depth,
                        current_depth + 1,
                        context,
                        visited,
                        reasons,
                    );
                    if !sub.is_empty() {
                        node["children"] = json!(sub);
                    }
                } else if valid_child_indices.len() > 1 {
                    let mut candidates = Vec::with_capacity(valid_child_indices.len().min(10));
                    for child_definition_index in valid_child_indices.iter().take(10) {
                        let Some(definition) =
                            def_idx.definitions.get(*child_definition_index as usize)
                        else {
                            continue;
                        };
                        let mut candidate = json!({
                            "class": definition.name,
                            "line": definition.line_start,
                        });
                        if let Some(file) = def_idx.files.get(definition.file_id as usize)
                            && let Some(file_name) =
                                Path::new(file).file_name().and_then(|file| file.to_str())
                        {
                            candidate["file"] = json!(file_name);
                        }
                        candidates.push(candidate);
                    }
                    reasons.insert("ambiguous_template_selector".to_string());
                    node["resolution"] = json!("ambiguous");
                    node["reason"] = json!("ambiguous_template_selector");
                    node["totalCandidates"] = json!(valid_child_indices.len());
                    node["candidatesTruncated"] =
                        json!(valid_child_indices.len() > candidates.len());
                    node["candidates"] = json!(candidates);
                } else if !child_def_indices.is_empty() {
                    reasons.insert("stale_template_selector_index".to_string());
                    node["resolution"] = json!("unresolved");
                    node["reason"] = json!("stale_template_selector_index");
                }
            } else {
                reasons.insert("unresolved_template_selector".to_string());
                node["resolution"] = json!("unresolved");
                node["reason"] = json!("unresolved_template_selector");
            }
            results.push(node);
        }
    }
    results
}

/// Find parent components that reference a given selector in their templates
/// (direction = "up" for Angular template navigation). Recursive — follows
/// selector → parent class → parent's selector → grandparent class → ...
#[cfg(test)]
fn find_template_parents(
    selector: &str,
    max_depth: usize,
    current_depth: usize,
    def_idx: &DefinitionIndex,
    visited: &mut HashSet<String>,
) -> Vec<Value> {
    let exclude_patterns = super::utils::ExcludePatterns::from_dirs(&[]);
    let exclude_file_lower = Vec::new();
    let context = TemplateTraversalContext {
        def_idx,
        scope: TemplateTraversalScope {
            production_only: false,
            exclude_patterns: &exclude_patterns,
            exclude_file_lower: &exclude_file_lower,
            ext_filter_list: &def_idx.extensions,
        },
    };
    let mut reasons = std::collections::BTreeSet::new();
    find_template_parents_with_reasons(
        selector,
        max_depth,
        current_depth,
        &context,
        visited,
        &mut reasons,
    )
}

fn find_template_parents_with_reasons(
    selector: &str,
    max_depth: usize,
    current_depth: usize,
    context: &TemplateTraversalContext<'_>,
    visited: &mut HashSet<String>,
    reasons: &mut std::collections::BTreeSet<String>,
) -> Vec<Value> {
    let def_idx = context.def_idx;
    if current_depth >= max_depth {
        return Vec::new();
    }
    let selector_key = selector.to_ascii_lowercase();
    if !visited.insert(selector_key.clone()) {
        return Vec::new();
    }
    let Some(parent_indices) = def_idx.template_parents.get(&selector_key) else {
        return Vec::new();
    };

    let mut parents = Vec::new();
    for parent_definition_index in parent_indices {
        let Some(parent_definition) =
            def_idx.definitions.get(*parent_definition_index as usize)
        else {
            reasons.insert("stale_template_definition".to_string());
            continue;
        };
        if !context.includes_definition(*parent_definition_index) {
            continue;
        }
        record_angular_component_resolution_reasons(
            *parent_definition_index,
            def_idx,
            reasons,
        );
        let mut node = json!({
            "nodeKind": "template_parent",
            "class": parent_definition.name,
            "line": parent_definition.line_start,
            "templateUsage": true,
        });
        if let Some(file) = def_idx.files.get(parent_definition.file_id as usize)
            && let Some(file_name) =
                Path::new(file).file_name().and_then(|file| file.to_str())
        {
            node["file"] = json!(file_name);
        }
        let parent_selector = angular_component_selector(*parent_definition_index, def_idx);
        let mut grandparents = Vec::new();
        if let Some(parent_selector) = parent_selector {
            node["selector"] = json!(parent_selector);
            grandparents = find_template_parents_with_reasons(
                &parent_selector,
                max_depth,
                current_depth + 1,
                context,
                visited,
                reasons,
            );
        }
        if current_depth + 1 < max_depth {
            grandparents.extend(angular_root_nodes(*parent_definition_index, context, reasons));
        }
        if !grandparents.is_empty() {
            node["parents"] = json!(grandparents);
        }
        parents.push(node);
    }
    parents
}

/// Build a callee tree (direction = "down"): find what methods are called by this method.
/// Uses pre-computed call graph from AST analysis (method_calls in DefinitionIndex).
fn count_nodes_by_kind(nodes: &[Value], node_kind: &str) -> usize {
    nodes.iter().map(|node| {
        usize::from(node["nodeKind"].as_str() == Some(node_kind))
            + node["callers"].as_array()
                .map(|children| count_nodes_by_kind(children, node_kind))
                .unwrap_or(0)
            + node["callees"].as_array()
                .map(|children| count_nodes_by_kind(children, node_kind))
                .unwrap_or(0)
    }).sum()
}

struct CalleeTreeBuilder<'a> {
    ctx: &'a CallerTreeContext<'a>,
    csharp_imports: CSharpDownImports,
    max_depth: usize,
    visited: VisitedMethods,
    file_cache: HashMap<String, Option<super::utils::BodySource>>,
    total_body_lines_emitted: usize,
    total_limit_hit: bool,
    per_level_dropped: usize,
    root_page_offset: usize,
    root_page_size: usize,
    root_total_candidates: usize,
    unresolved_call_reasons: std::collections::BTreeMap<String, usize>,
    unverified_member_sites: HashSet<(u32, usize)>,
}

impl CalleeTreeBuilder<'_> {
    fn select_root_candidate(&mut self, current_depth: usize, position: usize) -> bool {
        if current_depth != 0 {
            return true;
        }
        let selected = position >= self.root_page_offset
            && (self.root_page_size == 0
                || position < self.root_page_offset.saturating_add(self.root_page_size));
        if !selected {
            self.root_total_candidates = position.saturating_add(1);
        }
        selected
    }

    fn record_selected_root(&mut self, current_depth: usize, position: usize) {
        if current_depth == 0 {
            self.root_total_candidates = position.saturating_add(1);
        }
    }

    fn build(
        &mut self,
        method_name: &str,
        class_filter: Option<&str>,
        current_depth: usize,
    ) -> Vec<Value> {
        self.build_with_root(method_name, class_filter, current_depth, None)
    }

    fn build_exact_root(
        &mut self,
        method_name: &str,
        class_filter: Option<&str>,
        current_depth: usize,
        root_definition: u32,
    ) -> Vec<Value> {
        self.build_with_root(
            method_name,
            class_filter,
            current_depth,
            Some(root_definition),
        )
    }

    fn build_with_root(
        &mut self,
        method_name: &str,
        class_filter: Option<&str>,
        current_depth: usize,
        root_definition: Option<u32>,
    ) -> Vec<Value> {
        if current_depth >= self.max_depth || self.total_limit_hit {
            return Vec::new();
        }
        let def_idx = self.ctx.def_idx;
        let _ext_filter = self.ctx.ext_filter;
        let limits = self.ctx.limits;
        let node_count = self.ctx.node_count;

        let method_lower = method_name.to_lowercase();

        let target_line = root_definition
            .and_then(|definition| def_idx.definitions.get(definition as usize))
            .map(|definition| definition.line_start)
            .or_else(|| find_target_line(def_idx, &method_lower, class_filter));

        // Use class.method.line as visit key to distinguish overloads. The definition
        // separates methods with the same key in different files.
        let visit_key = if let Some(cls) = class_filter {
            format!("{}.{}.{}", cls.to_lowercase(), method_lower, target_line.unwrap_or(0))
        } else {
            format!("{}.{}", method_lower, target_line.unwrap_or(0))
        };
        if !self.visited.insert(visit_key, root_definition) {
            return Vec::new();
        }

        // Find all definitions of this method (with their def_idx indices)
        let mut method_def_indices: Vec<u32> = def_idx.name_index
            .get(&method_lower)
            .map(|indices| {
                indices.iter()
                    .filter(|&&di| {
                        def_idx.definitions.get(di as usize)
                            .is_some_and(|d| {
                                let kind_ok = d.kind == DefinitionKind::Method || d.kind == DefinitionKind::Constructor || d.kind == DefinitionKind::Function
                                    || d.kind == DefinitionKind::Field || d.kind == DefinitionKind::Variable
                                    || d.kind == DefinitionKind::StoredProcedure || d.kind == DefinitionKind::SqlFunction;
                                if !kind_ok { return false; }
                                if matches!(d.kind, DefinitionKind::Field | DefinitionKind::Variable)
                                    && !d.modifiers.iter().any(|modifier| modifier == "callable")
                                {
                                    return false;
                                }

                                // Apply class filter: only match methods whose parent matches
                                if let Some(cls) = class_filter {
                                    let cls_lower = cls.to_lowercase();
                                    match &d.parent {
                                        Some(parent) => parent.to_lowercase() == cls_lower,
                                        None => false,
                                    }
                                } else {
                                    true
                                }
                            })
                    })
                    .copied()
                    .collect()
            })
            .unwrap_or_default();

        if let Some(root_definition) = root_definition {
            method_def_indices.retain(|&definition| definition == root_definition);
        }
        if method_def_indices.is_empty() {
            return Vec::new();
        }

        let mut callees: Vec<Value> = Vec::new();
        let mut seen_callees: HashMap<u32, Option<usize>> = HashMap::new();
        let mut seen_ambiguous_calls: HashSet<(u32, &str, u32)> = HashSet::new();
        let mut level_candidates_seen = 0usize;

        'methods: for &method_di in &method_def_indices {
            // Get pre-computed call sites for this method
            let call_sites = match def_idx.method_calls.get(&method_di) {
                Some(calls) => calls,
                None => continue,
            };

            for (call_ordinal, call) in call_sites.iter().enumerate() {
                let jsx_column = call.call_kind.jsx_column();
                if call.call_kind.typescript_import().is_some() || jsx_column.is_some() {
                    let outcome = def_idx.typescript_import_graph().by_site.get(&(method_di, call_ordinal));
                    let reason = match outcome.map(AsRef::as_ref) {
                        Some(ImportResolution::Exact(_)) => None,
                        Some(ImportResolution::Partial { reason, .. }) => Some(reason.code()),
                        None if jsx_column.is_some() => Some("typescript_unresolved_jsx_binding"),
                        None => Some("typescript_module_facts_missing"),
                    };
                    if let Some(reason) = reason {
                        if self.unverified_member_sites.insert((method_di, call_ordinal)) {
                            *self.unresolved_call_reasons.entry(reason.to_string()).or_default() += 1;
                        }
                        continue;
                    }
                }
                let partial = partial_receiver(def_idx, method_di, call_ordinal);
                if matches!(partial, Some(PartialReceiver::Uncertain))
                    && self.unverified_member_sites.insert((method_di, call_ordinal))
                {
                    *self.unresolved_call_reasons.entry(UNVERIFIED_PARTIAL_FIELD.to_string()).or_default() += 1;
                }
                if let Some(reason) = call.call_kind.unresolved_reason() {
                    *self
                        .unresolved_call_reasons
                        .entry(reason.to_string())
                        .or_insert(0) += 1;
                    continue;
                }
                let caller_parent = def_idx.definitions.get(method_di as usize)
                    .and_then(|d| d.parent.as_deref());
                let (resolution, unverified_member_targets) = resolve_call_site_for_graph_with_evidence(
                    call,
                    def_idx,
                    method_di,
                    call_ordinal,
                    caller_parent,
                    self.ctx.resolution_policy,
                    self.ctx.production_only,
                    Some(&mut self.csharp_imports),
                );
                if unverified_member_targets.iter().any(|&candidate| {
                    let Some(definition) = def_idx.definitions.get(candidate as usize) else { return false };
                    let Some(file) = def_idx.files.get(definition.file_id as usize) else { return false };
                    self.ctx.passes_file_filters(file)
                        && (!self.ctx.production_only || !excluded_from_production(definition, file))
                }) && self.unverified_member_sites.insert((method_di, call_ordinal)) {
                    *self.unresolved_call_reasons
                        .entry(UNVERIFIED_TYPESCRIPT_MEMBER_TARGET.to_string()).or_insert(0) += 1;
                }
                let resolved = match resolution {
                    CSharpCallResolution::Resolved(candidates) => candidates,
                    CSharpCallResolution::Ambiguous(candidates) => {
                        let shape = def_idx.csharp_semantics.call_shape(method_di, call_ordinal);
                        let source_start = shape.map(|value| value.source_start).unwrap_or(call.line);
                        let call_key = (method_di, call.method_name.as_str(), source_start);
                        if seen_ambiguous_calls.contains(&call_key) {
                            continue;
                        }
                        if level_candidates_seen >= limits.max_callers_per_level {
                            seen_ambiguous_calls.insert(call_key);
                            self.per_level_dropped += 1;
                            continue;
                        }
                        let candidate_position = level_candidates_seen;
                        level_candidates_seen += 1;
                        seen_ambiguous_calls.insert(call_key);
                        if !self.select_root_candidate(current_depth, candidate_position) {
                            continue;
                        }
                        if !try_reserve_graph_node(
                            node_count,
                            limits.max_total_nodes,
                            &mut self.total_limit_hit,
                        ) {
                            break 'methods;
                        }
                        self.record_selected_root(current_depth, candidate_position);

                        let mut node = json!({
                            "nodeKind": "ambiguousCall",
                            "method": call.method_name,
                            "callSite": {
                                "line": call.line,
                                "sourceStart": shape.map(|value| value.source_start),
                                "sourceEnd": shape.map(|value| value.source_end),
                            },
                            "resolution": csharp_ambiguous_call_resolution(
                                def_idx,
                                method_di,
                                &candidates,
                            ),
                        });
                        if let Some(caller_file) = def_idx.definitions.get(method_di as usize)
                            .and_then(|definition| def_idx.files.get(definition.file_id as usize))
                            .and_then(|path| Path::new(path).file_name())
                            .and_then(|name| name.to_str())
                        {
                            node["callSite"]["file"] = json!(caller_file);
                        }
                        callees.push(node);
                        continue;
                    }
                };

                for callee_di in resolved {
                    let callee_def = match def_idx.definitions.get(callee_di as usize) {
                        Some(d) => d,
                        None => continue,
                    };

                    let callee_file = def_idx.files.get(callee_def.file_id as usize)
                        .map(|s| s.as_str()).unwrap_or("");

                    if !self.ctx.passes_file_filters(callee_file) {
                        continue;
                    }
                    if self.ctx.production_only && excluded_from_production(callee_def, callee_file) {
                        continue;
                    }

                    let add_jsx_site = |node: &mut Value, column| {
                        let caller_file = &def_idx.files[def_idx.definitions[method_di as usize].file_id as usize];
                        append_jsx_call_site(node, &typescript_relative_path(def_idx, caller_file), call.line, column);
                        if node.get("symbolId").is_none() && let Some(id) = def_idx.ts_symbol_id(callee_di) {
                            node["symbolId"] = json!(id);
                        }
                        node["file"] = json!(typescript_relative_path(def_idx, callee_file));
                    };
                    if let Some(&previous) = seen_callees.get(&callee_di) {
                        if let (Some(previous), Some(column)) = (previous, jsx_column) {
                            add_jsx_site(&mut callees[previous], column);
                        }
                        continue;
                    }
                    if level_candidates_seen >= limits.max_callers_per_level {
                        seen_callees.insert(callee_di, None);
                        self.per_level_dropped += 1;
                        continue;
                    }
                    let candidate_position = level_candidates_seen;
                    level_candidates_seen += 1;
                    seen_callees.insert(callee_di, None);
                    if !self.select_root_candidate(current_depth, candidate_position) {
                        continue;
                    }
                    if !try_reserve_graph_node(
                        node_count,
                        limits.max_total_nodes,
                        &mut self.total_limit_hit,
                    ) {
                        break 'methods;
                    }
                    self.record_selected_root(current_depth, candidate_position);

                    let sub_callees = self.build_with_root(
                        &callee_def.name,
                        callee_def.parent.as_deref(),
                        current_depth + 1,
                        Some(callee_di),
                    );

                    let mut node = json!({
                        "nodeKind": "callee",
                        "method": callee_def.name,
                        "line": callee_def.line_start,
                        "callSiteLine": call.line,
                    });
                    if let Some(ref parent) = callee_def.parent {
                        node["class"] = json!(parent);
                    }
                    if call.call_kind.typescript_import().is_some() {
                        node["file"] = json!(typescript_relative_path(def_idx, callee_file));
                    } else if let Some(fname) = Path::new(callee_file).file_name().and_then(|f| f.to_str()) {
                        node["file"] = json!(fname);
                    }
                    if let Some(column) = jsx_column {
                        add_jsx_site(&mut node, column);
                    }
                    if let Some(PartialReceiver::Typed(_, ty)) = partial {
                        node["receiverType"] = json!(ty);
                    } else if let Some(ref recv) = call.receiver_type {
                        node["receiverType"] = json!(recv);
                    }
                    if !sub_callees.is_empty() {
                        node["callees"] = json!(sub_callees);
                    }

                    // Inject body if requested
                    if self.ctx.include_body {
                        inject_body_into_obj(
                            &mut node,
                            callee_file,
                            callee_def.line_start,
                            callee_def.line_end,
                            &mut self.file_cache,
                            &mut self.total_body_lines_emitted,
                            self.ctx.max_body_lines,
                            self.ctx.max_total_body_lines,
                            self.ctx.include_doc_comments,
                            None, None,
                        );
                    }

                    seen_callees.insert(callee_di, Some(callees.len()));
                    callees.push(node);
                }
            }
        }

        callees
    }
}

/// Check if `class_name` could be an implementation of `interface_name`.
///
/// Strategy (ordered by reliability):
/// 1. Exact I-prefix convention: IFoo → Foo
/// 2. Suffix-tolerant: strip "I" prefix from interface → stem; check if class_name
///    contains the stem (case-insensitive). E.g., IDataModelService → stem "DataModelService"
///    → matches "DataModelWebService" because it contains "DataModelService".
///
/// To reduce false positives, the stem must be at least 4 characters.
fn is_implementation_of(class_name: &str, interface_name: &str) -> bool {
    // Must start with "I" followed by uppercase
    let second_char = match interface_name.strip_prefix('I').and_then(|s| s.chars().next()) {
        Some(c) => c,
        None => return false,
    };
    if !second_char.is_uppercase() {
        return false;
    }

    let stem = &interface_name[1..]; // strip "I" prefix

    // Exact match (existing convention)
    if class_name.eq_ignore_ascii_case(stem) {
        return true;
    }

    // Stem too short → skip fuzzy to avoid false positives
    if stem.len() < 5 {
        return false;
    }

    // Suffix-tolerant matching (case-insensitive):
    let class_lower = class_name.to_lowercase();
    let stem_lower = stem.to_lowercase();

    // 1. class_name contains the entire stem as a contiguous substring
    //    e.g., "MyDataModelServiceImpl" contains "datamodelservice"
    if class_lower.contains(&stem_lower) {
        return true;
    }

    // 2. Shared prefix covering at least half the stem length (and at least 4 chars)
    //    e.g., "DataModelWebService" and "DataModelService" share prefix "datamodel" (9 chars)
    //    9 * 2 >= 16 (stem len) → match. This handles cases where extra words are inserted
    //    between stem parts, while avoiding false positives like "DataProcessor" matching
    //    "IDataModelService" (prefix "data" = 4 chars, 4*2=8 < 16 → no match).
    let common_prefix_len = class_lower.bytes()
        .zip(stem_lower.bytes())
        .take_while(|(a, b)| a == b)
        .count();

    common_prefix_len >= 4 && common_prefix_len * 2 >= stem_lower.len()
}

/// Find all classes that implement a given interface, using the base_type_index.
/// Returns lowercased class names.
fn find_implementations_of_interface(
    def_idx: &DefinitionIndex,
    interface_name_lower: &str,
) -> Vec<String> {
    let mut impls = Vec::new();
    if let Some(impl_indices) = def_idx.base_type_index.get(interface_name_lower) {
        for &ii in impl_indices {
            if let Some(impl_def) = def_idx.definitions.get(ii as usize)
                && matches!(impl_def.kind,
                    DefinitionKind::Class | DefinitionKind::Struct | DefinitionKind::Record)
                {
                    impls.push(impl_def.name.to_lowercase());
                }
        }
    }
    impls
}

fn is_interface_type(def_idx: &DefinitionIndex, type_name_lower: &str) -> bool {
    let base_name = type_name_lower.split('<').next().unwrap_or(type_name_lower);
    def_idx
        .name_index
        .get(base_name)
        .is_some_and(|indices| {
            indices.iter().any(|&di| {
                def_idx
                    .definitions
                    .get(di as usize)
                    .is_some_and(|definition| definition.kind == DefinitionKind::Interface)
            })
        })
}



/// Detect generic parameters on the declared type, excluding generic base types.
pub(super) fn csharp_type_definition_is_generic(definition: &DefinitionEntry) -> bool {
    let Some(signature) = definition.signature.as_deref() else {
        return false;
    };
    let signature = csharp_source_code_only(signature);
    let signature = signature.as_str();
    ["class ", "struct ", "interface ", "record "]
        .into_iter()
        .flat_map(|keyword| {
            signature.match_indices(keyword).filter_map(move |(index, _)| {
                let mut declaration = signature[index + keyword.len()..].trim_start();
                if keyword == "record " {
                    declaration = declaration.strip_prefix("class ")
                        .or_else(|| declaration.strip_prefix("struct "))
                        .unwrap_or(declaration)
                        .trim_start();
                }
                let name_end = declaration.find(|character: char| {
                    character != '_' && !character.is_alphanumeric()
                }).unwrap_or(declaration.len());
                (declaration.get(..name_end) == Some(definition.name.as_str()))
                    .then(|| (index, declaration[name_end..].trim_start().starts_with('<')))
            })
        })
        .max_by_key(|(index, _)| *index)
        .is_some_and(|(_, is_generic)| is_generic)
}

fn type_definition_is_generic(
    def_idx: &DefinitionIndex,
    definition: &DefinitionEntry,
) -> bool {
    let is_csharp = def_idx.files
        .get(definition.file_id as usize)
        .and_then(|file| Path::new(file).extension())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("cs"));
    if is_csharp {
        csharp_type_definition_is_generic(definition)
    } else {
        definition.signature.as_deref().is_some_and(|signature| signature.contains('<'))
    }
}

fn is_class_generic(def_idx: &DefinitionIndex, class_name_lower: &str) -> bool {
    def_idx.name_index.get(class_name_lower).is_some_and(|indices| {
        indices.iter().any(|&definition_index| {
            def_idx.definitions.get(definition_index as usize).is_some_and(|definition| {
                matches!(
                    definition.kind,
                    DefinitionKind::Class
                        | DefinitionKind::Struct
                        | DefinitionKind::Record
                        | DefinitionKind::Interface
                ) && type_definition_is_generic(def_idx, definition)
            })
        })
    })
}

/// Resolve a CallSite to actual definition indices in the definition index.
/// Uses receiver_type to disambiguate when available. When receiver is unknown,
/// scopes to the caller's own class if `caller_parent` is provided, otherwise
/// falls back to accepting all matching methods.
enum CSharpCallResolution {
    Resolved(Vec<u32>),
    Ambiguous(Vec<u32>),
}

fn call_site_kind_matches(call_kind: CallSiteKind, definition: &DefinitionEntry) -> bool {
    let callable_value = matches!(definition.kind, DefinitionKind::Field | DefinitionKind::Variable)
        && definition
            .modifiers
            .iter()
            .any(|modifier| modifier == "callable");
    match call_kind {
        CallSiteKind::Unknown => matches!(
            definition.kind,
            DefinitionKind::Method
                | DefinitionKind::Constructor
                | DefinitionKind::Function
                | DefinitionKind::StoredProcedure
                | DefinitionKind::SqlFunction
        ),
        CallSiteKind::SqlExecute => definition.kind == DefinitionKind::StoredProcedure,
        CallSiteKind::SqlScalarFunction => definition.kind == DefinitionKind::SqlFunction,
        CallSiteKind::SqlRelation => false,
        CallSiteKind::Constructor => definition.kind == DefinitionKind::Constructor,
        CallSiteKind::TypeScriptMember => matches!(
            definition.kind,
            DefinitionKind::Method | DefinitionKind::Function
        ) || callable_value,
        CallSiteKind::TypeScriptAnalysisIncomplete
        | CallSiteKind::RustUnexpandedMacro
        | CallSiteKind::RustAnalysisIncomplete
        | CallSiteKind::RustUnindexedNestedCallable => false,
        CallSiteKind::TypeScriptSameFile { .. }
        | CallSiteKind::TypeScriptLocalCallable { .. } => {
            definition.kind == DefinitionKind::Function || callable_value
        }
        CallSiteKind::TypeScriptDynamicCallableParameter
        | CallSiteKind::TypeScriptUnresolvedLocal
        | CallSiteKind::TypeScriptModuleCall { .. }
        | CallSiteKind::TypeScriptJsx { .. }
        | CallSiteKind::TypeScriptUnknownGlobal => false,
    }
}

fn resolve_call_site_for_graph(
    call: &CallSite,
    def_idx: &DefinitionIndex,
    caller_def_idx: u32,
    call_ordinal: usize,
    caller_parent: Option<&str>,
    policy: ResolutionPolicy,
    production_only: bool,
) -> CSharpCallResolution {
    resolve_call_site_for_graph_with_evidence(
        call, def_idx, caller_def_idx, call_ordinal, caller_parent, policy, production_only, None,
    ).0
}

#[allow(clippy::too_many_arguments)]
fn resolve_call_site_for_graph_with_evidence(
    call: &CallSite,
    def_idx: &DefinitionIndex,
    caller_def_idx: u32,
    call_ordinal: usize,
    caller_parent: Option<&str>,
    policy: ResolutionPolicy,
    production_only: bool,
    csharp_imports: Option<&mut CSharpDownImports>,
) -> (CSharpCallResolution, Vec<u32>) {
    if call.call_kind.typescript_import().is_some() || call.call_kind.jsx_column().is_some() {
        let targets = match def_idx.typescript_import_graph().by_site.get(&(caller_def_idx, call_ordinal))
            .map(AsRef::as_ref)
        {
            Some(ImportResolution::Exact(target)) if !production_only || {
                let def = &def_idx.definitions[*target as usize];
                !excluded_from_production(def, &def_idx.files[def.file_id as usize])
            } => vec![*target],
            _ => Vec::new(),
        };
        return (CSharpCallResolution::Resolved(targets), Vec::new());
    }
    let typed;
    let partial = partial_receiver(def_idx, caller_def_idx, call_ordinal);
    let call = match partial {
        Some(PartialReceiver::Typed(_, ty)) => {
            typed = with_field_type(call, ty);
            &typed
        }
        Some(PartialReceiver::Uncertain) | None => call,
    };
    let outcome = resolve_call_site_with_evidence(
        call,
        def_idx,
        Some(caller_def_idx),
        caller_parent,
        policy,
    );
    let with_evidence = |resolution| (resolution, outcome.unverified_member_targets);
    let mut legacy: Vec<_> = outcome.targets
        .into_iter()
        .filter(|&candidate| {
            if !production_only {
                return true;
            }
            let Some(definition) = def_idx.definitions.get(candidate as usize) else {
                return false;
            };
            let file = def_idx.files.get(definition.file_id as usize)
                .map(String::as_str)
                .unwrap_or("");
            !excluded_from_production(definition, file)
        })
        .collect();
    let Some(shape) = def_idx.csharp_semantics.call_shape(caller_def_idx, call_ordinal) else {
        if let Some(shape) = def_idx.ts_invocation_shape(caller_def_idx, call_ordinal) {
            let caller_file = def_idx.definitions[caller_def_idx as usize].file_id;
            if let Some(owner_line) = shape.constructor_owner_line {
                let mut constructors: Vec<_> = def_idx.name_index.get("constructor")
                    .into_iter().flatten().copied().filter(|&candidate| {
                        let def = &def_idx.definitions[candidate as usize];
                        def.kind == DefinitionKind::Constructor
                            && def.file_id == caller_file
                            && def.parent.as_deref() == Some(call.method_name.as_str())
                            && def_idx.ts_overload_owner(caller_file, candidate)
                                .is_some_and(|owner| owner.line_start == owner_line)
                            && (!production_only
                                || !excluded_from_production(def, &def_idx.files[def.file_id as usize]))
                    }).collect();
                if !constructors.is_empty() {
                    constructors.retain(|&id| def_idx.ts_overload_applies(id, shape));
                    return with_evidence(if constructors.len() > 1 {
                        CSharpCallResolution::Ambiguous(constructors)
                    } else {
                        CSharpCallResolution::Resolved(constructors)
                    });
                }
            } else {
                if let Some(static_receiver) = shape.static_receiver
                    && legacy.iter().any(|&id| def_idx.ts_overload_group(id).is_some())
                {
                    legacy.retain(|&id| {
                        !is_typescript_definition(def_idx, id)
                            || def_idx.definitions[id as usize].modifiers.iter().any(|m| m == "static") == static_receiver
                    });
                }
                if let Some(receiver) = call.receiver_type.as_deref() {
                    let namesake = |id: u32| {
                        let def = &def_idx.definitions[id as usize];
                        def.parent.as_deref() == Some(receiver) && is_typescript_definition(def_idx, id)
                    };
                    let mut files = legacy.iter().copied().filter(|&id| namesake(id))
                        .map(|id| def_idx.definitions[id as usize].file_id);
                    if let Some(first) = files.next()
                        && files.any(|file| file != first)
                        && legacy.iter().any(|&id| namesake(id) && def_idx.ts_overload_group(id).is_some())
                    {
                        if legacy.iter().any(|&id| namesake(id) && def_idx.definitions[id as usize].file_id == caller_file) {
                            legacy.retain(|&id| !namesake(id) || def_idx.definitions[id as usize].file_id == caller_file);
                        } else {
                            // Argument types cannot establish which same-named owner a receiver denotes.
                            return with_evidence(CSharpCallResolution::Ambiguous(legacy));
                        }
                    }
                }
                legacy.retain(|&candidate| def_idx.ts_overload_applies(candidate, shape));
            }
        }
        return with_evidence(CSharpCallResolution::Resolved(legacy));
    };
    let mut typed_shape;
    let shape = if let Some(PartialReceiver::Typed(ty, _)) = partial {
        typed_shape = shape.clone();
        typed_shape.receiver = CSharpTypeEvidence::Exact(ty);
        typed_shape.receiver_form = CSharpReceiverForm::Value;
        &typed_shape
    } else {
        shape
    };
    let mut structured: Vec<_> = def_idx.name_index
        .get(&call.method_name.to_lowercase())
        .into_iter()
        .flatten()
        .filter_map(|&candidate| {
            let definition = def_idx.definitions.get(candidate as usize)?;
            if definition.name != call.method_name
                || !call_site_kind_matches(call.call_kind, definition)
            {
                return None;
            }
            let active = def_idx.file_index.get(&definition.file_id)
                .is_some_and(|definitions| definitions.contains(&candidate));
            let file = def_idx.files.get(definition.file_id as usize)
                .map(String::as_str)
                .unwrap_or("");
            if !active || (production_only && excluded_from_production(definition, file)) {
                return None;
            }
            def_idx.csharp_semantics.callable_for_definition(candidate)
                .map(|callable| (candidate, callable))
        })
        .collect();
    if structured.is_empty() {
        if matches!(partial, Some(PartialReceiver::Uncertain)) {
            return with_evidence(CSharpCallResolution::Resolved(Vec::new()));
        }
        return with_evidence(CSharpCallResolution::Resolved(legacy));
    }

    let mut types = None;
    let mut static_owner_matches = |candidate, callable: &CSharpCallableRecord| {
        if !csharp_definition_has_modifier(def_idx, candidate, "static") {
            return false;
        }
        if csharp_receiver_names_owner(def_idx, call, shape, candidate, callable) {
            return true;
        }
        let Some(receiver) = call.receiver_type.as_deref() else { return false };
        let types = types.get_or_insert_with(|| CSharpReceiverTypes::new(
            def_idx, receiver, shape.receiver_form == CSharpReceiverForm::NotAValue,
        ));
        def_idx.csharp_semantics.strings.get(callable.qualified_parent)
            .is_some_and(|parent| types.inheritance(parent) == CSharpInheritance::Yes)
    };
    // Only a predefined or explicitly generic type rules out a value or alias.
    // Filter before both overload paths so fallback cannot restore a rejected owner.
    if shape.receiver == CSharpTypeEvidence::Unknown && !shape.base_receiver
        && shape.receiver_form == CSharpReceiverForm::NotAValue
    {
        structured.retain(|&(id, method)| static_owner_matches(id, method));
    }

    let mut applicable: Vec<_> = structured.iter().copied()
        .filter(|(_, callable)| {
            csharp_static_form_is_possible(def_idx, call, callable, shape)
                && csharp_candidate_applies(def_idx, callable, shape)
        })
        .collect();
    csharp_keep_converting_overloads(
        def_idx, shape, &structured, &mut applicable, false,
        |candidate, callable| {
            csharp_converting_call_applies(def_idx, call, caller_def_idx, candidate, callable, shape)
        },
    );
    let owner_matches: Vec<_> = applicable.iter()
        .filter(|(candidate, callable)| {
            csharp_receiver_matches(
                def_idx,
                call,
                caller_def_idx,
                *candidate,
                callable,
                shape,
            )
        })
        .map(|(candidate, _)| *candidate)
        .collect();
    let mut owner_matches = csharp_prefer_by_value_overload(def_idx, owner_matches);
    let named_class_converts = csharp_named_class_needs_conversion(
        def_idx, call, caller_def_idx, shape, &structured, &applicable,
    );
    if !named_class_converts
        && let Some(resolution) = csharp_resolve_extension_call(
            def_idx, call, caller_def_idx, shape, &structured, &applicable, &owner_matches,
            csharp_imports,
        )
    {
        return with_evidence(resolution);
    }
    // Unknown-receiver extensions above do not need a field binding. Never infer
    // an instance target from a conflicting declaration or possible local.
    if matches!(partial, Some(PartialReceiver::Uncertain)) {
        return with_evidence(CSharpCallResolution::Resolved(Vec::new()));
    }
    if (owner_matches.is_empty() || named_class_converts)
        && let Some(resolution) = csharp_resolve_converting_call(
            def_idx, call, caller_def_idx, shape, &structured, &applicable, policy,
        )
    {
        return with_evidence(resolution);
    }

    if owner_matches.is_empty() {
        let candidates: Vec<_> = applicable.iter()
            .map(|(candidate, _)| *candidate)
            .collect();
        return with_evidence(if candidates.is_empty() {
            CSharpCallResolution::Resolved(candidates)
        } else {
            CSharpCallResolution::Ambiguous(candidates)
        });
    }
    if shape.receiver == CSharpTypeEvidence::Unknown
        && (shape.receiver_form == CSharpReceiverForm::Name || shape.receiver_ends_with_name)
    {
        // A member can shadow a type. A different name can also be a using alias,
        // which the index does not bind. Neither justifies a confirmed edge.
        if !csharp_candidates_share_shape(def_idx, &owner_matches) {
            return with_evidence(CSharpCallResolution::Ambiguous(owner_matches));
        }
        let meaning = call.receiver_type.as_deref()
            .filter(|_| shape.receiver_form == CSharpReceiverForm::Name)
            .map(|name| csharp_name_meaning(def_idx, caller_def_idx, name));
        // The qualified parent omits generic arguments, so check each declaration.
        let mut supported = Vec::new();
        for &candidate in &owner_matches {
            let Some(method) = def_idx.csharp_semantics.callable_for_definition(candidate) else { continue };
            let matches = if csharp_definition_has_modifier(def_idx, candidate, "static") {
                meaning != Some(CSharpNameMeaning::MemberOfOtherType)
                    && static_owner_matches(candidate, method)
            } else if shape.receiver_ends_with_name {
                csharp_chain_supports_owner(def_idx, call, candidate, method)
            } else {
                meaning == Some(CSharpNameMeaning::MemberOfSameName)
                    && csharp_receiver_names_owner(def_idx, call, shape, candidate, method)
            };
            if matches {
                supported.push(candidate);
            }
        }
        if supported.is_empty() {
            return with_evidence(CSharpCallResolution::Ambiguous(owner_matches));
        }
        owner_matches = supported;
    }
    if owner_matches.len() == 1 {
        return with_evidence(CSharpCallResolution::Resolved(csharp_with_implementations(
            def_idx, shape, owner_matches[0], &applicable, policy,
        )));
    }
    if csharp_candidates_share_shape(def_idx, &owner_matches) {
        with_evidence(CSharpCallResolution::Resolved(owner_matches))
    } else {
        with_evidence(CSharpCallResolution::Ambiguous(owner_matches))
    }
}

/// The selected method and its overrides or implementations in derived types.
fn csharp_with_implementations(
    def_idx: &DefinitionIndex,
    shape: &CSharpCallSiteShape,
    selected: u32,
    applicable: &[(u32, &CSharpCallableRecord)],
    policy: ResolutionPolicy,
) -> Vec<u32> {
    let mut resolved = vec![selected];
    let interface = csharp_receiver_is_interface(def_idx, shape);
    let expand_related = !shape.base_receiver
        && (!interface || policy.expands_interface_implementations());
    if expand_related {
        for (candidate, callable) in applicable {
            if *candidate != selected
                && csharp_candidate_has_base_receiver(def_idx, *candidate, shape)
                && (interface || !csharp_definition_has_modifier(def_idx, *candidate, "new"))
                && csharp_callable_matches_candidate(def_idx, selected, callable)
            {
                resolved.push(*candidate);
            }
        }
    }
    resolved
}

/// Whether the caller can use the method and the method accepts the call when
/// arguments may convert.
fn csharp_converting_call_applies(
    def_idx: &DefinitionIndex,
    call: &CallSite,
    caller_def_idx: u32,
    candidate: u32,
    callable: &CSharpCallableRecord,
    shape: &CSharpCallSiteShape,
) -> bool {
    csharp_static_form_is_possible(def_idx, call, callable, shape)
        && csharp_arguments_apply(
            def_idx,
            &callable.parameters,
            callable.generic_arity,
            shape,
            CSharpArgumentTypes::MayConvert,
        )
        && csharp_may_be_accessible(def_idx, caller_def_idx, candidate, callable)
}

/// Whether the access modifiers of the method let the caller use it. Only a
/// proven lack of access gives `false`.
fn csharp_may_be_accessible(
    def_idx: &DefinitionIndex,
    caller_def_idx: u32,
    candidate: u32,
    callable: &CSharpCallableRecord,
) -> bool {
    let has_modifier = |modifier| csharp_definition_has_modifier(def_idx, candidate, modifier);
    let is_protected = has_modifier("protected");
    // The call reaches an override through the method it overrides.
    if has_modifier("public")
        || has_modifier("internal")
        || has_modifier("override")
        || callable.explicit_interface.is_some()
        || (!is_protected
            && !has_modifier("private")
            && csharp_is_interface_member(def_idx, candidate))
    {
        return true;
    }
    let Some(parent) = def_idx.csharp_semantics.strings.get(callable.qualified_parent) else {
        return true;
    };
    let parent_name = parent.rsplit('.').next().unwrap_or(parent);
    csharp_enclosing_types(def_idx, caller_def_idx).any(|(_, caller_type)| {
        caller_type.name == parent_name
            || (is_protected
                && CSharpReceiverTypes::new(def_idx, &caller_type.name, true).may_inherit(parent))
    })
}

/// `Log.Write("a")` where the class `Log` accepts the call only with an argument
/// conversion. A method of another class cannot be the target, even if its
/// parameter types match exactly.
fn csharp_named_class_needs_conversion(
    def_idx: &DefinitionIndex,
    call: &CallSite,
    caller_def_idx: u32,
    shape: &CSharpCallSiteShape,
    structured: &[(u32, &CSharpCallableRecord)],
    applicable: &[(u32, &CSharpCallableRecord)],
) -> bool {
    let is_named = |candidate: u32, callable: &CSharpCallableRecord| {
        callable.explicit_interface.is_none()
            && csharp_receiver_names_owner(def_idx, call, shape, candidate, callable)
    };
    let names_a_class = match shape.receiver_form {
        CSharpReceiverForm::Name => true,
        CSharpReceiverForm::NotAValue => !shape.base_receiver,
        _ => false,
    };
    names_a_class
        && shape.receiver == CSharpTypeEvidence::Unknown
        && !applicable.iter().any(|(candidate, callable)| is_named(*candidate, callable))
        && structured.iter().any(|(candidate, callable)| {
            is_named(*candidate, callable)
                && csharp_converting_call_applies(
                    def_idx, call, caller_def_idx, *candidate, callable, shape,
                )
        })
}

/// Resolve a call that no method of the receiver type accepts with the exact
/// argument types. Returns `None` when no method can be the target.
fn csharp_resolve_converting_call(
    def_idx: &DefinitionIndex,
    call: &CallSite,
    caller_def_idx: u32,
    shape: &CSharpCallSiteShape,
    structured: &[(u32, &CSharpCallableRecord)],
    applicable: &[(u32, &CSharpCallableRecord)],
    policy: ResolutionPolicy,
) -> Option<CSharpCallResolution> {
    let accepting: Vec<_> = structured.iter().copied()
        .filter(|(candidate, callable)| {
            csharp_converting_call_applies(
                def_idx, call, caller_def_idx, *candidate, callable, shape,
            )
        })
        .collect();
    if accepting.is_empty() {
        return None;
    }
    let strings = &def_idx.csharp_semantics.strings;
    let receiver_type = match shape.receiver {
        CSharpTypeEvidence::Exact(receiver) => Some(strings.get(receiver)?),
        CSharpTypeEvidence::Unknown => match shape.receiver_form {
            CSharpReceiverForm::Name => call.receiver_type.as_deref(),
            // `string.Target()` or `Generic<int>.Target()`.
            CSharpReceiverForm::NotAValue if !shape.base_receiver => call.receiver_type.as_deref(),
            _ => None,
        },
        _ => None,
    };
    let ambiguous = |mut candidates: Vec<u32>| {
        candidates.sort_unstable();
        candidates.dedup();
        (!candidates.is_empty()).then_some(CSharpCallResolution::Ambiguous(candidates))
    };
    let ids = |methods: &[(u32, &CSharpCallableRecord)]| -> Vec<u32> {
        methods.iter().map(|(candidate, _)| *candidate).collect()
    };
    let conversions_are_proven = |callable: &CSharpCallableRecord| {
        csharp_arguments_apply(
            def_idx,
            &callable.parameters,
            callable.generic_arity,
            shape,
            CSharpArgumentTypes::Proven,
        )
    };
    let Some(receiver_type) = receiver_type else {
        // The method name and an inexact argument match prove little. In
        // `App.Log.Write("a")` the name `Log` also points to the class.
        return match accepting[..] {
            [(candidate, callable)]
                if shape.receiver_ends_with_name
                    && conversions_are_proven(callable)
                    && csharp_receiver_names_declaring_type(def_idx, call, callable) =>
            {
                Some(CSharpCallResolution::Resolved(vec![candidate]))
            }
            _ => ambiguous(ids(&accepting)),
        };
    };
    // `Name.Target()` can be a call on a value as well as on a class.
    let name_meaning = (shape.receiver_form == CSharpReceiverForm::Name
        && shape.receiver == CSharpTypeEvidence::Unknown)
        .then(|| csharp_name_meaning(def_idx, caller_def_idx, receiver_type));
    let targets_of_unknown_value = || -> Vec<u32> {
        structured.iter()
            .filter(|(_, callable)| {
                csharp_extension_arguments_apply(
                    def_idx, callable, shape, CSharpArgumentTypes::MayConvert,
                )
            })
            .chain(applicable)
            .map(|(candidate, _)| *candidate)
            .collect()
    };
    if name_meaning == Some(CSharpNameMeaning::MemberOfOtherType) {
        return ambiguous([ids(&accepting), targets_of_unknown_value()].concat());
    }

    // Only a value of the interface type gives access to an explicit implementation.
    let (own, others): (Vec<_>, Vec<_>) = accepting.iter().copied()
        .filter(|(_, callable)| callable.explicit_interface.is_none())
        .partition(|(candidate, callable)| {
            if matches!(shape.receiver, CSharpTypeEvidence::Exact(_)) {
                csharp_receiver_matches(def_idx, call, caller_def_idx, *candidate, callable, shape)
            } else {
                csharp_receiver_names_owner(def_idx, call, shape, *candidate, callable)
            }
        });
    let own = csharp_prefer_by_value_overload(
        def_idx,
        own.into_iter().map(|(candidate, _)| candidate).collect(),
    );
    let mut inherited: Vec<_> = if call.call_kind == CallSiteKind::Constructor {
        Vec::new()
    } else {
        // `Cache<int>.Target()` records the receiver without type arguments.
        let arguments_are_missing = shape.self_receiver
            || shape.receiver_form == CSharpReceiverForm::NotAValue;
        let types = CSharpReceiverTypes::new(def_idx, receiver_type, arguments_are_missing);
        others.iter().copied()
            .filter(|(_, callable)| {
                strings.get(callable.qualified_parent)
                    .is_some_and(|parent| types.inheritance(parent) == CSharpInheritance::Yes)
            })
            .collect()
    };

    // A class does not expose the members of its interfaces.
    let is_class_member = |candidate| !csharp_is_interface_member(def_idx, candidate);
    if !csharp_receiver_is_interface(def_idx, shape)
        && (!own.is_empty() || inherited.iter().any(|(candidate, _)| is_class_member(*candidate)))
    {
        inherited.retain(|(candidate, _)| is_class_member(*candidate));
    }

    if name_meaning == Some(CSharpNameMeaning::NoKnownMember)
        && own.iter().any(|&candidate| !csharp_definition_has_modifier(def_idx, candidate, "static"))
    {
        // Only a value has instance methods, and its declaration is not indexed.
        return ambiguous([own, ids(&inherited), targets_of_unknown_value()].concat());
    }

    if let [selected] = own[..] {
        // An overridden method is not a different overload.
        inherited.retain(|(_, callable)| {
            !csharp_callable_matches_candidate(def_idx, selected, callable)
        });
        // C# prefers the receiver's own method over an inherited one, unless it is
        // an override.
        let wins = inherited.is_empty()
            || (!csharp_definition_has_modifier(def_idx, selected, "override")
                && def_idx.csharp_semantics.callable_for_definition(selected)
                    .is_some_and(conversions_are_proven));
        if wins {
            return Some(CSharpCallResolution::Resolved(csharp_with_implementations(
                def_idx, shape, selected, &accepting, policy,
            )));
        }
    } else if csharp_candidates_share_shape(def_idx, &own) && inherited.is_empty() {
        return Some(CSharpCallResolution::Resolved(own));
    }

    let mut candidates = own;
    if candidates.is_empty() {
        candidates.extend(ids(applicable));
        if inherited.is_empty()
            && shape.receiver_form == CSharpReceiverForm::Implicit
            && call.call_kind != CallSiteKind::Constructor
        {
            inherited = others;
            inherited.retain(|(candidate, callable)| {
                csharp_simple_name_may_reach(def_idx, receiver_type, *candidate, callable)
            });
        }
    }
    candidates.extend(ids(&inherited));
    ambiguous(candidates)
}

/// Whether `Target()` can lead to a method outside the calling type and its
/// bases: in an enclosing type or in a `using static` class.
fn csharp_simple_name_may_reach(
    def_idx: &DefinitionIndex,
    caller_type: &str,
    candidate: u32,
    callable: &CSharpCallableRecord,
) -> bool {
    csharp_definition_has_modifier(def_idx, candidate, "static")
        || def_idx.csharp_semantics.strings.get(callable.qualified_parent)
            .and_then(|parent| caller_type.strip_prefix(parent))
            .is_some_and(|nested| nested.starts_with('.'))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CSharpNameMeaning {
    MemberOfOtherType,
    /// `Log Log`: the member leads to the same methods as the class.
    MemberOfSameName,
    NoKnownMember,
}

fn csharp_named_members<'a>(
    def_idx: &'a DefinitionIndex,
    name: &'a str,
) -> impl Iterator<Item = (&'a str, Option<&'a str>)> {
    def_idx.name_index.get(&name.to_lowercase())
        .into_iter()
        .flatten()
        .filter_map(|&index| def_idx.definitions.get(index as usize))
        .filter(move |member| {
            member.name == name
                && matches!(member.kind, DefinitionKind::Property | DefinitionKind::Field)
        })
        .filter_map(move |member| {
            let ty = member.signature.as_deref().and_then(|signature| signature.strip_suffix(name))
                .map(|ty| ty.trim_end().trim_end_matches('?'));
            Some((member.parent.as_deref()?, ty))
        })
}

// Preserve a call such as Holder.Instance.Run() only when
// the indexed declarations of Instance agree with the method owner.
fn csharp_chain_supports_owner(
    def_idx: &DefinitionIndex,
    call: &CallSite,
    candidate: u32,
    method: &CSharpCallableRecord,
) -> bool {
    let Some(name) = call.receiver_type.as_deref() else { return false };
    let Some(parent) = def_idx.csharp_semantics.strings.get(method.qualified_parent) else { return false };
    let mut members = csharp_named_members(def_idx, name).peekable();
    if members.peek().is_none() {
        return false;
    }
    let generic = csharp_candidate_owner_is_generic(def_idx, candidate);
    members.all(|(_, ty)| ty.is_some_and(|ty| {
        let (owner, is_generic) = csharp_type_owner_name(ty);
        generic.is_none_or(|expected| expected == is_generic)
            && csharp_owner_name_matches(&owner, parent)
    }))
}

/// What `name` can mean in the calling type besides a class: a property, field or
/// primary constructor parameter that the type inherits, declares in another part,
/// or takes from an enclosing type.
fn csharp_name_meaning(
    def_idx: &DefinitionIndex,
    caller_def_idx: u32,
    name: &str,
) -> CSharpNameMeaning {
    let has_same_name = |member_type: &str| {
        csharp_owner_name_matches(name, member_type.trim_end().trim_end_matches('?'))
    };
    let members: Vec<(&str, bool)> = csharp_named_members(def_idx, name)
        .map(|(parent, ty)| (parent, ty.is_some_and(has_same_name)))
        .collect();

    let mut meaning = CSharpNameMeaning::NoKnownMember;
    for (_, caller_type) in csharp_enclosing_types(def_idx, caller_def_idx) {
        let types = CSharpReceiverTypes::new(def_idx, &caller_type.name, true);
        let declared = members.iter()
            .filter(|(parent, _)| {
                *parent == caller_type.name
                    || types.inheritance(parent) == CSharpInheritance::Yes
            })
            .map(|(_, has_same_name)| *has_same_name);
        let parameters = types.declarations()
            .filter(|declaration| {
                // Only a record turns the parameters into inherited properties.
                declaration.name == caller_type.name || declaration.kind == DefinitionKind::Record
            })
            .filter_map(|declaration| {
                super::csharp_receiver_types::primary_parameter_type(declaration, name)
            })
            .map(|parameter_type| has_same_name(&parameter_type));
        for has_same_name in declared.chain(parameters) {
            if !has_same_name {
                return CSharpNameMeaning::MemberOfOtherType;
            }
            meaning = CSharpNameMeaning::MemberOfSameName;
        }
    }
    meaning
}

fn csharp_definition_has_modifier(def_idx: &DefinitionIndex, candidate: u32, modifier: &str) -> bool {
    def_idx.definitions.get(candidate as usize)
        .is_some_and(|definition| definition.modifiers.iter().any(|value| value == modifier))
}

fn csharp_is_interface_member(def_idx: &DefinitionIndex, candidate: u32) -> bool {
    csharp_candidate_owner(def_idx, candidate)
        .and_then(|owner| def_idx.definitions.get(owner as usize))
        .is_some_and(|owner| owner.kind == DefinitionKind::Interface)
}

/// Whether the text before the method name is the short name of the class that
/// declares the candidate, as in `Extensions.Target(text)`.
fn csharp_receiver_names_declaring_type(
    def_idx: &DefinitionIndex,
    call: &CallSite,
    callable: &CSharpCallableRecord,
) -> bool {
    call.receiver_type.as_deref().is_some_and(|receiver| {
        let receiver = receiver.split('<').next().unwrap_or(receiver).trim_end().trim_start_matches('@');
        def_idx.csharp_semantics.strings.get(callable.qualified_parent)
            .is_some_and(|parent| parent.rsplit('.').next() == Some(receiver))
    })
}

/// Same, but `Result.Target()` does not name `Result<T>`, and `Result<int>.Target()`
/// does not name `Result`.
fn csharp_receiver_names_owner(
    def_idx: &DefinitionIndex,
    call: &CallSite,
    shape: &CSharpCallSiteShape,
    candidate: u32,
    callable: &CSharpCallableRecord,
) -> bool {
    let is_generic = shape.receiver_form == CSharpReceiverForm::NotAValue
        || call.receiver_type.as_deref().is_some_and(|name| name.contains('<'));
    csharp_receiver_names_declaring_type(def_idx, call, callable)
        && csharp_candidate_owner_is_generic(def_idx, candidate)
            .is_none_or(|owner_is_generic| owner_is_generic == is_generic)
}

/// An extension method takes all its parameters as arguments only when the call
/// names its class or nothing at all.
fn csharp_static_form_is_possible(
    def_idx: &DefinitionIndex,
    call: &CallSite,
    callable: &CSharpCallableRecord,
    shape: &CSharpCallSiteShape,
) -> bool {
    if callable.extension.is_none() {
        return true;
    }
    match shape.receiver_form {
        CSharpReceiverForm::Implicit | CSharpReceiverForm::Name => true,
        CSharpReceiverForm::Value => shape.receiver == CSharpTypeEvidence::Unknown
            && csharp_receiver_names_declaring_type(def_idx, call, callable),
        CSharpReceiverForm::NotAValue => false,
    }
}

#[derive(Default)]
struct CSharpDownImports {
    projects: HashMap<PathBuf, Option<PathBuf>>,
    globals: Option<HashMap<PathBuf, Vec<CSharpUsing>>>,
    namespaces: Option<HashSet<String>>,
}

#[derive(Default)]
struct CSharpImportRank {
    namespaces: HashSet<String>,
    static_types: HashSet<String>,
}

impl CSharpImportRank {
    fn enclosing(namespace: &str) -> Self {
        Self { namespaces: HashSet::from([namespace.to_string()]), static_types: HashSet::new() }
    }

    fn add(&mut self, using: &CSharpUsing, target: String) {
        if using.is_static {
            self.static_types.insert(target);
        } else {
            self.namespaces.insert(target);
        }
    }

    fn contains(&self, namespace: &str, owner: &str) -> bool {
        self.namespaces.contains(namespace) || self.static_types.contains(owner)
    }
}

impl CSharpDownImports {
    fn project(&mut self, root: &Path, directory: &Path) -> Option<PathBuf> {
        if !directory.starts_with(root) {
            return None;
        }
        if let Some(project) = self.projects.get(directory) {
            return project.clone();
        }
        let project = (|| {
            let entries = match std::fs::read_dir(directory) {
                Ok(entries) => entries,
                Err(error) => {
                    tracing::debug!(path = %directory.display(), %error, "Cannot infer C# project for global usings");
                    return None;
                }
            };
            let mut project = None;
            for entry in entries {
                let path = match entry {
                    Ok(entry) => entry.path(),
                    Err(error) => {
                        tracing::debug!(path = %directory.display(), %error, "Cannot infer C# project for global usings");
                        return None;
                    }
                };
                if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("csproj"))
                    && project.replace(path).is_some()
                {
                    return None;
                }
            }
            match project {
                Some(project) => Some(project),
                None if directory == root => Some(root.to_path_buf()),
                None => self.project(root, directory.parent()?),
            }
        })();
        self.projects.insert(directory.to_path_buf(), project.clone());
        project
    }

    fn file_project(&mut self, index: &DefinitionIndex, file_id: u32) -> Option<PathBuf> {
        let directory = Path::new(index.files.get(file_id as usize)?).parent()?;
        self.project(Path::new(&index.root), directory)
    }

    fn globals(&mut self, index: &DefinitionIndex, file_id: u32) -> &[CSharpUsing] {
        if self.globals.is_none() {
            let mut by_project: HashMap<_, Vec<_>> = HashMap::new();
            for (&file_id, facts) in &index.csharp_semantics.imports_by_file {
                if !facts.globals.is_empty()
                    && let Some(project) = self.file_project(index, file_id)
                {
                    by_project.entry(project).or_default().extend(facts.globals.iter().cloned());
                }
            }
            self.globals = Some(by_project);
        }
        let Some(globals) = &self.globals else { return &[] };
        if globals.is_empty() {
            return &[];
        }
        self.file_project(index, file_id).and_then(|project| self.globals.as_ref()?.get(&project))
            .map_or(&[], Vec::as_slice)
    }

    fn ranks(
        &mut self,
        index: &DefinitionIndex,
        caller: u32,
        position: u32,
    ) -> Option<Vec<CSharpImportRank>> {
        let file_id = index.definitions.get(caller as usize)?.file_id;
        let facts = index.csharp_semantics.imports_by_file.get(&file_id)?;
        let namespaces = self.namespaces.get_or_insert_with(|| {
            let mut names = HashSet::new();
            for facts in index.csharp_semantics.imports_by_file.values() {
                for scope in &facts.scopes {
                    let mut namespace = scope.namespace.as_str();
                    while !namespace.is_empty() && names.insert(namespace.to_string()) {
                        namespace = namespace.rsplit_once('.').map_or("", |(parent, _)| parent);
                    }
                }
            }
            names
        });
        let mut scopes = facts.scopes.iter().rev()
            .filter(|scope| scope.start <= position && position < scope.end)
            .peekable();
        let mut ranks = Vec::new();
        while let Some(scope) = scopes.next() {
            ranks.push(CSharpImportRank::enclosing(&scope.namespace));
            let mut imports = CSharpImportRank::default();
            for using in &scope.usings {
                if using.is_static && !using.absolute && !scope.namespace.is_empty() {
                    // A relative type can shadow the root type; namespace facts alone cannot bind it.
                    return None;
                }
                let mut enclosing = scope.namespace.as_str();
                let mut target = using.target.clone();
                while !using.absolute && !enclosing.is_empty() {
                    let relative = format!("{enclosing}.{}", using.target);
                    if !using.is_static && namespaces.contains(&relative) {
                        target = relative;
                        break;
                    }
                    enclosing = enclosing.rsplit_once('.').map_or("", |(parent, _)| parent);
                }
                imports.add(using, target);
            }
            ranks.push(imports);
            if let Some(outer) = scopes.peek() {
                let mut name = scope.namespace.as_str();
                while let Some((parent, _)) = name.rsplit_once('.') {
                    if parent == outer.namespace {
                        break;
                    }
                    ranks.push(CSharpImportRank::enclosing(parent));
                    name = parent;
                }
            }
        }
        if let Some(root_usings) = ranks.last_mut() {
            for using in self.globals(index, file_id) {
                root_usings.add(using, using.target.clone());
            }
        }
        Some(ranks)
    }
}

/// Resolve `value.Target()` to an extension method. Returns `None` when the call
/// cannot be one, or when an instance method takes precedence.
#[allow(clippy::too_many_arguments)]
fn csharp_resolve_extension_call(
    def_idx: &DefinitionIndex,
    call: &CallSite,
    caller_def_idx: u32,
    shape: &CSharpCallSiteShape,
    structured: &[(u32, &CSharpCallableRecord)],
    applicable: &[(u32, &CSharpCallableRecord)],
    owner_matches: &[u32],
    imports: Option<&mut CSharpDownImports>,
) -> Option<CSharpCallResolution> {
    if !matches!(shape.receiver_form, CSharpReceiverForm::Value | CSharpReceiverForm::Name)
        || (shape.receiver_form == CSharpReceiverForm::Name && !owner_matches.is_empty())
    {
        return None;
    }
    let scoped;
    let structured = if let Some(imports) = imports
        && let Some(candidates) = csharp_scoped_extensions(def_idx, caller_def_idx, shape, structured, imports)
    {
        scoped = candidates;
        &scoped
    } else {
        structured
    };
    [CSharpArgumentTypes::Equal, CSharpArgumentTypes::MayConvert].into_iter()
        .find_map(|argument_types| {
            csharp_resolve_extension_call_with(
                def_idx, call, caller_def_idx, shape, structured, applicable, owner_matches,
                argument_types,
            )
        })
}

fn csharp_scoped_extensions<'a>(
    index: &DefinitionIndex,
    caller: u32,
    shape: &CSharpCallSiteShape,
    methods: &[(u32, &'a CSharpCallableRecord)],
    imports: &mut CSharpDownImports,
) -> Option<Vec<(u32, &'a CSharpCallableRecord)>> {
    let CSharpTypeEvidence::Exact(receiver) = shape.receiver else { return None };
    let receiver = index.csharp_semantics.strings.get(receiver)?;
    let types = CSharpReceiverTypes::new(index, receiver, shape.self_receiver);
    let caller_file = index.definitions.get(caller as usize)?.file_id;
    let strings = &index.csharp_semantics.strings;
    let caller_owner = index.csharp_semantics.callable_for_definition(caller)
        .and_then(|method| strings.get(method.qualified_parent));
    let mut ranked = None;
    let mut scoped = Vec::new();
    for (id, method) in methods.iter().copied() {
        let Some(extension) = method.extension else { continue };
        if !csharp_extension_arguments_apply(index, method, shape, CSharpArgumentTypes::MayConvert) {
            continue;
        }
        let fit = types.fit(strings.get(method.parameters.first()?.ty)?, extension);
        if fit == CSharpExtensionFit::No {
            continue;
        }
        if ranked.is_none() {
            ranked = Some(imports.ranks(index, caller, shape.source_start)?);
            scoped.resize_with(ranked.as_ref()?.len(), Vec::new);
        }
        let raw_owner = strings.get(method.qualified_parent)?;
        let unescaped;
        let owner = if raw_owner.contains('@') {
            unescaped = raw_owner.replace('@', "");
            &unescaped
        } else {
            raw_owner
        };
        let (namespace, type_name) = owner.rsplit_once('.').unwrap_or(("", owner));
        let Some(rank) = ranked.as_ref()?.iter().position(|rank| rank.contains(namespace, owner)) else {
            continue;
        };
        let definition = index.definitions.get(id as usize)?;
        let has_modifier = |modifier| csharp_definition_has_modifier(index, id, modifier);
        let method_public = has_modifier("public");
        let method_internal = has_modifier("internal");
        let private = has_modifier("private")
            || !(method_public || method_internal || has_modifier("protected"));
        if private && !caller_owner.is_some_and(|caller_owner| {
            caller_owner == raw_owner || caller_owner.strip_prefix(raw_owner)
                .is_some_and(|nested| nested.starts_with('.'))
        }) {
            continue;
        }
        let owner_type = csharp_enclosing_types(index, id)
            .find(|(_, ty)| ty.name.trim_start_matches('@') == type_name)
            .map(|(_, ty)| ty);
        if definition.file_id != caller_file
            && owner_type.is_some_and(|ty| ty.modifiers.iter().any(|modifier| modifier == "file"))
        {
            continue;
        }
        let public = method_public
            && owner_type.is_some_and(|ty| ty.modifiers.iter().any(|modifier| modifier == "public"));
        // Project inference does not know friend assemblies; a different or unknown project
        // cannot prove accessibility, but the candidate still prevents narrowing past its scope.
        let accessible = public || definition.file_id == caller_file
            || imports.file_project(index, caller_file).is_some_and(|project| {
                imports.file_project(index, definition.file_id) == Some(project)
            });
        let applies = fit != CSharpExtensionFit::Unproven
            && csharp_extension_arguments_apply(index, method, shape, CSharpArgumentTypes::Proven);
        scoped[rank].push((id, method, accessible, applies));
    }
    for candidates in scoped {
        if candidates.is_empty() {
            continue;
        }
        if candidates.iter().any(|&(_, _, accessible, _)| !accessible)
            || !candidates.iter().any(|&(_, _, _, applies)| applies)
        {
            break;
        }
        let mut visible: Vec<_> = methods.iter().copied()
            .filter(|(_, method)| method.extension.is_none()).collect();
        visible.extend(candidates.into_iter().map(|(id, method, _, _)| (id, method)));
        return Some(visible);
    }
    None
}

fn csharp_extension_arguments_apply(
    def_idx: &DefinitionIndex,
    callable: &CSharpCallableRecord,
    shape: &CSharpCallSiteShape,
    argument_types: CSharpArgumentTypes,
) -> bool {
    callable.extension.is_some()
        && callable.parameters.get(1..).is_some_and(|parameters| {
            csharp_arguments_apply(
                def_idx, parameters, callable.generic_arity, shape, argument_types,
            )
        })
}

#[allow(clippy::too_many_arguments)]
fn csharp_resolve_extension_call_with(
    def_idx: &DefinitionIndex,
    call: &CallSite,
    caller_def_idx: u32,
    shape: &CSharpCallSiteShape,
    structured: &[(u32, &CSharpCallableRecord)],
    applicable: &[(u32, &CSharpCallableRecord)],
    owner_matches: &[u32],
    argument_types: CSharpArgumentTypes,
) -> Option<CSharpCallResolution> {
    let mut extensions: Vec<_> = structured.iter().copied()
        .filter(|(_, callable)| {
            csharp_extension_arguments_apply(def_idx, callable, shape, argument_types)
        })
        .collect();
    if extensions.is_empty() {
        return None;
    }
    if argument_types == CSharpArgumentTypes::Equal {
        csharp_keep_converting_overloads(
            def_idx, shape, structured, &mut extensions, true,
            |candidate, callable| {
                csharp_extension_arguments_apply(def_idx, callable, shape, CSharpArgumentTypes::MayConvert)
                    && csharp_may_be_accessible(def_idx, caller_def_idx, candidate, callable)
            },
        );
    }

    let mut proven = shape.receiver_form == CSharpReceiverForm::Value;
    let mut candidates: Vec<u32>;
    // Methods that apply only when an argument converts.
    let converting = || structured.iter().copied().filter(|(_, callable)| {
        argument_types == CSharpArgumentTypes::Equal
            && !csharp_extension_arguments_apply(def_idx, callable, shape, CSharpArgumentTypes::Equal)
            && csharp_extension_arguments_apply(def_idx, callable, shape, CSharpArgumentTypes::MayConvert)
    });
    match shape.receiver {
        CSharpTypeEvidence::Exact(receiver) => {
            if !owner_matches.is_empty() {
                return None;
            }
            let receiver = def_idx.csharp_semantics.strings.get(receiver)?;
            let types = CSharpReceiverTypes::new(def_idx, receiver, shape.self_receiver);
            let fits: Vec<_> = extensions.into_iter()
                .filter_map(|(candidate, callable)| {
                    let target = def_idx.csharp_semantics.strings.get(callable.parameters[0].ty)?;
                    let fit = types.fit(target, callable.extension?);
                    (fit != CSharpExtensionFit::No).then_some((candidate, callable, fit))
                })
                .collect();
            if fits.is_empty() {
                return None;
            }
            let inheritance = |callable: &CSharpCallableRecord| {
                def_idx.csharp_semantics.strings.get(callable.qualified_parent)
                    .map_or(CSharpInheritance::No, |parent| types.inheritance(parent))
            };
            if applicable.iter()
                .any(|(_, callable)| inheritance(callable) == CSharpInheritance::Yes)
            {
                return None;
            }
            // An instance method that would accept a converted argument also wins,
            // but argument conversions are not resolved here.
            let instance_methods = structured.iter()
                .filter(|(candidate, callable)| {
                    callable.extension.is_none() && match inheritance(callable) {
                        CSharpInheritance::Yes => true,
                        CSharpInheritance::Unknown => csharp_candidate_applies(def_idx, callable, shape),
                        CSharpInheritance::No => csharp_receiver_matches(
                            def_idx, call, caller_def_idx, *candidate, callable, shape,
                        ),
                    } && csharp_arguments_apply(
                        def_idx,
                        &callable.parameters,
                        callable.generic_arity,
                        shape,
                        CSharpArgumentTypes::MayConvert,
                    )
                })
                .map(|(candidate, _)| *candidate);
            let closest = csharp_closest_extensions(&fits);
            let farthest = closest.iter().map(|(_, fit)| *fit).max()?;
            proven = farthest != CSharpExtensionFit::Unproven;
            candidates = csharp_prefer_by_value_overload(
                def_idx,
                closest.into_iter().map(|(candidate, _)| candidate).collect(),
            );
            candidates.extend(instance_methods);
            // An exact argument type does not outweigh a closer `this` parameter.
            if farthest != CSharpExtensionFit::SameType {
                let this_types: HashSet<_> = fits.iter()
                    .map(|(_, callable, _)| callable.parameters[0].ty)
                    .collect();
                candidates.extend(converting()
                    .filter(|(_, callable)| {
                        let this_type = callable.parameters[0].ty;
                        !this_types.contains(&this_type)
                            && def_idx.csharp_semantics.strings.get(this_type)
                                .zip(callable.extension)
                                .map(|(target, extension)| types.fit(target, extension))
                                .is_some_and(|fit| {
                                    fit <= farthest || fit == CSharpExtensionFit::Unproven
                                })
                    })
                    .map(|(candidate, _)| candidate));
            }
        }
        CSharpTypeEvidence::Unknown => {
            if applicable.iter().any(|(_, callable)| {
                csharp_receiver_names_declaring_type(def_idx, call, callable)
            }) {
                return None;
            }
            if argument_types != CSharpArgumentTypes::Equal && !applicable.is_empty() {
                return None;
            }
            let this_types: HashSet<_> = extensions.iter()
                .map(|(_, callable)| callable.parameters[0].ty)
                .collect();
            candidates = csharp_prefer_by_value_overload(
                def_idx,
                extensions.into_iter().map(|(candidate, _)| candidate).collect(),
            );
            candidates.extend(owner_matches);
            candidates.extend(converting()
                .filter(|(_, callable)| !this_types.contains(&callable.parameters[0].ty))
                .map(|(candidate, _)| candidate));
            candidates.extend(structured.iter()
                .filter(|(_, callable)| {
                    callable.extension.is_none() && csharp_arguments_apply(
                        def_idx,
                        &callable.parameters,
                        callable.generic_arity,
                        shape,
                        CSharpArgumentTypes::MayConvert,
                    )
                })
                .map(|(candidate, _)| *candidate));
        }
        CSharpTypeEvidence::Dynamic | CSharpTypeEvidence::NullLiteral => return None,
    }
    candidates.sort_unstable();
    candidates.dedup();
    if argument_types != CSharpArgumentTypes::Equal {
        proven &= structured.iter()
            .filter(|(candidate, _)| candidates.binary_search(candidate).is_ok())
            .all(|(_, callable)| {
                csharp_extension_arguments_apply(
                    def_idx, callable, shape, CSharpArgumentTypes::Proven,
                )
            });
    }
    Some(if proven
        && (candidates.len() == 1 || csharp_candidates_share_shape(def_idx, &candidates))
    {
        CSharpCallResolution::Resolved(candidates)
    } else {
        CSharpCallResolution::Ambiguous(candidates)
    })
}

/// Of extension methods that differ only in the `this` parameter, keep those
/// whose `this` parameter is closest to the receiver type.
fn csharp_closest_extensions(
    fits: &[(u32, &CSharpCallableRecord, CSharpExtensionFit)],
) -> Vec<(u32, CSharpExtensionFit)> {
    let other_parameters = |callable: &CSharpCallableRecord| -> Vec<_> {
        callable.parameters[1..].iter()
            .map(|parameter| (parameter.ty, parameter.is_params))
            .collect()
    };
    let mut best: HashMap<Vec<(CSharpStringId, bool)>, CSharpExtensionFit> = HashMap::new();
    for (_, callable, fit) in fits {
        best.entry(other_parameters(callable))
            .and_modify(|best| *best = (*best).min(*fit))
            .or_insert(*fit);
    }
    fits.iter()
        .filter(|(_, callable, fit)| {
            best.get(&other_parameters(callable)).is_none_or(|best| !best.is_closer_than(*fit))
        })
        .map(|(candidate, _, fit)| (*candidate, *fit))
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CSharpArgumentTypes {
    /// Known argument types must equal the parameter types.
    Equal,
    /// The argument types equal the parameter types or certainly convert to them.
    Proven,
    /// Only argument types that cannot convert to the parameter type are rejected.
    MayConvert,
}

/// Whether the index proves that C# converts the argument implicitly.
fn csharp_argument_converts(def_idx: &DefinitionIndex, argument: &str, parameter: &str) -> bool {
    let is_predefined = super::csharp_receiver_types::is_predefined_type;
    argument == parameter
        || matches!(parameter, "System.Object" | "dynamic")
        || super::csharp_receiver_types::is_implicit_numeric_conversion(argument, parameter)
        || (!(is_predefined(argument) && is_predefined(parameter))
            && matches!(
                CSharpReceiverTypes::new(def_idx, argument, false)
                    .fit(parameter, crate::definitions::CSharpExtensionParameter::Type),
                CSharpExtensionFit::SameType | CSharpExtensionFit::BaseType
            ))
}

fn csharp_argument_may_convert(argument: &str, parameter: &str) -> bool {
    if parameter.ends_with("[]") && super::csharp_receiver_types::is_predefined_type(argument) {
        return false;
    }
    argument == parameter
        || parameter == "System.Object"
        || !super::csharp_receiver_types::is_predefined_type(argument)
        || !super::csharp_receiver_types::is_predefined_type(parameter)
        || super::csharp_receiver_types::is_implicit_numeric_conversion(argument, parameter)
        || super::csharp_receiver_types::is_constant_numeric_conversion(argument, parameter)
}

// An exact match on the known arguments wins only if it also accepts the
// same unknown arguments. Otherwise a conversion may be the only viable call.
fn csharp_keep_converting_overloads<'a>(
    def_idx: &DefinitionIndex,
    shape: &CSharpCallSiteShape,
    structured: &[(u32, &'a CSharpCallableRecord)],
    applicable: &mut Vec<(u32, &'a CSharpCallableRecord)>,
    extension: bool,
    accepts: impl Fn(u32, &CSharpCallableRecord) -> bool,
) {
    if applicable.is_empty() || applicable.len() == structured.len()
        || !shape.arguments.iter().any(|arg| arg.ty == CSharpTypeEvidence::Unknown)
        || !shape.arguments.iter().any(|arg| matches!(arg.ty, CSharpTypeEvidence::Exact(_)))
    {
        return;
    }
    let owner = |id, method: &CSharpCallableRecord| {
        if extension {
            (method.parameters[0].ty, None, None)
        } else {
            (method.qualified_parent, method.explicit_interface, csharp_candidate_owner_is_generic(def_idx, id))
        }
    };
    let unknown_bindings = |method: &CSharpCallableRecord| {
        let parameters = &method.parameters[usize::from(extension)..];
        shape.arguments.iter().enumerate()
            .filter(|(_, arg)| arg.ty == CSharpTypeEvidence::Unknown)
            .map(|(index, arg)| {
                if let Some(name) = arg.name {
                    parameters.iter().find(|p| csharp_same_identifier(def_idx, p.name, name))
                } else {
                    parameters.get(index).or_else(|| parameters.last().filter(|p| p.is_params))
                }.map(|p| (p.ty, p.is_params))
            })
            .collect::<Vec<_>>()
    };
    let mut exact = HashMap::new();
    for &(id, method) in applicable.iter() {
        exact.entry(owner(id, method)).or_insert_with(HashSet::new).insert(unknown_bindings(method));
    }
    applicable.extend(structured.iter().copied().filter(|&(id, method)| {
        accepts(id, method)
            && exact.get(&owner(id, method)).is_some_and(|bindings| {
                !bindings.contains(&unknown_bindings(method))
            })
    }));
}

fn csharp_candidate_applies(
    def_idx: &DefinitionIndex,
    callable: &CSharpCallableRecord,
    shape: &CSharpCallSiteShape,
) -> bool {
    csharp_arguments_apply(
        def_idx,
        &callable.parameters,
        callable.generic_arity,
        shape,
        CSharpArgumentTypes::Equal,
    )
}

fn csharp_arguments_apply(
    def_idx: &DefinitionIndex,
    parameters: &[CSharpParameterShape],
    candidate_generic_arity: u16,
    shape: &CSharpCallSiteShape,
    argument_types: CSharpArgumentTypes,
) -> bool {
    if let Some(generic_arity) = shape.method_generic_arity
        && generic_arity != candidate_generic_arity
    {
        return false;
    }

    let has_params = parameters.last().is_some_and(|parameter| parameter.is_params);
    if (!has_params && shape.arguments.len() > parameters.len())
        || (parameters.is_empty() && !shape.arguments.is_empty())
    {
        return false;
    }

    let mut bound = vec![false; parameters.len()];
    let mut next_position = 0usize;
    let mut params_expanded = false;
    for argument in &shape.arguments {
        let parameter_index = if let Some(argument_name) = argument.name {
            let Some(index) = parameters.iter()
                .position(|parameter| csharp_same_identifier(def_idx, parameter.name, argument_name))
            else {
                return false;
            };
            index
        } else {
            while next_position < bound.len() && bound[next_position] {
                next_position += 1;
            }
            if next_position < bound.len() {
                let index = next_position;
                next_position += 1;
                index
            } else if has_params {
                parameters.len() - 1
            } else {
                return false;
            }
        };
        let parameter = &parameters[parameter_index];
        let repeated_params = parameter.is_params
            && bound[parameter_index]
            && argument.name.is_none();
        if bound[parameter_index] && !repeated_params {
            return false;
        }
        if repeated_params && !params_expanded {
            return false;
        }
        bound[parameter_index] = true;
        if !csharp_argument_modifier_applies(argument.ref_kind, parameter.ref_kind) {
            return false;
        }
        if let CSharpTypeEvidence::Exact(argument_type) = argument.ty {
            let Some(argument_type) = def_idx.csharp_semantics.strings.get(argument_type) else {
                return false;
            };
            let Some(parameter_type) = def_idx.csharp_semantics.strings.get(parameter.ty) else {
                return false;
            };
            if argument_types != CSharpArgumentTypes::Equal {
                // A `ref`, `out` or `in` argument is a variable and does not convert.
                let is_variable = argument.ref_kind != CSharpRefKind::None;
                let accepts = |ty: &str| match argument_types {
                    CSharpArgumentTypes::MayConvert if is_variable => {
                        argument_type == ty
                            || !super::csharp_receiver_types::is_predefined_type(argument_type)
                            || !super::csharp_receiver_types::is_predefined_type(ty)
                    }
                    CSharpArgumentTypes::MayConvert => csharp_argument_may_convert(argument_type, ty),
                    _ if is_variable => {
                        super::csharp_receiver_types::same_type_name(argument_type, ty)
                    }
                    _ => csharp_argument_converts(def_idx, argument_type, ty),
                };
                let element_type = parameter_type.strip_suffix("[]")
                    .filter(|_| parameter.is_params);
                let must_expand = element_type.is_some() && shape.arguments.len() > parameters.len();
                if (must_expand || !accepts(parameter_type)) && !element_type.is_some_and(accepts) {
                    return false;
                }
                params_expanded |= parameter.is_params;
            } else if parameter.is_params {
                if !repeated_params && argument_type == parameter_type {
                    params_expanded = false;
                } else if parameter_type.strip_suffix("[]") == Some(argument_type) {
                    params_expanded = true;
                } else {
                    return false;
                }
            } else if argument_type != parameter_type {
                return false;
            }
        } else if parameter.is_params && shape.arguments.len() > parameters.len() {
            params_expanded = true;
        }
    }
    parameters.iter().zip(bound).all(|(parameter, is_bound)| {
        is_bound || parameter.optional || parameter.is_params
    })
}

/// `@name` and `name` are the same C# identifier.
fn csharp_same_identifier(
    def_idx: &DefinitionIndex,
    left: CSharpStringId,
    right: CSharpStringId,
) -> bool {
    let identity = |id| {
        def_idx.csharp_semantics.strings.get(id)
            .map(|name| name.strip_prefix('@').unwrap_or(name))
    };
    left == right || identity(left).is_some_and(|left| identity(right) == Some(left))
}

/// Call-site modifiers the C# compiler accepts for a parameter, including the
/// combinations it accepts with a warning.
fn csharp_argument_modifier_applies(argument: CSharpRefKind, parameter: CSharpRefKind) -> bool {
    match parameter {
        CSharpRefKind::In | CSharpRefKind::RefReadonly => matches!(
            argument,
            CSharpRefKind::None | CSharpRefKind::In | CSharpRefKind::Ref
        ),
        CSharpRefKind::None | CSharpRefKind::Ref | CSharpRefKind::Out => argument == parameter,
    }
}

/// C# prefers a by-value overload over an otherwise identical `in` or
/// `ref readonly` overload when the argument has no modifier. Both can only
/// apply to the same call in that case, so the other overload is never chosen.
fn csharp_prefer_by_value_overload(def_idx: &DefinitionIndex, candidates: Vec<u32>) -> Vec<u32> {
    let callable = |candidate| def_idx.csharp_semantics.callable_for_definition(candidate);
    let accepts_unmodified_by_ref = |candidate: &u32| {
        callable(*candidate).is_some_and(|callable| {
            callable.parameters.iter().any(|parameter| {
                matches!(parameter.ref_kind, CSharpRefKind::In | CSharpRefKind::RefReadonly)
            })
        })
    };
    if candidates.len() < 2 || !candidates.iter().any(accepts_unmodified_by_ref) {
        return candidates;
    }
    let mut by_parent: HashMap<CSharpStringId, Vec<u32>> = HashMap::new();
    for &candidate in &candidates {
        if let Some(callable) = callable(candidate) {
            by_parent.entry(callable.qualified_parent).or_default().push(candidate);
        }
    }
    candidates.into_iter()
        .filter(|candidate| {
            !accepts_unmodified_by_ref(candidate)
                || callable(*candidate)
                    .and_then(|callable| by_parent.get(&callable.qualified_parent))
                    .is_none_or(|siblings| {
                        !siblings.iter()
                            .any(|&other| csharp_by_value_overload_of(def_idx, other, *candidate))
                    })
        })
        .collect()
}

fn csharp_by_value_overload_of(def_idx: &DefinitionIndex, by_value: u32, by_ref: u32) -> bool {
    let callable = |candidate| def_idx.csharp_semantics.callable_for_definition(candidate);
    let (Some(left), Some(right)) = (callable(by_value), callable(by_ref)) else {
        return false;
    };
    left.explicit_interface == right.explicit_interface
        && left.generic_arity == right.generic_arity
        && left.parameters.len() == right.parameters.len()
        && left.parameters.iter().zip(&right.parameters).all(|(left, right)| {
            left.ty == right.ty
                && left.is_params == right.is_params
                && (left.ref_kind == right.ref_kind || left.ref_kind == CSharpRefKind::None)
        })
        && !csharp_callable_member_shapes_match(left, right)
        && csharp_same_declaring_type(def_idx, by_value, by_ref)
}

/// Whether two members with the same qualified parent name belong to one type.
/// Parts of a generic partial type are not matched: `Foo<T>` and `Foo<T, U>`
/// share a name.
fn csharp_same_declaring_type(def_idx: &DefinitionIndex, left: u32, right: u32) -> bool {
    let (Some(left), Some(right)) = (
        csharp_candidate_owner(def_idx, left),
        csharp_candidate_owner(def_idx, right),
    ) else {
        return false;
    };
    let is_plain_partial = |owner: u32| {
        def_idx.definitions.get(owner as usize).is_some_and(|definition| {
            definition.modifiers.iter().any(|modifier| modifier == "partial")
                && !csharp_type_definition_is_generic(definition)
        })
    };
    left == right || (is_plain_partial(left) && is_plain_partial(right))
}

/// Type declarations that contain the member.
fn csharp_enclosing_types(
    def_idx: &DefinitionIndex,
    member: u32,
) -> impl Iterator<Item = (u32, &DefinitionEntry)> {
    def_idx.definitions.get(member as usize)
        .and_then(|member| Some((member, def_idx.file_index.get(&member.file_id)?)))
        .into_iter()
        .flat_map(|(member, file_definitions)| {
            file_definitions.iter()
                .filter_map(|&index| Some((index, def_idx.definitions.get(index as usize)?)))
                .filter(|(_, definition)| {
                    matches!(
                        definition.kind,
                        DefinitionKind::Class
                            | DefinitionKind::Struct
                            | DefinitionKind::Record
                            | DefinitionKind::Interface
                    ) && definition.line_start <= member.line_start
                        && definition.line_end >= member.line_end
                })
        })
}

/// Index of the innermost type declaration that contains the candidate.
fn csharp_candidate_owner(def_idx: &DefinitionIndex, candidate: u32) -> Option<u32> {
    csharp_enclosing_types(def_idx, candidate)
        .min_by_key(|(_, definition)| definition.line_end.saturating_sub(definition.line_start))
        .map(|(index, _)| index)
}

fn csharp_candidate_owner_is_generic(
    def_idx: &DefinitionIndex,
    candidate: u32,
) -> Option<bool> {
    csharp_candidate_owner(def_idx, candidate)
        .and_then(|owner| def_idx.definitions.get(owner as usize))
        .filter(|definition| definition.signature.is_some())
        .map(csharp_type_definition_is_generic)
}

fn csharp_owner_name_matches(receiver: &str, parent: &str) -> bool {
    receiver == parent
        || parent
            .strip_suffix(receiver)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn csharp_receiver_matches(
    def_idx: &DefinitionIndex,
    call: &CallSite,
    caller_def_idx: u32,
    candidate: u32,
    callable: &CSharpCallableRecord,
    shape: &CSharpCallSiteShape,
) -> bool {
    let CSharpTypeEvidence::Exact(receiver) = shape.receiver else {
        return true;
    };
    let Some(receiver) = def_idx.csharp_semantics.strings.get(receiver) else {
        return false;
    };
    let (receiver, receiver_is_generic) = csharp_type_owner_name(receiver);
    let Some(parent) = def_idx.csharp_semantics.strings.get(callable.qualified_parent) else {
        return false;
    };
    if !csharp_owner_name_matches(&receiver, parent) {
        return false;
    }

    let receiver_arity = if call.call_kind == CallSiteKind::Constructor {
        Some(receiver_is_generic)
    } else if shape.self_receiver {
        csharp_candidate_owner_is_generic(def_idx, caller_def_idx)
    } else {
        Some(receiver_is_generic)
    };
    receiver_arity.is_none_or(|receiver_is_generic| {
        csharp_candidate_owner_is_generic(def_idx, candidate)
            .is_none_or(|candidate_is_generic| candidate_is_generic == receiver_is_generic)
    })
}

fn csharp_receiver_is_interface(
    def_idx: &DefinitionIndex,
    shape: &CSharpCallSiteShape,
) -> bool {
    let CSharpTypeEvidence::Exact(receiver) = shape.receiver else {
        return false;
    };
    let Some(receiver) = def_idx.csharp_semantics.strings.get(receiver) else {
        return false;
    };
    let (receiver_owner, _) = csharp_type_owner_name(receiver);
    let receiver_short = receiver_owner
        .rsplit('.')
        .next()
        .unwrap_or(&receiver_owner)
        .to_lowercase();
    is_interface_type(def_idx, &receiver_short)
}


fn csharp_candidate_has_base_receiver(
    def_idx: &DefinitionIndex,
    candidate: u32,
    shape: &CSharpCallSiteShape,
) -> bool {
    let CSharpTypeEvidence::Exact(receiver) = shape.receiver else {
        return false;
    };
    let Some(receiver) = def_idx.csharp_semantics.strings.get(receiver) else {
        return false;
    };
    let (receiver_owner, _) = csharp_type_owner_name(receiver);
    let receiver_short = receiver_owner.rsplit('.').next().unwrap_or(&receiver_owner);
    let Some(method) = def_idx.definitions.get(candidate as usize) else {
        return false;
    };
    let Some(file_definitions) = def_idx.file_index.get(&method.file_id) else {
        return false;
    };
    file_definitions.iter().any(|&definition_index| {
        let Some(definition) = def_idx.definitions.get(definition_index as usize) else {
            return false;
        };
        matches!(
            definition.kind,
            DefinitionKind::Class | DefinitionKind::Struct | DefinitionKind::Record
        )
            && definition.line_start <= method.line_start
            && definition.line_end >= method.line_end
            && definition.base_types.iter().any(|base_type| {
                base_type.split('<').next().unwrap_or(base_type)
                    .rsplit('.').next().unwrap_or(base_type)
                    == receiver_short
            })
    })
}

fn csharp_callable_matches_candidate(
    def_idx: &DefinitionIndex,
    selected: u32,
    candidate: &CSharpCallableRecord,
) -> bool {
    def_idx.csharp_semantics.callable_for_definition(selected)
        .is_some_and(|selected| csharp_callable_member_shapes_match(selected, candidate))
}

fn csharp_callable_member_shapes_match(
    left: &CSharpCallableRecord,
    right: &CSharpCallableRecord,
) -> bool {
    left.generic_arity == right.generic_arity
        && left.parameters.len() == right.parameters.len()
        && left.parameters.iter().zip(&right.parameters).all(|(left, right)| {
            left.ty == right.ty
                && csharp_identity_ref_kind(left.ref_kind)
                    == csharp_identity_ref_kind(right.ref_kind)
        })
}


fn csharp_candidates_share_shape(def_idx: &DefinitionIndex, candidates: &[u32]) -> bool {
    let Some(first) = candidates.first()
        .and_then(|&candidate| def_idx.csharp_semantics.callable_for_definition(candidate))
    else {
        return false;
    };
    candidates.iter().skip(1).all(|&candidate| {
        let Some(other) = def_idx.csharp_semantics.callable_for_definition(candidate) else {
            return false;
        };
        first.qualified_parent == other.qualified_parent
            && first.explicit_interface == other.explicit_interface
            && csharp_callable_member_shapes_match(first, other)
    })
}

fn csharp_identity_ref_kind(ref_kind: CSharpRefKind) -> bool {
    ref_kind != CSharpRefKind::None
}

/// Candidates nearest to the caller come first. Definition numbers depend on
/// the order of files in the index, so they must not decide what is shown.
fn csharp_ambiguous_call_resolution(
    def_idx: &DefinitionIndex,
    caller: u32,
    candidates: &[u32],
) -> Value {
    const MAX_CANDIDATES: usize = 10;

    let caller_path = def_idx.definitions.get(caller as usize)
        .and_then(|definition| def_idx.files.get(definition.file_id as usize))
        .map(String::as_str)
        .unwrap_or_default();
    let mut ranked: Vec<_> = candidates.iter()
        .filter_map(|&candidate| {
            let callable = def_idx.csharp_semantics.callable_for_definition(candidate)?;
            let definition = def_idx.definitions.get(candidate as usize)?;
            let path = def_idx.files.get(definition.file_id as usize)?.as_str();
            Some((
                std::cmp::Reverse(shared_path_components(caller_path, path)),
                path,
                definition.line_start,
                callable.symbol_id.0,
                candidate,
            ))
        })
        .collect();
    ranked.sort_unstable();
    ranked.dedup();
    let shown: Vec<_> = ranked.iter()
        .take(MAX_CANDIDATES)
        .filter_map(|&(.., candidate)| csharp_resolution_candidate(def_idx, candidate))
        .collect();
    json!({
        "status": "ambiguous",
        "reason": "ambiguous_overload",
        "candidates": shown,
        "totalCandidates": ranked.len(),
        "candidatesTruncated": ranked.len() > MAX_CANDIDATES,
    })
}

/// The file name counts too, so the caller's own file ranks above its siblings.
fn shared_path_components(left: &str, right: &str) -> usize {
    left.split(['/', '\\'])
        .zip(right.split(['/', '\\']))
        .take_while(|(left, right)| left == right)
        .count()
}

fn root_resolution_candidate(def_idx: &DefinitionIndex, candidate: u32) -> Option<Value> {
    if let Some(candidate) = csharp_resolution_candidate(def_idx, candidate) {
        return Some(candidate);
    }
    let definition = def_idx.definitions.get(candidate as usize)?;
    let file = def_idx
        .files
        .get(definition.file_id as usize)
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str());
    let mut result = json!({
        "name": definition.name,
        "parent": definition.parent,
        "kind": definition.kind,
        "signature": definition.signature,
        "file": file,
        "line": definition.line_start,
    });
    if let Some(symbol_id) = def_idx.ts_symbol_id(candidate) {
        result["symbolId"] = json!(symbol_id);
        result["file"] = json!(def_idx.ts_symbol_module(definition.file_id));
    }
    Some(result)
}


fn csharp_resolution_candidate(def_idx: &DefinitionIndex, candidate: u32) -> Option<Value> {
    let definition = def_idx.definitions.get(candidate as usize)?;
    let callable = def_idx.csharp_semantics.callable_for_definition(candidate)?;
    let qualified_type = def_idx.csharp_semantics.strings.get(callable.qualified_parent)?;
    let explicit_interface = callable.explicit_interface
        .and_then(|qualifier| def_idx.csharp_semantics.strings.get(qualifier));
    let file = def_idx.files.get(definition.file_id as usize)
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str());
    Some(json!({
        "symbolId": callable.symbol_id.as_public_id(),
        "qualifiedType": qualified_type,
        "explicitInterface": explicit_interface,
        "signature": definition.signature,
        "file": file,
        "line": definition.line_start,
    }))
}


pub(crate) fn resolve_call_site(
    call: &CallSite,
    def_idx: &DefinitionIndex,
    caller_parent: Option<&str>,
) -> Vec<u32> {
    resolve_call_site_with_policy(
        call,
        def_idx,
        None,
        caller_parent,
        ResolutionPolicy::ExpandInterfaceImplementations,
    )
}

const UNVERIFIED_TYPESCRIPT_MEMBER_TARGET: &str = "unverified_typescript_member_target";
const UNVERIFIED_PARTIAL_FIELD: &str = "unverified_csharp_partial_field";

#[derive(Default)]
struct CallSiteResolution {
    targets: Vec<u32>,
    unverified_member_targets: Vec<u32>,
}

fn has_unverified_typescript_receiver(call: &CallSite, def_idx: &DefinitionIndex) -> bool {
    if call.call_kind != CallSiteKind::TypeScriptMember { return false; }
    let Some(receiver) = call.receiver_type.as_deref() else { return true };
    let (owner, _) = csharp_type_owner_name(receiver);
    let short = owner.rsplit('.').next().unwrap_or(&owner);
    if BUILTIN_RECEIVER_TYPES.iter().any(|builtin| builtin.eq_ignore_ascii_case(short)) {
        return false;
    }
    !def_idx.name_index.get(&short.to_lowercase()).is_some_and(|owners| {
        owners.iter().any(|&owner| def_idx.definitions.get(owner as usize).is_some_and(|definition| {
            matches!(definition.kind, DefinitionKind::Class | DefinitionKind::Interface
                | DefinitionKind::Struct | DefinitionKind::Record)
        }))
    })
}

fn resolve_call_site_with_policy(
    call: &CallSite,
    def_idx: &DefinitionIndex,
    caller_def_idx: Option<u32>,
    caller_parent: Option<&str>,
    policy: ResolutionPolicy,
) -> Vec<u32> {
    resolve_call_site_with_evidence(call, def_idx, caller_def_idx, caller_parent, policy).targets
}

fn resolve_call_site_with_evidence(
    call: &CallSite,
    def_idx: &DefinitionIndex,
    caller_def_idx: Option<u32>,
    caller_parent: Option<&str>,
    policy: ResolutionPolicy,
) -> CallSiteResolution {
    let name_lower = call.method_name.to_lowercase();
    let candidates = match def_idx.name_index.get(&name_lower) {
        Some(c) => c,
        None => return CallSiteResolution::default(),
    };

    let mut resolved: Vec<u32> = Vec::new();
    let mut unverified_member_targets = Vec::new();
    let unverified_receiver = has_unverified_typescript_receiver(call, def_idx);

    match call.call_kind {
        CallSiteKind::TypeScriptSameFile { definition_line }
        | CallSiteKind::TypeScriptLocalCallable { definition_line } => {
            let Some(caller_file_id) = caller_def_idx
                .and_then(|caller| def_idx.definitions.get(caller as usize))
                .map(|caller| caller.file_id)
            else {
                return CallSiteResolution::default();
            };
            for &candidate in candidates {
                let Some(definition) = def_idx.definitions.get(candidate as usize) else {
                    continue;
                };
                if definition.file_id != caller_file_id
                    || !matches!(
                        definition.kind,
                        DefinitionKind::Function | DefinitionKind::Variable
                    )
                    || definition.line_start != definition_line
                {
                    continue;
                }
                resolved.push(candidate);
            }
            return CallSiteResolution { targets: resolved, ..Default::default() };
        }
        CallSiteKind::TypeScriptDynamicCallableParameter
        | CallSiteKind::TypeScriptUnresolvedLocal
        | CallSiteKind::TypeScriptModuleCall { .. }
        | CallSiteKind::TypeScriptJsx { .. }
        | CallSiteKind::TypeScriptUnknownGlobal => return CallSiteResolution::default(),
        CallSiteKind::TypeScriptAnalysisIncomplete => return CallSiteResolution::default(),
        _ => {}
    }

    // Skip matching for built-in types to avoid false positives
    if let Some(ref receiver_type) = call.receiver_type {
        let (receiver_owner, _) = csharp_type_owner_name(receiver_type);
        let receiver_short = receiver_owner
            .rsplit('.')
            .next()
            .unwrap_or(&receiver_owner);
        if BUILTIN_RECEIVER_TYPES
            .iter()
            .any(|builtin| builtin.eq_ignore_ascii_case(receiver_short))
        {
            return CallSiteResolution::default();
        }
    }

    for &di in candidates {
        let def = match def_idx.definitions.get(di as usize) {
            Some(d) => d,
            None => continue,
        };

        if !call_site_kind_matches(call.call_kind, def) {
            continue;
        }
        if matches!(call.call_kind, CallSiteKind::TypeScriptMember)
            && def_idx.ts_is_secondary_signature(def.file_id, di)
        {
            continue;
        }
        let resolved_before = resolved.len();

        if let Some(ref recv_type) = call.receiver_type {
            // We have receiver type info -- use it to disambiguate
            let (recv_owner, _) = csharp_type_owner_name(recv_type);
            let recv_lower = recv_owner.rsplit('.').next().unwrap_or(&recv_owner).to_lowercase();

            if let Some(ref parent) = def.parent {
                let parent_lower = parent.to_lowercase();

                // Direct match: parent class name == receiver type
                if parent_lower == recv_lower {
                    // Generic arity check: if call site is generic (e.g. new List<int>())
                    // but the resolved class is NOT generic, skip — likely BCL name collision
                    if call.receiver_is_generic && !is_class_generic(def_idx, &parent_lower) {
                        continue;
                    }
                    resolved.push(di);
                    continue;
                }

                // Interface match: receiver is an interface, parent implements it.
                // DirectOnly retains the interface declaration but excludes implementors.
                if !policy.expands_interface_implementations()
                    && is_interface_type(def_idx, &recv_lower)
                {
                    continue;
                }
                // Check if parent's class definition has recv_type in base_types
                if let Some(parent_defs) = def_idx.name_index.get(&parent_lower) {
                    for &pi in parent_defs {
                        if let Some(parent_def) = def_idx.definitions.get(pi as usize)
                            && matches!(parent_def.kind,
                                DefinitionKind::Class | DefinitionKind::Struct | DefinitionKind::Record)
                            {
                                let implements = parent_def.base_types.iter()
                                    .any(|bt| {
                                        let bt_base = bt.split('<').next().unwrap_or(bt);
                                        bt_base.eq_ignore_ascii_case(&recv_lower)
                                    });
                                if implements {
                                    resolved.push(di);
                                    break;
                                }
                            }
                    }
                }
            }
        } else {
            // No receiver type -- prefer methods in the same class as the caller
            if let Some(caller_cls) = caller_parent {
                if let Some(ref parent) = def.parent
                    && parent.eq_ignore_ascii_case(caller_cls) {
                        resolved.push(di);
                    }
            } else if !matches!(def.kind, DefinitionKind::Method | DefinitionKind::Constructor) {
                // Top-level calls can resolve to free functions and SQL routines, but an
                // unresolved member receiver must not fan out to every same-named method.
                resolved.push(di);
            }
        }
        if unverified_receiver && resolved.len() == resolved_before {
            unverified_member_targets.push(di);
        }
    }

    CallSiteResolution { targets: resolved, unverified_member_targets }
}

// ─── Unit tests for verify_call_site_target ─────────────────────────

#[cfg(test)]
#[path = "callers_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "callers_tests_additional.rs"]
mod callers_additional_tests;
