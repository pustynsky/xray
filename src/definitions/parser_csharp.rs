//! C# AST parser using tree-sitter: extracts definitions and call sites.

use std::collections::{HashMap, HashSet};

use super::types::*;
use super::csharp_semantics::*;
use super::tree_sitter_utils::{node_text, find_child_by_kind, find_descendant_by_kind, find_child_by_field, count_named_children, walk_code_stats, warn_ast_depth_exceeded, MAX_AST_RECURSION_DEPTH, MAX_PARSE_SOURCE_BYTES, PARSE_TIMEOUT_MICROS, CSHARP_CODE_STATS_CONFIG};

// ─── Main entry point ───────────────────────────────────────────────

#[cfg(test)]
pub(crate) fn parse_csharp_definitions(
    parser: &mut tree_sitter::Parser,
    source: &str,
    file_id: u32,
) -> CsharpParseResult {
    let (definitions, calls, stats, extension_methods, _) =
        parse_csharp_definitions_with_semantics(parser, source, file_id);
    (definitions, calls, stats, extension_methods)
}

pub(crate) fn parse_csharp_definitions_with_semantics(
    parser: &mut tree_sitter::Parser,
    source: &str,
    file_id: u32,
) -> CsharpSemanticParseResult {
    // PARSE-002: skip oversized sources before tree-sitter allocates ~10× RAM.
    if source.len() > MAX_PARSE_SOURCE_BYTES {
        tracing::warn!(
            target: "xray::parse",
            file_id = file_id,
            size = source.len(),
            limit = MAX_PARSE_SOURCE_BYTES,
            "skipping oversized C# source"
        );
        return (Vec::new(), Vec::new(), Vec::new(), HashMap::new(), CSharpFileContribution::default());
    }
    // PARSE-001: bound parse wall-clock so a single pathological file cannot
    // pin a worker thread indefinitely.
    parser.set_timeout_micros(PARSE_TIMEOUT_MICROS);
    // Interrupted parses retain state; this call starts an independent document.
    parser.reset();
    let tree = match parser.parse(source, None) {
        Some(t) => t,
        None => {
            tracing::warn!(
                target: "xray::parse",
                file_id = file_id,
                "tree-sitter C# parse returned None (timeout or grammar error)"
            );
            return (Vec::new(), Vec::new(), Vec::new(), HashMap::new(), CSharpFileContribution::default());
        }
    };

    let mut defs = Vec::new();
    let source_bytes = source.as_bytes();
    let mut method_nodes: Vec<(usize, tree_sitter::Node)> = Vec::new();
    let mut csharp_semantics = CSharpFileContribution {
        imports: csharp_file_imports(tree.root_node(), source_bytes),
        ..Default::default()
    };
    walk_csharp_node_collecting(tree.root_node(), source_bytes, file_id, None, &mut defs,
        &mut method_nodes, &mut csharp_semantics, 0);
    for &(def_local_idx, method_node) in &method_nodes {
        let def = &defs[def_local_idx];
        if matches!(def.kind, DefinitionKind::Method | DefinitionKind::Constructor)
            && let Some(qualified_parent) = qualified_parent_for_node(method_node, source_bytes)
        {
            csharp_semantics.callables.push(CSharpLocalCallable {
                local_def_idx: def_local_idx,
                qualified_parent,
                name: def.name.clone(),
                kind: if def.kind == DefinitionKind::Constructor {
                    CSharpCallableKind::Constructor
                } else {
                    CSharpCallableKind::Method
                },
                explicit_interface: csharp_explicit_interface(method_node, source_bytes),
                has_body: find_child_by_kind(method_node, "block").is_some()
                    || find_child_by_kind(method_node, "arrow_expression_clause").is_some(),
                generic_arity: csharp_method_generic_arity(method_node),
                extension: csharp_extension_parameter(method_node, source_bytes),
                parameters: extract_csharp_parameter_shapes(method_node, source_bytes),
            });
        }
    }

    // Build per-class field type maps and method return type maps from the collected defs
    let mut class_field_types: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut class_base_types: HashMap<String, Vec<String>> = HashMap::new();
    let mut class_method_return_types: HashMap<String, HashMap<String, String>> = HashMap::new();

    for def in &defs {
        if let Some(ref parent) = def.parent {
            match def.kind {
                DefinitionKind::Field | DefinitionKind::Property => {
                    if let Some(ref sig) = def.signature
                        && let Some((type_name, _field_name)) = parse_field_signature(sig) {
                            class_field_types
                                .entry(parent.clone())
                                .or_default()
                                .insert(def.name.clone(), type_name);
                        }
                }
                DefinitionKind::Method => {
                    if let Some(ref sig) = def.signature
                        && let Some(return_type) = parse_return_type_from_signature(sig) {
                            class_method_return_types
                                .entry(parent.clone())
                                .or_default()
                                .insert(def.name.clone(), return_type);
                        }
                }
                DefinitionKind::Class | DefinitionKind::Struct | DefinitionKind::Record
                    if !def.base_types.is_empty() =>
                {
                    class_base_types.insert(def.name.clone(), def.base_types.clone());
                }
                _ => {}
            }
        }
        if def.parent.is_none() && matches!(def.kind, DefinitionKind::Class | DefinitionKind::Struct | DefinitionKind::Record)
            && !def.base_types.is_empty() {
                class_base_types.insert(def.name.clone(), def.base_types.clone());
            }
    }

    // Extract constructor parameter types as field types (DI pattern).
    // Two strategies:
    //   1. Convention-based: map _paramName and bare paramName to the param type.
    //   2. Assignment-based: parse constructor body for `field = paramName` assignments
    //      and map the assigned field to the param type. This handles ANY naming
    //      convention (m_field, _field, this.field, etc.) without hardcoding prefixes.
    let constructor_param_types: HashMap<String, HashMap<String, String>> = {
        let mut result: HashMap<String, HashMap<String, String>> = HashMap::new();
        for def in &defs {
            if def.kind == DefinitionKind::Constructor
                && let Some(ref parent) = def.parent
                    && let Some(ref sig) = def.signature {
                        let param_types = extract_constructor_param_types(sig);
                        let field_map = result.entry(parent.clone()).or_default();
                        for (param_name, param_type) in param_types {
                            field_map.insert(param_name, param_type);
                        }
                    }
        }
        result
    };

    // Strategy 1: Convention-based — add _paramName and bare paramName mappings
    for (class_name, param_map) in &constructor_param_types {
        let field_map = class_field_types.entry(class_name.clone()).or_default();
        for (param_name, param_type) in param_map {
            let underscore_name = format!("_{}", param_name);
            field_map.entry(underscore_name).or_insert_with(|| param_type.clone());
            if !field_map.contains_key(param_name) {
                field_map.insert(param_name.clone(), param_type.clone());
            }
        }
    }

    // Strategy 2: Assignment-based — parse constructor bodies for `field = param` patterns
    for &(def_local_idx, ctor_node) in &method_nodes {
        let def = &defs[def_local_idx];
        if def.kind != DefinitionKind::Constructor { continue; }
        let parent_name = match &def.parent {
            Some(p) => p.clone(),
            None => continue,
        };
        let param_map = match constructor_param_types.get(&parent_name) {
            Some(m) => m,
            None => continue,
        };
        if param_map.is_empty() { continue; }

        let body = find_child_by_kind(ctor_node, "block");
        if let Some(body_node) = body {
            let assignments = extract_constructor_field_assignments(body_node, source_bytes, param_map);
            let field_map = class_field_types.entry(parent_name).or_default();
            for (field_name, param_type) in assignments {
                field_map.entry(field_name).or_insert(param_type);
            }
        }
    }

    // Extract call sites from pre-collected method nodes
    let mut call_sites: Vec<(usize, Vec<CallSite>)> = Vec::new();
    for &(def_local_idx, method_node) in &method_nodes {
        let def = &defs[def_local_idx];
        let parent_name = def.parent.as_deref().unwrap_or("");
        let mut field_types = class_field_types.get(parent_name)
            .cloned()
            .unwrap_or_default();

        // If this method is in a nested class, also include outer class's field types.
        // This enables resolving Owner.m_field patterns where m_field is a DI-injected
        // field of the outer (parent) class. Inner class fields take precedence.
        if !parent_name.is_empty() {
            let outer_class_name = defs.iter()
                .find(|d| d.name == parent_name && matches!(d.kind,
                    DefinitionKind::Class | DefinitionKind::Struct | DefinitionKind::Record))
                .and_then(|d| d.parent.as_deref());
            if let Some(outer_name) = outer_class_name
                && let Some(outer_fields) = class_field_types.get(outer_name) {
                    for (k, v) in outer_fields {
                        field_types.entry(k.clone()).or_insert(v.clone());
                    }
                }
        }

        let base_types = class_base_types.get(parent_name)
            .cloned()
            .unwrap_or_default();

        let method_return_types = class_method_return_types.get(parent_name)
            .cloned()
            .unwrap_or_default();

        let qualified_parent = qualified_parent_for_node(method_node, source_bytes)
            .unwrap_or_else(|| parent_name.to_string());
        let (calls, shapes) = extract_call_sites(
            method_node,
            source_bytes,
            parent_name,
            &qualified_parent,
            &field_types,
            &base_types,
            &method_return_types,
        );
        if !calls.is_empty() {
            debug_assert_eq!(calls.len(), shapes.len());
            if matches!(def.kind, DefinitionKind::Method | DefinitionKind::Constructor)
                && plain_partial_class(method_node, source_bytes)
            {
                collect_partial_receivers(method_node, source_bytes, &shapes, &mut csharp_semantics);
            }
            call_sites.push((def_local_idx, calls));
            csharp_semantics.call_sites.push(CSharpLocalCallSites {
                local_def_idx: def_local_idx,
                shapes,
            });
        }
    }

    // Compute code stats for pre-collected method/constructor/property nodes
    let call_count_map: HashMap<usize, u16> = call_sites.iter()
        .map(|(idx, calls)| (*idx, calls.len() as u16))
        .collect();

    let mut code_stats_entries: Vec<(usize, CodeStats)> = Vec::new();
    for &(def_local_idx, method_node) in &method_nodes {
        let mut stats = compute_code_stats_csharp(method_node, source_bytes);
        stats.call_count = call_count_map.get(&def_local_idx).copied().unwrap_or(0);
        code_stats_entries.push((def_local_idx, stats));
    }

    let extension_methods = build_extension_method_map(&defs, &csharp_semantics.callables);
    csharp_semantics.extension_methods = extension_methods.clone();

    (defs, call_sites, code_stats_entries, extension_methods, csharp_semantics)
}

/// Build a map of extension method names to the static classes that define them.
/// The AST-derived extension flag identifies the `this` modifier on the first parameter.
fn build_extension_method_map(
    defs: &[DefinitionEntry],
    callables: &[CSharpLocalCallable],
) -> HashMap<String, Vec<String>> {
    use std::collections::HashSet;

    let mut extension_methods: HashMap<String, Vec<String>> = HashMap::new();

    let static_classes: HashSet<&str> = defs.iter()
        .filter(|d| matches!(d.kind, DefinitionKind::Class | DefinitionKind::Struct))
        .filter(|d| d.modifiers.iter().any(|m| m == "static"))
        .map(|d| d.name.as_str())
        .collect();

    if static_classes.is_empty() {
        return extension_methods;
    }

    for callable in callables.iter().filter(|callable| callable.extension.is_some()) {
        let def = &defs[callable.local_def_idx];
        if def.kind != DefinitionKind::Method {
            continue;
        }
        let parent = match &def.parent {
            Some(p) => p.as_str(),
            None => continue,
        };
        if !static_classes.contains(parent) {
            continue;
        }
        extension_methods
            .entry(def.name.clone())
            .or_default()
            .push(parent.to_string());
    }

    extension_methods
}

// ─── Field/Constructor/Method signature parsing ─────────────────────

/// Parse a method signature to extract the return type.
/// Examples:
///   "private Stream GetDataStream()" → Some("Stream")
///   "public async Task<List<User>> GetUsersAsync(string id)" → Some("Task<List<User>>")
///   "public static void Main(string[] args)" → None (void)
///   "override string ToString()" → Some("string")
pub(crate) fn parse_return_type_from_signature(signature: &str) -> Option<String> {
    const MODIFIERS: &[&str] = &[
        "public", "private", "protected", "internal",
        "static", "async", "virtual", "override", "abstract",
        "sealed", "new", "extern", "unsafe", "partial", "readonly",
    ];

    // Find the opening paren — everything before it is modifiers + return_type + method_name
    let paren_pos = signature.find('(')?;
    let before_paren = signature[..paren_pos].trim();

    // Split into tokens, respecting that generic types like Task<List<User>> are a single token
    // We need to handle angle brackets properly
    let tokens = tokenize_signature_before_paren(before_paren);

    if tokens.len() < 2 {
        return None; // Need at least return_type + method_name
    }

    // The last token is the method name. The token before it is the return type.
    // But we need to skip modifiers that appear before the return type.
    // Work backwards: last = method_name, second-to-last = return_type
    // Verify second-to-last is not a modifier (it shouldn't be, but just in case)
    let return_type_idx = tokens.len() - 2;
    let candidate = &tokens[return_type_idx];

    // Check if the candidate is actually a modifier (edge case: shouldn't happen in valid C#)
    if MODIFIERS.contains(&candidate.to_lowercase().as_str()) {
        return None;
    }

    let return_type = candidate.to_string();
    if return_type == "void" {
        return None;
    }

    Some(return_type)
}

/// Tokenize the part of a method signature before the opening paren,
/// keeping generic types like `Task<List<User>>` as single tokens.
fn tokenize_signature_before_paren(s: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut angle_depth = 0;

    for ch in s.chars() {
        match ch {
            '<' => {
                angle_depth += 1;
                current.push(ch);
            }
            '>' => {
                angle_depth -= 1;
                current.push(ch);
            }
            c if c.is_whitespace() && angle_depth == 0 => {
                if !current.is_empty() {
                    tokens.push(current.clone());
                    current.clear();
                }
            }
            _ => {
                current.push(ch);
            }
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Parse a field/property signature like "IUserService _userService" into (type, name)
pub(crate) fn parse_field_signature(sig: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = sig.trim().rsplitn(2, char::is_whitespace).collect();
    if parts.len() == 2 {
        let field_name = parts[0].trim().to_string();
        let type_name = normalize_csharp_declared_type(parts[1].trim())?;
        if !type_name.is_empty() && !field_name.is_empty() {
            return Some((type_name, field_name));
        }
    }
    None
}

/// Extract parameter names and types from a constructor signature.
/// Handles constructor initializers like `: base(logger)` by matching
/// the closing paren that balances the first opening paren.
pub(crate) fn extract_constructor_param_types(sig: &str) -> Vec<(String, String)> {
    let mut result = Vec::new();
    let start = match sig.find('(') {
        Some(i) => i + 1,
        None => return result,
    };
    // Find matching ')' for the first '(' by tracking paren depth.
    // This avoids matching `)` from constructor initializers like `: base(...)`.
    let end = {
        let mut depth = 1;
        let mut pos = None;
        for (i, ch) in sig[start..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        pos = Some(start + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        match pos {
            Some(p) => p,
            None => return result,
        }
    };
    if start >= end { return result; }

    let params_str = &sig[start..end];
    for param in params_str.split(',') {
        let param = param.trim();
        if param.is_empty() { continue; }
        let parts: Vec<&str> = param.split_whitespace().collect();
        if parts.len() >= 2 {
            let name = parts[parts.len() - 1];
            let type_parts: Vec<&&str> = parts[..parts.len() - 1].iter()
                .filter(|p| !matches!(**p, "ref" | "out" | "in" | "params" | "this"))
                .collect();
            if let Some(type_str) = type_parts.last()
                && let Some(type_name) = normalize_csharp_declared_type(type_str)
            {
                result.push((name.to_string(), type_name));
            }
        }
    }
    result
}

// ─── Constructor body assignment extraction ─────────────────────────

/// Parse constructor body for field assignment patterns like:
///   `_field = paramName;`
///   `m_field = paramName;`
///   `this.field = paramName;`
///   `this._field = paramName;`
///
/// Returns a list of (field_name, param_type) tuples for any assignment where
/// the right-hand side matches a known constructor parameter name.
/// This handles ANY naming convention without hardcoding prefixes.
fn extract_constructor_field_assignments(
    body_node: tree_sitter::Node,
    source: &[u8],
    param_types: &HashMap<String, String>,
) -> Vec<(String, String)> {
    let mut result = Vec::new();
    collect_constructor_assignments(body_node, source, param_types, &mut result, 0);
    result
}

fn collect_constructor_assignments(
    node: tree_sitter::Node,
    source: &[u8],
    param_types: &HashMap<String, String>,
    result: &mut Vec<(String, String)>,
    depth: usize,
) {
    // Depth-guard tripwire (MINOR-11): pathological auto-generated C# (e.g.
    // EF migrations or T4 templates) can produce extremely nested expression
    // trees. Stop descending past MAX_AST_RECURSION_DEPTH to avoid SIGABRT.
    if depth > MAX_AST_RECURSION_DEPTH {
        warn_ast_depth_exceeded("csharp", node);
        return;
    }
    if node.kind() == "assignment_expression" || node.kind() == "simple_assignment_expression" {
        // AST: assignment_expression → left = right
        // left is the field (identifier or member_access_expression like this._field)
        // right is the parameter name (identifier)
        let left = node.child(0);
        let right = node.child(2); // child(1) is "="

        if let (Some(left_node), Some(right_node)) = (left, right) {
            // Right side must be a simple identifier matching a constructor param
            if right_node.kind() == "identifier" {
                let param_name = node_text(right_node, source).trim();
                if let Some(param_type) = param_types.get(param_name) {
                    // Extract field name from left side
                    let field_name = match left_node.kind() {
                        "identifier" => {
                            // Direct: _field = param; or m_field = param;
                            Some(node_text(left_node, source).trim().to_string())
                        }
                        "member_access_expression" => {
                            // this._field = param; or this.m_field = param;
                            let expr = find_child_by_field(left_node, "expression")
                                .or_else(|| left_node.child(0));
                            let name = find_child_by_field(left_node, "name");
                            if let (Some(expr_node), Some(name_node)) = (expr, name) {
                                let expr_text = node_text(expr_node, source).trim();
                                if expr_text == "this" || expr_node.kind() == "this_expression" {
                                    Some(node_text(name_node, source).trim().to_string())
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        }
                        _ => None,
                    };

                    if let Some(name) = field_name
                        && !name.is_empty() {
                            result.push((name, param_type.clone()));
                        }
                }
            }
        }
    }

    // Recurse into children, but skip nested lambdas/methods
    match node.kind() {
        "lambda_expression" | "anonymous_method_expression" | "local_function_statement" => return,
        _ => {}
    }
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            collect_constructor_assignments(child, source, param_types, result, depth + 1);
        }
    }
}

// ─── Call site extraction ───────────────────────────────────────────

fn csharp_file_imports(root: tree_sitter::Node, source: &[u8]) -> Option<CSharpFileImports> {
    fn walk(
        node: tree_sitter::Node,
        source: &[u8],
        mut scope: usize,
        imports: &mut CSharpFileImports,
        depth: usize,
    ) -> Option<()> {
        if depth > MAX_AST_RECURSION_DEPTH {
            return None;
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "using_directive" => {
                    if let Some((using, global)) = csharp_using(child, source) {
                        if global && scope == 0 {
                            imports.globals.push(using);
                        } else if !global {
                            imports.scopes[scope].usings.push(using);
                        }
                    }
                }
                "namespace_declaration" | "file_scoped_namespace_declaration" => {
                    let name = node_text(child.child_by_field_name("name")?, source);
                    let parent = &imports.scopes[scope].namespace;
                    let namespace = if parent.is_empty() {
                        csharp_import_name(name)
                    } else {
                        format!("{parent}.{}", csharp_import_name(name))
                    };
                    let body = child.child_by_field_name("body");
                    let next = imports.scopes.len();
                    imports.scopes.push(CSharpImportScope {
                        start: child.start_byte() as u32,
                        end: body.map_or(node.end_byte(), |body| body.end_byte()) as u32,
                        namespace,
                        usings: Vec::new(),
                    });
                    if let Some(body) = body {
                        walk(body, source, next, imports, depth + 1)?;
                    } else {
                        // The file-scoped declaration and its contents are siblings.
                        scope = next;
                    }
                }
                "preproc_if" => return None,
                _ => {}
            }
        }
        Some(())
    }

    if root.has_error() {
        return None;
    }
    let mut imports = CSharpFileImports {
        scopes: vec![CSharpImportScope {
            start: 0,
            end: root.end_byte() as u32,
            namespace: String::new(),
            usings: Vec::new(),
        }],
        globals: Vec::new(),
    };
    walk(root, source, 0, &mut imports, 0)?;
    Some(imports)
}

fn csharp_import_name(name: &str) -> String {
    name.split('.').map(|part| part.trim().trim_start_matches('@'))
        .collect::<Vec<_>>().join(".")
}

fn csharp_using(node: tree_sitter::Node, source: &[u8]) -> Option<(CSharpUsing, bool)> {
    let mut cursor = node.walk();
    let mut global = false;
    let mut is_static = false;
    let mut name = None;
    for child in node.children(&mut cursor) {
        match child.kind() {
            "=" | "unsafe" => return None,
            "global" => global = true,
            "static" => is_static = true,
            "identifier" | "qualified_name" | "alias_qualified_name" => name = Some(child),
            _ => {}
        }
    }
    let name = node_text(name?, source).trim();
    let (name, absolute) = if let Some((alias, name)) = name.split_once("::") {
        (alias.trim() == "global").then_some((name, true))?
    } else {
        (name, false)
    };
    let target = csharp_import_name(name);
    // Namespace imports and non-generic static classes have a dotted identifier target.
    if !target.split('.').all(|part| {
        !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_')
    }) {
        return None;
    }
    Some((CSharpUsing { target, absolute, is_static }, global))
}

fn qualified_parent_for_node(node: tree_sitter::Node, source: &[u8]) -> Option<String> {
    let mut namespaces = Vec::new();
    let mut types = Vec::new();
    let mut saw_file_scoped_namespace = false;
    let mut current = node.parent();

    while let Some(ancestor) = current {
        match ancestor.kind() {
            "namespace_declaration" | "file_scoped_namespace_declaration" => {
                saw_file_scoped_namespace |= ancestor.kind() == "file_scoped_namespace_declaration";
                if let Some(name) = find_child_by_field(ancestor, "name") {
                    let value = node_text(name, source).trim();
                    if !value.is_empty() {
                        namespaces.push(value.to_string());
                    }
                }
            }
            "class_declaration" | "interface_declaration" | "struct_declaration"
            | "record_declaration" => {
                if let Some(name) = find_child_by_field(ancestor, "name") {
                    let value = node_text(name, source).trim();
                    if !value.is_empty() {
                        types.push(value.to_string());
                    }
                }
            }
            _ => {}
        }
        current = ancestor.parent();
    }

    if !saw_file_scoped_namespace {
        let mut root = node;
        while let Some(parent) = root.parent() {
            root = parent;
        }
        if let Some(namespace) = find_child_by_kind(root, "file_scoped_namespace_declaration")
            && let Some(name) = find_child_by_field(namespace, "name")
        {
            let value = node_text(name, source).trim();
            if !value.is_empty() {
                namespaces.push(value.to_string());
            }
        }
    }


    if types.is_empty() {
        return None;
    }
    namespaces.reverse();
    types.reverse();
    namespaces.extend(types);
    Some(namespaces.join("."))
}

fn csharp_explicit_interface(node: tree_sitter::Node, source: &[u8]) -> Option<String> {
    let specifier = find_child_by_kind(node, "explicit_interface_specifier")?;
    let value = node_text(specifier, source).trim().trim_end_matches('.');
    (!value.is_empty()).then(|| canonical_csharp_type(value))
}


fn csharp_generic_list_arity(list: tree_sitter::Node) -> u16 {
    let mut cursor = list.walk();
    list.named_children(&mut cursor)
        .filter(|child| !child.is_extra())
        .count().min(u16::MAX as usize) as u16
}

fn csharp_method_generic_arity(node: tree_sitter::Node) -> u16 {
    find_child_by_kind(node, "type_parameter_list")
        .map(csharp_generic_list_arity)
        .unwrap_or(0)
}

/// Describe the `this` parameter of an extension method.
fn csharp_extension_parameter(
    method_node: tree_sitter::Node,
    source: &[u8],
) -> Option<CSharpExtensionParameter> {
    let parameter_list = find_child_by_kind(method_node, "parameter_list")?;
    let mut cursor = parameter_list.walk();
    let first = parameter_list.named_children(&mut cursor)
        .find(|child| child.kind() == "parameter")?;
    let mut cursor = first.walk();
    if !first.children(&mut cursor)
        .any(|child| child.kind() == "modifier" && node_text(child, source).trim() == "this")
    {
        return None;
    }

    let ty = canonical_csharp_type(node_text(find_child_by_field(first, "type")?, source));
    let mut type_parameters: HashMap<&str, bool> = HashMap::new();
    if let Some(list) = find_child_by_kind(method_node, "type_parameter_list") {
        let mut cursor = list.walk();
        for parameter in list.named_children(&mut cursor) {
            if let Some(name) = find_child_by_kind(parameter, "identifier") {
                type_parameters.insert(node_text(name, source).trim(), false);
            }
        }
    }
    let mut cursor = method_node.walk();
    for clause in method_node.named_children(&mut cursor)
        .filter(|child| child.kind() == "type_parameter_constraints_clause")
    {
        if let Some(constrained) = find_child_by_kind(clause, "identifier")
            .and_then(|name| type_parameters.get_mut(node_text(name, source).trim()))
        {
            *constrained = true;
        }
    }

    if let Some(&constrained) = type_parameters.get(ty.as_str()) {
        return Some(if constrained {
            CSharpExtensionParameter::ConstrainedTypeParameter
        } else {
            CSharpExtensionParameter::TypeParameter
        });
    }
    let (_, arguments) = split_csharp_type_arguments(&ty);
    let arguments = arguments.map(split_csharp_type_list).unwrap_or_default();
    let is_free = |argument: &&str| type_parameters.get(argument) == Some(&false);
    let distinct = arguments.iter().collect::<std::collections::HashSet<_>>().len() == arguments.len();
    let mentions_type_parameter = || {
        ty.split(|character: char| character != '_' && character != '@' && !character.is_alphanumeric())
            .any(|name| type_parameters.contains_key(name))
    };
    Some(if !arguments.is_empty() && distinct && arguments.iter().all(is_free) {
        CSharpExtensionParameter::OpenType
    } else if mentions_type_parameter() {
        CSharpExtensionParameter::PartlyOpenType
    } else {
        CSharpExtensionParameter::Type
    })
}

fn extract_csharp_parameter_shapes(
    method_node: tree_sitter::Node,
    source: &[u8],
) -> Vec<CSharpLocalParameterShape> {
    let Some(parameter_list) = find_child_by_kind(method_node, "parameter_list") else {
        return Vec::new();
    };
    let mut cursor = parameter_list.walk();
    let mut parameters: Vec<_> = parameter_list.named_children(&mut cursor)
        .filter(|parameter| parameter.kind() == "parameter")
        .filter_map(|parameter| {
            let name = find_child_by_field(parameter, "name")?;
            let ty = find_child_by_field(parameter, "type")?;
            Some(CSharpLocalParameterShape {
                name: node_text(name, source).trim().to_string(),
                ty: canonical_csharp_type(node_text(ty, source)),
                ref_kind: csharp_ref_kind(parameter, source),
                optional: has_direct_child_kind(parameter, "="),
                is_params: false,
            })
        })
        .collect();
    if node_text(parameter_list, source)
        .split(|character: char| character.is_whitespace() || matches!(character, '(' | ')' | ','))
        .any(|token| token == "params")
        && let Some(name) = find_child_by_field(parameter_list, "name")
        && let Some(ty) = find_child_by_field(parameter_list, "type")
    {
        parameters.push(CSharpLocalParameterShape {
            name: node_text(name, source).trim().to_string(),
            ty: canonical_csharp_type(node_text(ty, source)),
            ref_kind: CSharpRefKind::None,
            optional: false,
            is_params: true,
        });
    }
    parameters
}

/// Read the modifier tokens of a parameter or argument. Only direct children
/// count: the same words can appear inside strings, queries and default values.
fn csharp_ref_kind(node: tree_sitter::Node, source: &[u8]) -> CSharpRefKind {
    let mut cursor = node.walk();
    let tokens: Vec<_> = node.children(&mut cursor)
        .filter(|child| matches!(child.kind(), "modifier" | "ref" | "out" | "in"))
        .map(|child| node_text(child, source).trim())
        .collect();
    if tokens.windows(2).any(|pair| pair == ["ref", "readonly"]) {
        CSharpRefKind::RefReadonly
    } else if tokens.contains(&"out") {
        CSharpRefKind::Out
    } else if tokens.contains(&"in") {
        CSharpRefKind::In
    } else if tokens.contains(&"ref") {
        CSharpRefKind::Ref
    } else {
        CSharpRefKind::None
    }
}

fn type_evidence_from_text(type_text: &str) -> CSharpLocalTypeEvidence {
    if type_text.trim().trim_end_matches('?') == "dynamic" {
        CSharpLocalTypeEvidence::Dynamic
    } else {
        let ty = canonical_csharp_type(type_text);
        if ty.is_empty() {
            CSharpLocalTypeEvidence::Unknown
        } else {
            CSharpLocalTypeEvidence::Exact(ty)
        }
    }
}


fn extract_csharp_parameter_types(
    method_node: tree_sitter::Node,
    source: &[u8],
) -> HashMap<String, String> {
    let mut parameter_types = HashMap::new();
    let Some(parameter_list) = find_child_by_kind(method_node, "parameter_list") else {
        return parameter_types;
    };

    let mut cursor = parameter_list.walk();
    for parameter in parameter_list.named_children(&mut cursor) {
        if parameter.kind() != "parameter" {
            continue;
        }
        let Some(name_node) = find_child_by_field(parameter, "name") else {
            continue;
        };
        let Some(type_node) = find_child_by_field(parameter, "type") else {
            continue;
        };
        let name = node_text(name_node, source).trim();
        let type_text = node_text(type_node, source);
        if !name.is_empty() {
            if let Some(type_name) = normalize_csharp_declared_type(type_text) {
                parameter_types.insert(name.to_string(), type_name);
            } else if type_text.trim().trim_end_matches('?') == "dynamic" {
                parameter_types.insert(name.to_string(), "dynamic".to_string());
            }
        }
    }

    if node_text(parameter_list, source)
        .split(|character: char| character.is_whitespace() || matches!(character, '(' | ')' | ','))
        .any(|token| token == "params")
        && let Some(name) = find_child_by_field(parameter_list, "name")
        && let Some(ty) = find_child_by_field(parameter_list, "type")
        && let Some(type_name) = normalize_csharp_declared_type(node_text(ty, source))
    {
        parameter_types.insert(node_text(name, source).trim().to_string(), type_name);
    }


    parameter_types
}

fn extract_call_sites(
    method_node: tree_sitter::Node,
    source: &[u8],
    class_name: &str,
    qualified_parent: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
    method_return_types: &HashMap<String, String>,
) -> (Vec<CallSite>, Vec<CSharpLocalCallSiteShape>) {
    let mut calls = Vec::new();

    let body = find_child_by_kind(method_node, "block")
        .or_else(|| find_child_by_kind(method_node, "arrow_expression_clause"));

    if let Some(body_node) = body {
        let mut combined_types = field_types.clone();
        for (name, type_name) in extract_csharp_parameter_types(method_node, source) {
            combined_types.insert(name, type_name);
        }

        let local_vars = extract_csharp_local_var_types(body_node, source, method_return_types);
        for (name, type_name) in local_vars {
            combined_types.insert(name, type_name);
        }

        walk_for_invocations(
            body_node,
            source,
            class_name,
            qualified_parent,
            &combined_types,
            base_types,
            &mut calls,
            0,
        );
    }

    calls.sort_by(|(left, left_shape), (right, right_shape)| {
        left.line.cmp(&right.line)
            .then_with(|| left_shape.source_start.cmp(&right_shape.source_start))
            .then_with(|| left.method_name.cmp(&right.method_name))
            .then_with(|| left.receiver_type.cmp(&right.receiver_type))
    });
    calls.dedup_by(|(_, left), (_, right)| {
        left.source_start == right.source_start && left.source_end == right.source_end
    });

    calls.into_iter().unzip()
}

#[allow(clippy::too_many_arguments)]
fn walk_for_invocations(
    node: tree_sitter::Node,
    source: &[u8],
    class_name: &str,
    qualified_parent: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
    calls: &mut Vec<(CallSite, CSharpLocalCallSiteShape)>,
    depth: usize,
) {
    if depth > MAX_AST_RECURSION_DEPTH {
        warn_ast_depth_exceeded("csharp", node);
        return;
    }
    match node.kind() {
        "invocation_expression" => {
            if let Some(call) = extract_invocation(node, source, class_name, field_types, base_types) {
                let shape = extract_csharp_call_site_shape(
                    node,
                    source,
                    qualified_parent,
                    field_types,
                    base_types,
                );
                calls.push((call, shape));
            }
            for i in 0..node.child_count() {
                let child = node.child(i).unwrap();
                walk_for_invocations(
                    child,
                    source,
                    class_name,
                    qualified_parent,
                    field_types,
                    base_types,
                    calls,
                    depth + 1,
                );
            }
            return;
        }
        "object_creation_expression" => {
            if let Some(call) = extract_object_creation(node, source) {
                let shape = extract_csharp_call_site_shape(
                    node,
                    source,
                    qualified_parent,
                    field_types,
                    base_types,
                );
                calls.push((call, shape));
            }
            for i in 0..node.child_count() {
                let child = node.child(i).unwrap();
                walk_for_invocations(
                    child,
                    source,
                    class_name,
                    qualified_parent,
                    field_types,
                    base_types,
                    calls,
                    depth + 1,
                );
            }
            return;
        }
        _ => {}
    }

    for i in 0..node.child_count() {
        walk_for_invocations(
            node.child(i).unwrap(),
            source,
            class_name,
            qualified_parent,
            field_types,
            base_types,
            calls,
            depth + 1,
        );
    }
}

fn extract_csharp_call_site_shape(
    node: tree_sitter::Node,
    source: &[u8],
    qualified_parent: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
) -> CSharpLocalCallSiteShape {
    let receiver = if node.kind() == "object_creation_expression" {
        find_child_by_field(node, "type")
            .map(|ty| type_evidence_from_text(node_text(ty, source)))
            .unwrap_or_default()
    } else {
        node.child(0)
            .map(|expression| csharp_receiver_evidence(
                expression,
                source,
                qualified_parent,
                field_types,
                base_types,
            ))
            .unwrap_or_default()
    };

    let receiver_form = csharp_receiver_form(node, source, &receiver);
    CSharpLocalCallSiteShape {
        source_start: node.start_byte().min(u32::MAX as usize) as u32,
        source_end: node.end_byte().min(u32::MAX as usize) as u32,
        receiver,
        receiver_form,
        receiver_ends_with_name: csharp_receiver_ends_with_name(node, source, field_types),
        base_receiver: csharp_invocation_has_base_receiver(node, source),
        self_receiver: csharp_invocation_has_self_receiver(node, source),
        method_generic_arity: csharp_call_generic_arity(node),
        arguments: extract_csharp_argument_shapes(node, source, field_types),
    }
}

/// Tell a value receiver, which can bind to the `this` parameter of an extension
/// method, from a type name.
fn csharp_receiver_form(
    node: tree_sitter::Node,
    source: &[u8],
    receiver_type: &CSharpLocalTypeEvidence,
) -> CSharpReceiverForm {
    if node.kind() != "invocation_expression" {
        return CSharpReceiverForm::Implicit;
    }
    let Some(expression) = node.child(0) else {
        return CSharpReceiverForm::Implicit;
    };
    let receiver = match expression.kind() {
        "member_access_expression" | "conditional_access_expression" => {
            find_child_by_field(expression, "expression").or_else(|| expression.child(0))
        }
        _ => None,
    };
    let Some(receiver) = receiver else {
        return CSharpReceiverForm::Implicit;
    };
    let text = node_text(receiver, source).trim();
    match receiver.kind() {
        _ if text == "base" => CSharpReceiverForm::NotAValue,
        "predefined_type" | "generic_name" => CSharpReceiverForm::NotAValue,
        "alias_qualified_name" => CSharpReceiverForm::Name,
        "identifier"
            if matches!(receiver_type, CSharpLocalTypeEvidence::Unknown)
                && text.trim_start_matches('@').starts_with(char::is_uppercase) =>
        {
            CSharpReceiverForm::Name
        }
        _ => CSharpReceiverForm::Value,
    }
}

/// Whether `resolve_receiver_type` takes the last name of `a.Name.Target()` as
/// the receiver type.
fn csharp_receiver_ends_with_name(
    node: tree_sitter::Node,
    source: &[u8],
    field_types: &HashMap<String, String>,
) -> bool {
    node.child(0)
        .filter(|expression| {
            node.kind() == "invocation_expression" && expression.kind() == "member_access_expression"
        })
        .and_then(|expression| find_child_by_field(expression, "expression"))
        .filter(|receiver| receiver.kind() == "member_access_expression")
        .and_then(|receiver| find_child_by_field(receiver, "name"))
        .map(|name| node_text(name, source).trim())
        .is_some_and(|name| {
            name.starts_with(char::is_uppercase) && !field_types.contains_key(name)
        })
}

fn csharp_invocation_has_base_receiver(node: tree_sitter::Node, source: &[u8]) -> bool {
    if node.kind() != "invocation_expression" {
        return false;
    }
    node.child(0)
        .filter(|expression| expression.kind() == "member_access_expression")
        .and_then(|expression| {
            find_child_by_field(expression, "expression").or_else(|| expression.child(0))
        })
        .is_some_and(|receiver| {
            receiver.kind() == "base_expression"
                || receiver.kind() == "base"
                || node_text(receiver, source).trim() == "base"
        })
}

fn csharp_expression_is_this(node: tree_sitter::Node, source: &[u8]) -> bool {
    if node.kind() == "this_expression" || node_text(node, source).trim() == "this" {
        return true;
    }
    node.kind() == "parenthesized_expression"
        && (0..node.child_count()).any(|index| {
            node.child(index)
                .is_some_and(|child| csharp_expression_is_this(child, source))
        })
}

fn csharp_invocation_has_self_receiver(node: tree_sitter::Node, source: &[u8]) -> bool {
    if node.kind() != "invocation_expression" {
        return false;
    }
    let Some(expression) = node.child(0) else {
        return false;
    };
    match expression.kind() {
        "identifier" | "generic_name" => true,
        "member_access_expression" | "conditional_access_expression" => {
            find_child_by_field(expression, "expression")
                .or_else(|| expression.child(0))
                .is_some_and(|receiver| csharp_expression_is_this(receiver, source))
        }
        _ => false,
    }
}


fn csharp_receiver_evidence(
    expression: tree_sitter::Node,
    source: &[u8],
    qualified_parent: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
) -> CSharpLocalTypeEvidence {
    match expression.kind() {
        "identifier" | "generic_name" => {
            CSharpLocalTypeEvidence::Exact(qualified_parent.to_string())
        }
        "member_access_expression" | "conditional_access_expression" => {
            find_child_by_field(expression, "expression")
                .or_else(|| expression.child(0))
                .map(|receiver| csharp_expression_type_evidence(
                    receiver,
                    source,
                    qualified_parent,
                    field_types,
                    base_types,
                ))
                .unwrap_or_default()
        }
        _ => CSharpLocalTypeEvidence::Unknown,
    }
}

fn csharp_matching_type_evidence(
    left: tree_sitter::Node,
    right: tree_sitter::Node,
    source: &[u8],
    qualified_parent: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
) -> CSharpLocalTypeEvidence {
    let left = csharp_expression_type_evidence(
        left,
        source,
        qualified_parent,
        field_types,
        base_types,
    );
    let right = csharp_expression_type_evidence(
        right,
        source,
        qualified_parent,
        field_types,
        base_types,
    );
    match (left, right) {
        (CSharpLocalTypeEvidence::Exact(left), CSharpLocalTypeEvidence::Exact(right))
            if left == right => CSharpLocalTypeEvidence::Exact(left),
        _ => CSharpLocalTypeEvidence::Unknown,
    }
}


fn csharp_expression_type_evidence(
    expression: tree_sitter::Node,
    source: &[u8],
    qualified_parent: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
) -> CSharpLocalTypeEvidence {
    match node_text(expression, source).trim() {
        "this" => return CSharpLocalTypeEvidence::Exact(qualified_parent.to_string()),
        "base" => return base_types.first()
            .map(|base_type| type_evidence_from_text(base_type))
            .unwrap_or_default(),
        _ => {}
    }
    match expression.kind() {
        "object_creation_expression" => find_child_by_field(expression, "type")
            .map(|ty| type_evidence_from_text(node_text(ty, source)))
            .unwrap_or_default(),
        "identifier" => {
            let value = node_text(expression, source).trim();
            if value == "this" {
                CSharpLocalTypeEvidence::Exact(qualified_parent.to_string())
            } else if let Some(ty) = field_types.get(value) {
                type_evidence_from_text(ty)
            } else {
                CSharpLocalTypeEvidence::Unknown
            }
        }
        "this_expression" => {
            CSharpLocalTypeEvidence::Exact(qualified_parent.to_string())
        }
        "base_expression" => base_types.first()
            .map(|base_type| type_evidence_from_text(base_type))
            .unwrap_or_default(),
        "member_access_expression" => {
            let receiver = find_child_by_field(expression, "expression")
                .or_else(|| expression.child(0));
            let field_name = find_child_by_field(expression, "name")
                .map(|name| node_text(name, source).trim());
            if receiver.is_some_and(|value| value.kind() == "this_expression")
                && let Some(ty) = field_name.and_then(|name| field_types.get(name))
            {
                type_evidence_from_text(ty)
            } else {
                CSharpLocalTypeEvidence::Unknown
            }
        }
        "conditional_expression" => {
            let Some(consequence) = find_child_by_field(expression, "consequence") else {
                return CSharpLocalTypeEvidence::Unknown;
            };
            let Some(alternative) = find_child_by_field(expression, "alternative") else {
                return CSharpLocalTypeEvidence::Unknown;
            };
            csharp_matching_type_evidence(
                consequence,
                alternative,
                source,
                qualified_parent,
                field_types,
                base_types,
            )
        }
        "binary_expression" if has_direct_child_kind(expression, "??") => {
            let Some(left) = find_child_by_field(expression, "left") else {
                return CSharpLocalTypeEvidence::Unknown;
            };
            let Some(right) = find_child_by_field(expression, "right") else {
                return CSharpLocalTypeEvidence::Unknown;
            };
            csharp_matching_type_evidence(
                left,
                right,
                source,
                qualified_parent,
                field_types,
                base_types,
            )
        }

        "parenthesized_expression" => expression.named_child(0)
            .map(|child| csharp_expression_type_evidence(
                child,
                source,
                qualified_parent,
                field_types,
                base_types,
            ))
            .unwrap_or_default(),
        _ => CSharpLocalTypeEvidence::Unknown,
    }
}

fn csharp_call_generic_arity(node: tree_sitter::Node) -> Option<u16> {
    let expression = node.child(0)?;
    let generic = if expression.kind() == "generic_name" {
        Some(expression)
    } else {
        find_child_by_field(expression, "name")
            .filter(|name| name.kind() == "generic_name")
    }?;
    find_child_by_kind(generic, "type_argument_list")
        .map(csharp_generic_list_arity)
}

fn extract_csharp_argument_shapes(
    node: tree_sitter::Node,
    source: &[u8],
    field_types: &HashMap<String, String>,
) -> Vec<CSharpLocalArgumentShape> {
    let Some(argument_list) = find_child_by_kind(node, "argument_list") else {
        return Vec::new();
    };
    let mut cursor = argument_list.walk();
    argument_list.named_children(&mut cursor)
        // Comments and directives between arguments are named children too.
        .filter(|argument| !argument.is_extra())
        .map(|argument| {
            let expression = if argument.kind() == "argument" {
                find_child_by_field(argument, "expression")
                    .or_else(|| argument.named_child(argument.named_child_count().saturating_sub(1)))
            } else {
                Some(argument)
            };
            CSharpLocalArgumentShape {
                name: csharp_argument_name(argument, source),
                ref_kind: csharp_ref_kind(argument, source),
                ty: expression
                    .map(|value| csharp_argument_type_evidence(value, source, field_types))
                    .unwrap_or_default(),
            }
        })
        .collect()
}

fn csharp_argument_name(argument: tree_sitter::Node, source: &[u8]) -> Option<String> {
    let name = find_child_by_field(argument, "name").or_else(|| {
        find_child_by_kind(argument, "name_colon")?.named_child(0)
    })?;
    Some(node_text(name, source).trim().to_string())
}

fn csharp_integer_literal_evidence(literal: &str) -> CSharpLocalTypeEvidence {
    let value = literal.trim().replace('_', "");
    let lower = value.to_ascii_lowercase();
    let (digits, ty) = if lower.ends_with("ul") || lower.ends_with("lu") {
        (&lower[..lower.len() - 2], "System.UInt64")
    } else if lower.ends_with('l') {
        (&lower[..lower.len() - 1], "System.Int64")
    } else if lower.ends_with('u') {
        (&lower[..lower.len() - 1], "System.UInt32")
    } else {
        (lower.as_str(), "System.Int32")
    };
    let parsed = if let Some(hex) = digits.strip_prefix("0x") {
        u128::from_str_radix(hex, 16).ok()
    } else if let Some(binary) = digits.strip_prefix("0b") {
        u128::from_str_radix(binary, 2).ok()
    } else {
        digits.parse::<u128>().ok()
    };
    let Some(parsed) = parsed else {
        return CSharpLocalTypeEvidence::Unknown;
    };
    let in_range = match ty {
        "System.Int32" => parsed <= i32::MAX as u128,
        "System.UInt32" => parsed <= u32::MAX as u128,
        "System.Int64" => parsed <= i64::MAX as u128,
        "System.UInt64" => parsed <= u64::MAX as u128,
        _ => false,
    };
    if in_range {
        CSharpLocalTypeEvidence::Exact(ty.to_string())
    } else {
        CSharpLocalTypeEvidence::Unknown
    }
}


fn csharp_argument_type_evidence(
    expression: tree_sitter::Node,
    source: &[u8],
    field_types: &HashMap<String, String>,
) -> CSharpLocalTypeEvidence {
    match expression.kind() {
        "integer_literal" => csharp_integer_literal_evidence(node_text(expression, source)),
        "string_literal" | "verbatim_string_literal" | "raw_string_literal" => {
            CSharpLocalTypeEvidence::Exact("System.String".to_string())
        }
        "character_literal" => CSharpLocalTypeEvidence::Exact("System.Char".to_string()),
        "boolean_literal" => CSharpLocalTypeEvidence::Exact("System.Boolean".to_string()),
        "null_literal" => CSharpLocalTypeEvidence::NullLiteral,
        "identifier" => field_types.get(node_text(expression, source).trim())
            .map(|ty| type_evidence_from_text(ty))
            .unwrap_or_default(),
        "object_creation_expression" => find_child_by_field(expression, "type")
            .map(|ty| type_evidence_from_text(node_text(ty, source)))
            .unwrap_or_default(),
        "cast_expression" => find_child_by_field(expression, "type")
            .map(|ty| type_evidence_from_text(node_text(ty, source)))
            .unwrap_or_default(),
        "parenthesized_expression" => expression.named_child(0)
            .map(|value| csharp_argument_type_evidence(value, source, field_types))
            .unwrap_or_default(),
        _ => CSharpLocalTypeEvidence::Unknown,
    }
}

fn extract_invocation(
    node: tree_sitter::Node,
    source: &[u8],
    class_name: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
) -> Option<CallSite> {
    let expr = node.child(0)?;
    let line = node.start_position().row as u32 + 1;

    match expr.kind() {
        "identifier" => {
            let method_name = node_text(expr, source).to_string();
            Some(CallSite { method_name, receiver_type: None, line, call_kind: Default::default(), receiver_is_generic: false })
        }
        "member_access_expression" => {
            extract_member_access_call(expr, source, class_name, field_types, base_types)
        }
        "conditional_access_expression" => {
            extract_conditional_access_call(expr, source, class_name, field_types, base_types)
        }
        "generic_name" => {
            let name_node = find_child_by_field(expr, "name")
                .or_else(|| expr.child(0));
            let method_name = name_node.map(|n| node_text(n, source)).unwrap_or("");
            if !method_name.is_empty() {
                Some(CallSite { method_name: method_name.to_string(), receiver_type: None, line, call_kind: Default::default(), receiver_is_generic: false })
            } else {
                None
            }
        }
        _ => None,
    }
}

fn extract_member_access_call(
    node: tree_sitter::Node,
    source: &[u8],
    class_name: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
) -> Option<CallSite> {
    let name_node = find_child_by_field(node, "name")?;
    let method_name = extract_method_name_from_name_node(name_node, source);
    let line = name_node.start_position().row as u32 + 1;

    let receiver_node = find_child_by_field(node, "expression")
        .or_else(|| node.child(0))?;
    let receiver_type = resolve_receiver_type(receiver_node, source, class_name, field_types, base_types);
    let receiver_is_generic = receiver_type.as_deref()
        .is_some_and(|type_name| csharp_type_owner_name(type_name).1);

    Some(CallSite { method_name, receiver_type, line, call_kind: Default::default(), receiver_is_generic })
}

fn extract_conditional_access_call(
    node: tree_sitter::Node,
    source: &[u8],
    class_name: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
) -> Option<CallSite> {
    let receiver_node = node.child(0)?;

    let mut binding = None;
    for i in 0..node.child_count() {
        let child = node.child(i).unwrap();
        if child.kind() == "member_binding_expression" {
            binding = Some(child);
            break;
        }
    }

    let binding = binding?;
    let name_node = find_child_by_field(binding, "name")
        .or_else(|| binding.child(binding.child_count().saturating_sub(1)))?;
    let method_name = extract_method_name_from_name_node(name_node, source);
    let line = name_node.start_position().row as u32 + 1;

    let receiver_type = resolve_receiver_type(receiver_node, source, class_name, field_types, base_types);
    let receiver_is_generic = receiver_type.as_deref()
        .is_some_and(|type_name| csharp_type_owner_name(type_name).1);

    Some(CallSite { method_name, receiver_type, line, call_kind: Default::default(), receiver_is_generic })
}

/// Extract the method name from a name node, handling `generic_name` by stripping
/// type arguments. For `generic_name` nodes (e.g., `Method<T>`), returns just the
/// identifier (`Method`). For other nodes (e.g., `identifier`), returns the full text.
fn extract_method_name_from_name_node(name_node: tree_sitter::Node, source: &[u8]) -> String {
    if name_node.kind() == "generic_name" {
        // generic_name: child(0) = identifier, child(1) = type_argument_list
        if let Some(id_node) = name_node.child(0)
            && id_node.kind() == "identifier" {
                return node_text(id_node, source).to_string();
            }
        // Fallback: strip everything from '<' onwards
        let text = node_text(name_node, source);
        text.split('<').next().unwrap_or(text).to_string()
    } else {
        node_text(name_node, source).to_string()
    }
}

fn extract_object_creation(
    node: tree_sitter::Node,
    source: &[u8],
) -> Option<CallSite> {
    let type_node = find_child_by_field(node, "type")?;
    let type_text = canonical_csharp_type(node_text(type_node, source));
    let (owner, owner_is_generic) = csharp_type_owner_name(&type_text);
    let type_name = owner.rsplit('.').next().unwrap_or(&owner).trim();

    if type_name.is_empty() { return None; }

    Some(CallSite {
        method_name: type_name.to_string(),
        receiver_type: Some(type_text),
        line: type_node.start_position().row as u32 + 1,
        call_kind: CallSiteKind::Constructor,
        receiver_is_generic: owner_is_generic,
    })
}

fn resolve_known_receiver_type(
    receiver: tree_sitter::Node,
    source: &[u8],
    class_name: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
) -> Option<String> {
    match receiver.kind() {
        "identifier" => {
            let name = node_text(receiver, source).trim();
            if name != "this" && name != "base" {
                return field_types.get(name).cloned();
            }
        }
        "member_access_expression" => {
            let name = find_child_by_field(receiver, "name")?;
            return field_types.get(node_text(name, source).trim()).cloned();
        }
        _ => {}
    }

    resolve_receiver_type(receiver, source, class_name, field_types, base_types)
}

fn resolve_matching_receiver_types(
    left: tree_sitter::Node,
    right: tree_sitter::Node,
    source: &[u8],
    class_name: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
) -> Option<String> {
    let left_type =
        resolve_known_receiver_type(left, source, class_name, field_types, base_types)?;
    let right_type =
        resolve_known_receiver_type(right, source, class_name, field_types, base_types)?;

    left_type
        .eq_ignore_ascii_case(&right_type)
        .then_some(left_type)
}

fn has_direct_child_kind(node: tree_sitter::Node, kind: &str) -> bool {
    (0..node.child_count())
        .any(|index| node.child(index).is_some_and(|child| child.kind() == kind))
}

fn resolve_receiver_type(
    receiver: tree_sitter::Node,
    source: &[u8],
    class_name: &str,
    field_types: &HashMap<String, String>,
    base_types: &[String],
) -> Option<String> {
    let text = node_text(receiver, source);
    match receiver.kind() {
        "identifier" => {
            let name = text.trim();
            match name {
                "this" => Some(class_name.to_string()),
                "base" => base_types.first().map(|bt| bt.split('<').next().unwrap_or(bt).to_string()),
                _ => {
                    if let Some(type_name) = field_types.get(name) {
                        Some(type_name.clone())
                    } else {
                        // Preserve receiver name regardless of case (e.g., "dbSession", "UserService")
                        Some(name.to_string())
                    }
                }
            }
        }
        "this_expression" => Some(class_name.to_string()),
        "base_expression" => base_types.first().map(|bt| bt.split('<').next().unwrap_or(bt).to_string()),
        // A type, not a value: `string.Join()` or `Cache<int>.Create()`.
        "predefined_type" | "generic_name" => text.split('<').next()
            .map(|name| name.trim().trim_start_matches('@').to_string()),
        "object_creation_expression" => extract_csharp_type_from_new_expr(receiver, source),
        "parenthesized_expression" => receiver.named_child(0).and_then(|inner| {
            resolve_known_receiver_type(inner, source, class_name, field_types, base_types)
        }),
        "conditional_expression" => {
            let consequence = find_child_by_field(receiver, "consequence")?;
            let alternative = find_child_by_field(receiver, "alternative")?;
            resolve_matching_receiver_types(
                consequence,
                alternative,
                source,
                class_name,
                field_types,
                base_types,
            )
        }
        "binary_expression" if has_direct_child_kind(receiver, "??") => {
            let left = find_child_by_field(receiver, "left")?;
            let right = find_child_by_field(receiver, "right")?;
            resolve_matching_receiver_types(
                left,
                right,
                source,
                class_name,
                field_types,
                base_types,
            )
        }
        "member_access_expression" => {
            // Chained property access: _context.RuntimeContext.UtteranceIndexBuilder
            // Extract the LAST member name as the receiver type.
            // This handles patterns like: field.Property.Type.Method()
            // where we want "Type" as the receiver.
            let name_node = find_child_by_field(receiver, "name");
            if let Some(name) = name_node {
                let name_text = node_text(name, source).trim();
                // If the last segment is a known field/property, resolve its type
                if let Some(type_name) = field_types.get(name_text) {
                    return Some(type_name.clone());
                }
                // If starts with uppercase, treat as type name (PascalCase convention)
                if !name_text.is_empty() && name_text.chars().next().is_some_and(|c| c.is_uppercase()) {
                    return Some(name_text.to_string());
                }
            }
            // Fallback: try to resolve the leftmost identifier through field_types
            let expr_node = find_child_by_field(receiver, "expression")
                .or_else(|| receiver.child(0));
            if let Some(expr) = expr_node {
                return resolve_receiver_type(expr, source, class_name, field_types, base_types);
            }
            None
        }
        _ => {
            let trimmed = text.trim();
            if trimmed == "this" {
                Some(class_name.to_string())
            } else if trimmed == "base" {
                base_types.first().map(|bt| bt.split('<').next().unwrap_or(bt).to_string())
            } else {
                None
            }
        }
    }
}

// ─── AST walking ────────────────────────────────────────────────────

/// Walk AST collecting definitions AND method/constructor nodes for call extraction.
#[allow(clippy::too_many_arguments)]
fn walk_csharp_node_collecting<'a>(
    node: tree_sitter::Node<'a>,
    source: &[u8],
    file_id: u32,
    parent_name: Option<&str>,
    defs: &mut Vec<DefinitionEntry>,
    method_nodes: &mut Vec<(usize, tree_sitter::Node<'a>)>,
    semantics: &mut CSharpFileContribution,
    depth: usize,
) {
    // Depth-guard tripwire (MINOR-11): protect against pathological AST
    // (auto-generated nested types, deeply nested namespaces). Matches the
    // pattern used in walk_xml_node, parser_rust::walk_rust_node and
    // parser_typescript::walk_typescript_node_collecting.
    if depth > MAX_AST_RECURSION_DEPTH {
        warn_ast_depth_exceeded("csharp", node);
        return;
    }
    let kind = node.kind();

    match kind {
        "class_declaration" | "interface_declaration" | "struct_declaration"
        | "enum_declaration" | "record_declaration" => {
            if let Some(def) = extract_csharp_type_def(node, source, file_id, parent_name) {
                let name = def.name.clone();
                defs.push(def);
                for i in 0..node.child_count() {
                    let child = node.child(i).unwrap();
                    match child.kind() {
                        "declaration_list" | "enum_member_declaration_list" => {
                            walk_csharp_node_collecting(child, source, file_id, Some(&name), defs, method_nodes, semantics, depth + 1);
                        }
                        _ => {}
                    }
                }
                return;
            }
        }
        "method_declaration" => {
            if let Some(def) = extract_csharp_method_def(node, source, file_id, parent_name) {
                let idx = defs.len();
                defs.push(def);
                method_nodes.push((idx, node));
                return;
            }
        }
        "constructor_declaration" => {
            if let Some(def) = extract_csharp_constructor_def(node, source, file_id, parent_name) {
                let idx = defs.len();
                defs.push(def);
                method_nodes.push((idx, node));
                return;
            }
        }
        "property_declaration" => {
            if let Some(def) = extract_csharp_property_def(node, source, file_id, parent_name) {
                let idx = defs.len();
                defs.push(def);
                // Expression body properties (e.g. `public string Name => expr;`)
                // have an arrow_expression_clause that may contain call sites.
                if find_child_by_kind(node, "arrow_expression_clause").is_some() {
                    method_nodes.push((idx, node));
                }
                return;
            }
        }
        "field_declaration" => {
            let start = defs.len();
            extract_csharp_field_defs(node, source, file_id, parent_name, defs);
            if plain_partial_class(node, source)
                && let Some(owner) = qualified_parent_for_node(node, source)
            {
                for (index, field) in defs.iter().enumerate().skip(start) {
                    let ty = field.signature.as_deref().and_then(parse_field_signature).map(|(ty, _)| ty);
                    semantics.partial_fields.push((index, owner.clone(), ty));
                }
            }
            return;
        }
        "delegate_declaration" => {
            if let Some(def) = extract_csharp_delegate_def(node, source, file_id, parent_name) {
                defs.push(def);
                return;
            }
        }
        "event_declaration" | "event_field_declaration" => {
            if let Some(def) = extract_csharp_event_def(node, source, file_id, parent_name) {
                defs.push(def);
                return;
            }
        }
        "enum_member_declaration" => {
            if let Some(def) = extract_csharp_enum_member(node, source, file_id, parent_name) {
                defs.push(def);
                return;
            }
        }
        _ => {}
    }

    for i in 0..node.child_count() {
        walk_csharp_node_collecting(node.child(i).unwrap(), source, file_id, parent_name, defs, method_nodes, semantics, depth + 1);
    }
}

// Qualified callable names don't encode generic arity or distinguish file-local types.
fn plain_partial_class(member: tree_sitter::Node, source: &[u8]) -> bool {
    let Some(class) = member.parent().and_then(|body| body.parent()) else { return false };
    if class.kind() != "class_declaration"
        || class.parent().is_some_and(|body| body.kind() == "declaration_list"
            && body.parent().is_some_and(|outer| outer.kind() != "namespace_declaration"))
    {
        return false;
    }
    let mut partial = false;
    let mut cursor = class.walk();
    for child in class.named_children(&mut cursor) {
        match child.kind() {
            "modifier" => match node_text(child, source) {
                "partial" => partial = true,
                "file" => return false,
                _ => {}
            },
            "type_parameter_list" | "parameter_list" => return false,
            "identifier" if !partial => return false,
            _ => {}
        }
    }
    partial
}

fn collect_partial_receivers(
    method: tree_sitter::Node,
    source: &[u8],
    shapes: &[CSharpLocalCallSiteShape],
    semantics: &mut CSharpFileContribution,
) {
    let mut bindings = None;
    for shape in shapes {
        if !matches!(shape.receiver, CSharpLocalTypeEvidence::Unknown) { continue; }
        let Some(invocation) = method.descendant_for_byte_range(
            shape.source_start as usize, shape.source_end as usize,
        ) else { continue };
        if invocation.kind() != "invocation_expression" { continue; }
        let Some(access) = invocation.child(0) else { continue };
        if !matches!(access.kind(), "member_access_expression" | "conditional_access_expression") {
            continue;
        }
        let Some(receiver) = find_child_by_field(access, "expression").or_else(|| access.child(0))
            .filter(|node| node.kind() == "identifier") else { continue };
        let name = node_text(receiver, source).trim_start_matches('@');
        let shadowed = bindings.get_or_insert_with(|| local_binding_names(method, source)).contains(name);
        semantics.partial_receivers.insert((shape.source_start, shape.source_end), shadowed);
    }
}

// Even an untyped local, pattern or lambda parameter can hide a field. Conservatively
// decline the binding throughout that method rather than guessing its lexical scope.
fn local_binding_names<'a>(method: tree_sitter::Node, source: &'a [u8]) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    let mut cursor = method.walk();
    loop {
        let node = cursor.node();
        let binding = node.kind() == "implicit_parameter" || (node.kind() == "identifier"
            && node.parent().is_some_and(|parent| match parent.kind() {
                "parameter" | "parameter_list" | "variable_declarator" | "declaration_expression"
                | "declaration_pattern" | "var_pattern" | "recursive_pattern" | "tuple_pattern"
                | "catch_declaration" | "from_clause"
                | "type_parameter" => cursor.field_name() == Some("name"),
                "foreach_statement" => cursor.field_name() == Some("left"),
                "query_expression" | "join_into_clause" | "parenthesized_variable_designation" => true,
                // tree-sitter-c-sharp 0.23 also parses `pair is var (x, _)` as
                // an invocation of the is-expression, with x as an argument.
                "argument" => {
                    let mut list = parent.parent();
                    while let Some(tuple) = list.filter(|n| n.kind() == "tuple_expression") {
                        list = tuple.parent().and_then(|argument| argument.parent());
                    }
                    list.and_then(|n| n.parent())
                        .and_then(|invocation| invocation.child_by_field_name("function"))
                        .is_some_and(|function| function.kind() == "is_expression")
                }
                "let_clause" | "join_clause" => {
                    let mut children = parent.walk();
                    parent.named_children(&mut children)
                        .find(|child| !child.is_extra() && parent.child_by_field_name("type") != Some(*child))
                        == Some(node)
                }
                _ => false,
            }));
        if binding {
            names.insert(node_text(node, source).trim_start_matches('@'));
        }
        if cursor.goto_first_child() { continue; }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() { return names; }
        }
    }
}

// ─── Definition extraction helpers ──────────────────────────────────

fn extract_modifiers(node: tree_sitter::Node, source: &[u8]) -> Vec<String> {
    let mut modifiers = Vec::new();
    for i in 0..node.child_count() {
        let child = node.child(i).unwrap();
        if child.kind() == "modifier" || child.kind().ends_with("_modifier") {
            modifiers.push(node_text(child, source).to_string());
        }
        match child.kind() {
            "public" | "private" | "protected" | "internal" | "static" | "readonly"
            | "sealed" | "abstract" | "virtual" | "override" | "async" | "partial"
            | "new" | "extern" | "unsafe" | "volatile" | "const" => {
                modifiers.push(node_text(child, source).to_string());
            }
            _ => {}
        }
    }
    modifiers
}

fn extract_attributes(node: tree_sitter::Node, source: &[u8]) -> Vec<String> {
    let mut attributes = Vec::new();
    for i in 0..node.child_count() {
        let child = node.child(i).unwrap();
        if child.kind() == "attribute_list" {
            for j in 0..child.child_count() {
                let attr = child.child(j).unwrap();
                if attr.kind() == "attribute" {
                    attributes.push(node_text(attr, source).to_string());
                }
            }
        }
    }
    attributes
}

fn extract_base_types(node: tree_sitter::Node, source: &[u8]) -> Vec<String> {
    let mut base_types = Vec::new();
    if let Some(base_list) = find_child_by_kind(node, "base_list") {
        for i in 0..base_list.child_count() {
            let child = base_list.child(i).unwrap();
            // `Base(value)` names the type `Base`: a record keeps both parts in one
            // node, a class has a separate node for the arguments.
            let base_type = match child.kind() {
                "primary_constructor_base_type" => find_child_by_field(child, "type"),
                "argument_list" => None,
                _ => child.is_named().then_some(child),
            };
            if let Some(base_type) = base_type {
                base_types.push(node_text(base_type, source).to_string());
            }
        }
    }
    base_types
}

fn extract_csharp_type_def(
    node: tree_sitter::Node, source: &[u8], file_id: u32, parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let kind = match node.kind() {
        "class_declaration" => DefinitionKind::Class,
        "interface_declaration" => DefinitionKind::Interface,
        "struct_declaration" => DefinitionKind::Struct,
        "enum_declaration" => DefinitionKind::Enum,
        "record_declaration" => DefinitionKind::Record,
        _ => return None,
    };
    let modifiers = extract_modifiers(node, source);
    let attributes = extract_attributes(node, source);
    let base_types = extract_base_types(node, source);
    let sig = build_type_signature(node, source);
    Some(DefinitionEntry {
        file_id, name, kind,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig), modifiers, attributes, base_types,
    })
}

fn build_type_signature(node: tree_sitter::Node, source: &[u8]) -> String {
    let start = node.start_byte();
    let mut end = node.end_byte();
    for i in 0..node.child_count() {
        let child = node.child(i).unwrap();
        if child.kind() == "declaration_list" || child.kind() == "{" {
            end = child.start_byte();
            break;
        }
    }
    // PARSE-007: lossy decode keeps multi-byte identifiers (Cyrillic / CJK)
    // legible instead of silently substituting an empty signature.
    let text = String::from_utf8_lossy(&source[start..end]);
    let text = csharp_source_without_comments(&text);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_csharp_method_def(
    node: tree_sitter::Node, source: &[u8], file_id: u32, parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let modifiers = extract_modifiers(node, source);
    let attributes = extract_attributes(node, source);
    let sig = build_method_signature(node, source);
    Some(DefinitionEntry {
        file_id, name, kind: DefinitionKind::Method,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig), modifiers, attributes, base_types: Vec::new(),
    })
}

fn build_method_signature(node: tree_sitter::Node, source: &[u8]) -> String {
    let start = node.start_byte();
    let mut end = node.end_byte();
    for i in 0..node.child_count() {
        let child = node.child(i).unwrap();
        if child.kind() == "block" || child.kind() == "arrow_expression_clause" || child.kind() == ";" {
            end = child.start_byte();
            break;
        }
    }
    // PARSE-007: lossy decode keeps multi-byte identifiers (Cyrillic / CJK)
    // legible instead of silently substituting an empty signature.
    let text = String::from_utf8_lossy(&source[start..end]);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_csharp_constructor_def(
    node: tree_sitter::Node, source: &[u8], file_id: u32, parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let modifiers = extract_modifiers(node, source);
    let attributes = extract_attributes(node, source);
    let sig = build_method_signature(node, source);
    Some(DefinitionEntry {
        file_id, name, kind: DefinitionKind::Constructor,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig), modifiers, attributes, base_types: Vec::new(),
    })
}

fn extract_csharp_property_def(
    node: tree_sitter::Node, source: &[u8], file_id: u32, parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let modifiers = extract_modifiers(node, source);
    let attributes = extract_attributes(node, source);
    let type_node = find_child_by_field(node, "type");
    let type_str = type_node.map(|n| node_text(n, source)).unwrap_or("");
    let sig = format!("{} {}", type_str, name);
    Some(DefinitionEntry {
        file_id, name, kind: DefinitionKind::Property,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig.trim().to_string()), modifiers, attributes, base_types: Vec::new(),
    })
}

fn extract_csharp_field_defs(
    node: tree_sitter::Node, source: &[u8], file_id: u32, parent_name: Option<&str>,
    defs: &mut Vec<DefinitionEntry>,
) {
    let modifiers = extract_modifiers(node, source);
    let attributes = extract_attributes(node, source);
    if let Some(var_decl) = find_child_by_kind(node, "variable_declaration") {
        let type_node = find_child_by_field(var_decl, "type");
        let type_str = type_node.map(|n| node_text(n, source)).unwrap_or("");
        for i in 0..var_decl.child_count() {
            let child = var_decl.child(i).unwrap();
            if child.kind() == "variable_declarator"
                && let Some(name_node) = find_child_by_field(child, "name") {
                    let name = node_text(name_node, source).to_string();
                    let sig = format!("{} {}", type_str, name);
                    defs.push(DefinitionEntry {
                        file_id, name, kind: DefinitionKind::Field,
                        line_start: node.start_position().row as u32 + 1,
                        line_end: node.end_position().row as u32 + 1,
                        parent: parent_name.map(|s| s.to_string()),
                        signature: Some(sig.trim().to_string()),
                        modifiers: modifiers.clone(), attributes: attributes.clone(),
                        base_types: Vec::new(),
                    });
                }
        }
    }
}

fn extract_csharp_delegate_def(
    node: tree_sitter::Node, source: &[u8], file_id: u32, parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let modifiers = extract_modifiers(node, source);
    let attributes = extract_attributes(node, source);
    let sig_text = node_text(node, source);
    let sig = sig_text.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(DefinitionEntry {
        file_id, name, kind: DefinitionKind::Delegate,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig), modifiers, attributes, base_types: Vec::new(),
    })
}

fn extract_csharp_event_def(
    node: tree_sitter::Node, source: &[u8], file_id: u32, parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name = if let Some(name_node) = find_child_by_field(node, "name") {
        node_text(name_node, source).to_string()
    } else {
        let var_decl = find_child_by_kind(node, "variable_declaration")?;
        let declarator = find_child_by_kind(var_decl, "variable_declarator")?;
        let name = find_child_by_field(declarator, "name")?;
        node_text(name, source).to_string()
    };
    let modifiers = extract_modifiers(node, source);
    let attributes = extract_attributes(node, source);
    Some(DefinitionEntry {
        file_id, name, kind: DefinitionKind::Event,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: None, modifiers, attributes, base_types: Vec::new(),
    })
}

// ─── Local variable type extraction ─────────────────────────────────

/// Extracts type annotations from local variable declarations in a C# method body.
/// Handles two patterns:
/// 1. Explicit type: `UserResult result = ...`
/// 2. Constructor inference: `var result = new UserResult(...)`
fn extract_csharp_local_var_types(
    body_node: tree_sitter::Node,
    source: &[u8],
    method_return_types: &HashMap<String, String>,
) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    collect_csharp_local_var_types(body_node, source, &mut vars, method_return_types);
    vars
}

fn collect_csharp_local_var_types(
    node: tree_sitter::Node,
    source: &[u8],
    vars: &mut HashMap<String, String>,
    method_return_types: &HashMap<String, String>,
) {
    match node.kind() {
        "local_declaration_statement" => {
            if let Some(var_decl) = find_child_by_kind(node, "variable_declaration") {
                extract_csharp_var_declaration_types(var_decl, source, vars, method_return_types);
            }
        }
        // Pattern matching: if (obj is TypeName varName) { ... }
        // Also handles switch case patterns: case TypeName varName:
        // AST: declaration_pattern → [identifier(type), identifier(name)]
        "declaration_pattern" => {
            let type_node = node.child(0);
            let name_node = node.child(1);
            if let (Some(t), Some(n)) = (type_node, name_node) {
                let type_name = node_text(t, source).trim().to_string();
                let var_name = node_text(n, source).trim().to_string();
                if !type_name.is_empty() && !var_name.is_empty()
                    && type_name.chars().next().is_some_and(|c| c.is_uppercase())
                {
                    vars.insert(var_name, type_name);
                }
            }
        }
        // Don't recurse into nested methods/lambdas
        "local_function_statement" | "lambda_expression"
        | "anonymous_method_expression" => return,
        _ => {}
    }

    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            collect_csharp_local_var_types(child, source, vars, method_return_types);
        }
    }
}

fn extract_csharp_var_declaration_types(
    var_decl: tree_sitter::Node,
    source: &[u8],
    vars: &mut HashMap<String, String>,
    method_return_types: &HashMap<String, String>,
) {
    // Get the type node — first child of variable_declaration
    let type_node = match var_decl.child(0) {
        Some(n) => n,
        None => return,
    };
    let type_text = node_text(type_node, source).trim().to_string();

    let is_var_or_dynamic = type_text == "var" || type_text == "dynamic";

    let explicit_type = if !is_var_or_dynamic {
        normalize_csharp_declared_type(&type_text)
    } else {
        None
    };

    // Iterate over variable_declarator children
    for i in 0..var_decl.child_count() {
        if let Some(child) = var_decl.child(i)
            && child.kind() == "variable_declarator" {
                // Get variable name — try field "name" first, then first child
                let name_node = find_child_by_field(child, "name")
                    .or_else(|| child.child(0));
                if let Some(name_n) = name_node
                    && name_n.kind() == "identifier" {
                        let name = node_text(name_n, source).trim().to_string();
                        if name.is_empty() { continue; }

                        if let Some(ref type_name) = explicit_type {
                            // Path 1: explicit type
                            vars.insert(name, type_name.clone());
                        } else if is_var_or_dynamic {
                            // Path 2a: try to infer from new expression
                            // Try equals_value_clause first, then direct child (tree-sitter C# 0.23
                            // puts object_creation_expression as a direct child of variable_declarator)
                            let mut inferred_type = find_child_by_kind(child, "equals_value_clause")
                                .and_then(|eq| extract_csharp_type_from_new_expr(eq, source))
                                .or_else(|| extract_csharp_type_from_new_expr(child, source));

                            // Path 2b: var x = (TypeName)expr → extract type from cast_expression
                            // AST: cast_expression -> child(0)="(", child(1)=type, child(2)=")", child(3)=expr
                            if inferred_type.is_none() {
                                inferred_type = find_descendant_by_kind(child, "cast_expression")
                                    .and_then(|cast| cast.child(1))
                                    .map(|type_node| node_text(type_node, source).trim().to_string())
                                    .filter(|t| !t.is_empty() && t.chars().next().is_some_and(|c| c.is_uppercase()));
                            }

                            // Path 2c: var x = expr as TypeName
                            // AST: as_expression -> child(0)=expr, child(1)="as", child(2)=type
                            if inferred_type.is_none() {
                                inferred_type = find_descendant_by_kind(child, "as_expression")
                                    .and_then(|as_expr| as_expr.child(2))
                                    .map(|type_node| node_text(type_node, source).trim().to_string())
                                    .filter(|t| !t.is_empty() && t.chars().next().is_some_and(|c| c.is_uppercase()));
                            }

                            // Path 2d: var x = MethodCall() or var x = this.MethodCall()
                            // Path 2d+: var x = await MethodCall() → unwrap Task<T> to T
                            // Look up the return type of the method in the current class
                            if inferred_type.is_none() {
                                let has_await = find_descendant_by_kind(child, "await_expression").is_some();
                                inferred_type = find_descendant_by_kind(child, "invocation_expression")
                                    .and_then(|inv| extract_simple_method_name_from_invocation(inv, source))
                                    .and_then(|method_name| method_return_types.get(&method_name))
                                    .map(|return_type| {
                                        if has_await {
                                            unwrap_task_type(return_type)
                                        } else {
                                            return_type.clone()
                                        }
                                    })
                                    .filter(|t| !t.is_empty() && t.chars().next().is_some_and(|c| c.is_uppercase()));
                            }

                            if let Some(t) = inferred_type {
                                vars.insert(name, t);
                            }
                        }
                    }
            }
    }
}

fn normalize_csharp_declared_type(type_text: &str) -> Option<String> {
    let type_name = canonical_csharp_type(type_text);
    let (owner, _) = csharp_type_owner_name(&type_name);
    let base = owner.rsplit('.').next().unwrap_or(&owner).trim();
    if !base.is_empty() && base.chars().next().is_some_and(|c| c.is_uppercase()) {
        Some(type_name)
    } else {
        None
    }
}

/// Extracts the type name from a C# object creation expression.
/// Handles: `new Foo()`, `new Foo<T>()`, `new ns.Foo(args)`
fn extract_csharp_type_from_new_expr(
    node: tree_sitter::Node,
    source: &[u8],
) -> Option<String> {
    // Look for object_creation_expression (C# equivalent of TS new_expression)
    let new_expr = if node.kind() == "object_creation_expression" {
        Some(node)
    } else {
        find_descendant_by_kind(node, "object_creation_expression")
    };

    let new_expr = new_expr?;

    // In C# tree-sitter, object_creation_expression: child(0) = "new", child(1) = type
    let type_node = new_expr.child(1)?;
    normalize_csharp_declared_type(node_text(type_node, source))
}

/// Extract the method name from an invocation_expression, but only for simple
/// calls (same-class methods). Returns None for cross-class calls via fields.
///
/// Supported patterns:
///   - `GetDataStream()`         → Some("GetDataStream")
///   - `this.GetDataStream()`    → Some("GetDataStream")
///   - `_service.GetData()`      → None (cross-class, field receiver)
///   - `SomeClass.StaticMethod()`→ None (cross-class, static)
///   - `a.b.c.Method()`         → None (cross-class, chained)
fn extract_simple_method_name_from_invocation(
    invocation: tree_sitter::Node,
    source: &[u8],
) -> Option<String> {
    let expr = invocation.child(0)?;

    match expr.kind() {
        // Simple call: GetDataStream()
        "identifier" => {
            let name = node_text(expr, source).trim();
            if !name.is_empty() {
                Some(name.to_string())
            } else {
                None
            }
        }
        // Bare generic call: GetDataStream<T>()
        "generic_name" => {
            let name = extract_method_name_from_name_node(expr, source);
            if !name.is_empty() {
                Some(name)
            } else {
                None
            }
        }
        // Member access: this.GetDataStream() or _field.Method()
        "member_access_expression" => {
            let receiver_node = find_child_by_field(expr, "expression")
                .or_else(|| expr.child(0))?;
            // Only resolve if receiver is `this`
            let receiver_text = node_text(receiver_node, source).trim();
            if receiver_text == "this" || receiver_node.kind() == "this_expression" {
                let name_node = find_child_by_field(expr, "name")?;
                let method_name = extract_method_name_from_name_node(name_node, source);
                if !method_name.is_empty() {
                    Some(method_name)
                } else {
                    None
                }
            } else {
                // Cross-class call (_field.Method(), ClassName.Method()) — skip
                None
            }
        }
        _ => None,
    }
}

// ─── Task<T> unwrapping for await expressions ───────────────────────

/// Unwraps `Task<T>` and `ValueTask<T>` to their inner type `T`.
/// - `"Task<HttpResponseMessage>"` → `"HttpResponseMessage"`
/// - `"ValueTask<Stream>"` → `"Stream"`
/// - `"Task<List<User>>"` → `"List<User>"` (nested generics preserved)
/// - `"Task"` (no generic) → `"Task"` (unchanged, no inner type)
/// - `"Stream"` (not a Task) → `"Stream"` (unchanged)
/// - `"Task<>"` (edge case) → `"Task<>"` (unchanged)
pub(crate) fn unwrap_task_type(type_name: &str) -> String {
    let prefix_len = if type_name.starts_with("Task<") {
        5
    } else if type_name.starts_with("ValueTask<") {
        10
    } else {
        return type_name.to_string(); // not a Task type, return as-is
    };

    // Must end with '>'
    if !type_name.ends_with('>') {
        return type_name.to_string();
    }

    // Extract inner type: Task<HttpResponseMessage> → HttpResponseMessage
    let inner = &type_name[prefix_len..type_name.len() - 1];
    if inner.is_empty() {
        return type_name.to_string(); // Task<> edge case
    }
    inner.to_string()
}

// ─── Code stats computation ─────────────────────────────────────────

fn compute_code_stats_csharp(
    method_node: tree_sitter::Node,
    _source: &[u8],
) -> CodeStats {
    let mut stats = CodeStats {
        cyclomatic_complexity: 1, // base complexity
        param_count: count_parameters_csharp(method_node),
        ..Default::default()
    };

    // Find body node
    let body = find_child_by_kind(method_node, "block")
        .or_else(|| find_child_by_kind(method_node, "arrow_expression_clause"));

    if let Some(body_node) = body {
        walk_code_stats(body_node, &[], 0, 0, &mut stats, &CSHARP_CODE_STATS_CONFIG);
    }

    // callCount is filled separately from method_calls after invocations walk
    stats
}

pub(crate) fn count_parameters_csharp(method_node: tree_sitter::Node) -> u8 {
    let count = find_child_by_kind(method_node, "parameter_list")
        .map(count_named_children)
        .unwrap_or(0);
    super::tree_sitter_utils::saturate_count_to_u8(count, "csharp_parameter_list")
}

// walk_code_stats_csharp removed — replaced by unified walk_code_stats() in tree_sitter_utils.rs
// with CSHARP_CODE_STATS_CONFIG.

fn extract_csharp_enum_member(
    node: tree_sitter::Node, source: &[u8], file_id: u32, parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    Some(DefinitionEntry {
        file_id, name, kind: DefinitionKind::EnumMember,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: None, modifiers: Vec::new(), attributes: Vec::new(), base_types: Vec::new(),
    })
}