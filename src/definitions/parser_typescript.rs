//! TypeScript AST parser using tree-sitter: extracts definitions and call sites.

use std::collections::{BTreeMap, HashMap};
use sha2::{Digest, Sha256};

use super::types::*;
use super::typescript_modules::{
    AngularRootEvidence, AngularRootFact, AngularRootTarget, ExportFact, ExportTarget, ImportFact,
    ImportKind, ModuleFacts, TsInvocationShape,
    TsOverloadGroup, TsOverloadSignature, TsSymbolFacts,
};
use super::tree_sitter_utils::{find_child_by_kind, find_descendant_by_kind, find_child_by_field, count_named_children, walk_code_stats, warn_ast_depth_exceeded_at, MAX_PARSE_SOURCE_BYTES, PARSE_TIMEOUT_MICROS, TYPESCRIPT_CODE_STATS_CONFIG};

const MAX_TYPESCRIPT_AST_RECURSION_DEPTH: usize = 256;

// ─── Main entry point ───────────────────────────────────────────────

pub(crate) fn parse_typescript_definitions_with_components(
    parser: &mut tree_sitter::Parser,
    source: &str,
    file_id: u32,
) -> TypeScriptParseResult {
    parse_typescript_definitions_impl(parser, source, file_id)
}

fn parse_typescript_definitions_impl(
    parser: &mut tree_sitter::Parser,
    source: &str,
    file_id: u32,
) -> TypeScriptParseResult {
    // PARSE-002: skip oversized sources before tree-sitter allocates ~10× RAM.
    if source.len() > MAX_PARSE_SOURCE_BYTES {
        tracing::warn!(
            target: "xray::parse",
            file_id = file_id,
            size = source.len(),
            limit = MAX_PARSE_SOURCE_BYTES,
            "skipping oversized TypeScript source"
        );
        return ((Vec::new(), Vec::new(), Vec::new()), Vec::new(), ModuleFacts::default());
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
                "tree-sitter TS parse returned None (timeout or grammar error)"
            );
            return ((Vec::new(), Vec::new(), Vec::new()), Vec::new(), ModuleFacts::default());
        }
    };

    let mut defs = Vec::new();
    let mut method_nodes: Vec<(usize, tree_sitter::Node)> = Vec::new();
    let mut facts = ModuleFacts::default();
    let mut angular_components = Vec::new();
    walk_typescript_node_collecting(
        tree.root_node(),
        source,
        file_id,
        None,
        (&mut defs, &mut method_nodes, &mut facts),
        Some(&mut angular_components),
        0,
    );

    let lexical_model = build_ts_lexical_model(tree.root_node(), source);
    let mut definition_by_callable_node: HashMap<usize, usize> = method_nodes
        .iter()
        .map(|(definition_index, node)| (node.id(), *definition_index))
        .collect();
    for callable in &lexical_model.callable_definitions {
        let existing_definition = definition_by_callable_node
            .get(&callable.node.id())
            .copied();
        let definition_index = existing_definition.unwrap_or_else(|| {
            let definition_index = defs.len();
            defs.push(DefinitionEntry {
                file_id,
                name: callable.name.clone(),
                kind: DefinitionKind::Function,
                line_start: callable.line_start,
                line_end: callable.line_end,
                parent: callable.parent.clone(),
                signature: Some(ts_callable_signature(callable, source)),
                modifiers: if callable.is_local {
                    vec!["local".to_string()]
                } else {
                    Vec::new()
                },
                attributes: Vec::new(),
                base_types: Vec::new(),
            });
            definition_index
        });
        if existing_definition.is_none() {
            method_nodes.push((definition_index, callable.node));
            definition_by_callable_node.insert(callable.node.id(), definition_index);
        }
    }

    link_ts_function_overloads(&method_nodes, &defs, &mut facts, source);
    for &(local, node) in &method_nodes {
        record_ts_symbol(&mut facts, local, node, &defs[local], source);
    }
    let mut counts = HashMap::new();
    for symbol in facts.symbols.values() {
        *counts.entry(symbol.digest).or_insert(0usize) += 1;
    }
    facts.symbols.retain(|_, symbol| counts[&symbol.digest] == 1);

    // Build per-class field type maps from the collected defs
    let mut class_field_types: HashMap<String, HashMap<String, String>> = HashMap::new();

    for def in &defs {
        if let Some(ref parent) = def.parent
            && def.kind == DefinitionKind::Field
                && let Some(ref sig) = def.signature
                    && let Some(type_name) = parse_ts_field_type(sig, &def.name) {
                        class_field_types
                            .entry(parent.clone())
                            .or_default()
                            .insert(def.name.clone(), type_name);
                    }
    }

    // Extract constructor parameter types as field types (DI pattern)
    for &(local, _) in &method_nodes {
        let def = &defs[local];
        if def.kind == DefinitionKind::Constructor
            && let Some(ref parent) = def.parent
                && let Some(ref sig) = def.signature {
                    let param_types = extract_ts_constructor_param_types(sig);
                    let field_map = class_field_types.entry(parent.clone()).or_default();
                    for (param_name, param_type) in param_types {
                        field_map.entry(param_name).or_insert(param_type);
                    }
                }
    }

    // Extract Angular inject() patterns as field types
    extract_ts_inject_types(tree.root_node(), source, &mut class_field_types);

    // Extract call sites from pre-collected method nodes
    let mut call_sites: Vec<(usize, Vec<CallSite>)> = Vec::new();
    for &(def_local_idx, method_node) in &method_nodes {
        if facts.method_declarations.contains_key(&def_local_idx) {
            continue;
        }
        let def = &defs[def_local_idx];
        let parent_name = def.parent.as_deref().unwrap_or("");
        let field_types = class_field_types.get(parent_name)
            .cloned()
            .unwrap_or_default();

        let (calls, shapes) = extract_ts_call_sites(
            method_node,
            source,
            parent_name,
            &field_types,
            &lexical_model,
            &definition_by_callable_node,
        );
        if !calls.is_empty() {
            call_sites.push((def_local_idx, calls));
        }
        if shapes.iter().any(Option::is_some) {
            facts.invocation_shapes.insert(def_local_idx, shapes);
        }
    }

    // Compute code stats for pre-collected method/constructor/function nodes
    let call_count_map: HashMap<usize, u16> = call_sites.iter()
        .map(|(idx, calls)| (*idx, calls.len() as u16))
        .collect();

    let mut code_stats_entries: Vec<(usize, CodeStats)> = Vec::new();
    for &(def_local_idx, method_node) in &method_nodes {
        if facts.method_declarations.contains_key(&def_local_idx) {
            continue;
        }
        record_ts_optional_parameters(&mut facts.optional_parameters, def_local_idx, method_node);
        let mut stats = compute_code_stats_typescript(method_node, source);
        stats.call_count = call_count_map.get(&def_local_idx).copied().unwrap_or(0);
        code_stats_entries.push((def_local_idx, stats));
    }

    facts.exports = collect_ts_exports(tree.root_node(), source, &lexical_model);
    facts.angular_roots = collect_angular_roots(tree.root_node(), source, &lexical_model);
    facts.imports = lexical_model.imports;
    ((defs, call_sites, code_stats_entries), angular_components, facts)
}

fn extract_angular_component_record(
    class_node: tree_sitter::Node,
    source: &str,
) -> Option<AngularComponentRecord> {
    let mut direct_cursor = class_node.walk();
    for decorator in class_node
        .children(&mut direct_cursor)
        .filter(|child| child.kind() == "decorator")
    {
        if let Some(component) = parse_angular_component_decorator(decorator, source) {
            return Some(component);
        }
    }
    let parent = class_node.parent()?;
    if parent.kind() != "export_statement" {
        return None;
    }
    let mut parent_cursor = parent.walk();
    parent
        .children(&mut parent_cursor)
        .filter(|child| child.kind() == "decorator")
        .find_map(|decorator| parse_angular_component_decorator(decorator, source))
}

fn parse_angular_component_decorator(
    decorator: tree_sitter::Node,
    source: &str,
) -> Option<AngularComponentRecord> {
    let call = find_child_by_kind(decorator, "call_expression")
        .or_else(|| find_descendant_by_kind(decorator, "call_expression"))?;
    let function = find_child_by_field(call, "function")?;
    if node_text(function, source) != "Component" {
        return None;
    }
    let arguments = find_child_by_field(call, "arguments")
        .or_else(|| find_child_by_kind(call, "arguments"))?;
    let mut argument_cursor = arguments.walk();
    let argument_nodes: Vec<_> = arguments.named_children(&mut argument_cursor).collect();
    if argument_nodes.is_empty() {
        return Some(AngularComponentRecord {
            selector: StaticValue::Missing,
            template: AngularTemplateSource::Missing,
        });
    }
    if argument_nodes.len() != 1 || argument_nodes[0].kind() != "object" {
        let reason = "component metadata is not a static object".to_string();
        return Some(AngularComponentRecord {
            selector: StaticValue::Dynamic {
                reason: reason.clone(),
            },
            template: AngularTemplateSource::Dynamic { reason },
        });
    }
    let object = argument_nodes[0];

    let mut selector = None;
    let mut template_url = None;
    let mut template = None;
    let mut unknown_metadata = false;
    let mut property_cursor = object.walk();
    for property in object.named_children(&mut property_cursor) {
        if property.kind() == "spread_element" {
            unknown_metadata = true;
            continue;
        }
        if matches!(property.kind(), "shorthand_property_identifier_pattern" | "shorthand_property_identifier") {
            let key = node_text(property, source);
            let dynamic = StaticValue::Dynamic {
                reason: format!("shorthand {key} property is dynamic"),
            };
            match key {
                "selector" => selector = Some(dynamic),
                "templateUrl" => template_url = Some(dynamic),
                "template" => template = Some(dynamic),
                _ => {}
            }
            continue;
        }
        if property.kind() != "pair" {
            continue;
        }
        let Some(key_node) = find_child_by_field(property, "key") else {
            unknown_metadata = true;
            continue;
        };
        let Some(value) = find_child_by_field(property, "value") else {
            unknown_metadata = true;
            continue;
        };
        let Some(key) = angular_property_name(key_node, source) else {
            unknown_metadata = true;
            continue;
        };
        let slot = match key.as_str() {
            "selector" => &mut selector,
            "templateUrl" => &mut template_url,
            "template" => &mut template,
            _ => continue,
        };
        if slot.is_some() {
            *slot = Some(StaticValue::Dynamic {
                reason: format!("duplicate {key} property"),
            });
        } else {
            *slot = Some(angular_static_string(value, source));
        }
    }

    if unknown_metadata {
        let reason = "component metadata contains dynamic properties".to_string();
        return Some(AngularComponentRecord {
            selector: StaticValue::Dynamic {
                reason: reason.clone(),
            },
            template: AngularTemplateSource::Dynamic { reason },
        });
    }

    let template = match (template, template_url) {
        (Some(_), Some(_)) => AngularTemplateSource::Dynamic {
            reason: "component declares both template and templateUrl".to_string(),
        },
        (Some(StaticValue::Static(content)), None) => AngularTemplateSource::Inline { content },
        (Some(StaticValue::Dynamic { reason }), None) => AngularTemplateSource::Dynamic { reason },
        (Some(StaticValue::Missing), None) => AngularTemplateSource::Missing,
        (None, Some(StaticValue::Static(relative_path))) => {
            AngularTemplateSource::External { relative_path }
        }
        (None, Some(StaticValue::Dynamic { reason })) => AngularTemplateSource::Dynamic { reason },
        (None, Some(StaticValue::Missing)) | (None, None) => AngularTemplateSource::Missing,
    };

    Some(AngularComponentRecord {
        selector: selector.unwrap_or(StaticValue::Missing),
        template,
    })
}

fn angular_property_name(node: tree_sitter::Node, source: &str) -> Option<String> {
    match node.kind() {
        "property_identifier" | "identifier" => Some(node_text(node, source).to_string()),
        "string" => decode_ts_string_literal(node_text(node, source)),
        _ => None,
    }
}

/// Name of a root-metadata property (`pair` key or method name): `Ok(Some(name))`
/// when static, `Err(())` for a computed name that is unknown and so may
/// override any property.
fn angular_root_property_name(name: Option<tree_sitter::Node>, source: &str) -> Result<Option<String>, ()> {
    let Some(name) = name else { return Ok(None) };
    if name.kind() != "computed_property_name" {
        return Ok(angular_property_name(name, source));
    }
    let expression = name.named_child(0).map(unwrap_ts_expression);
    match expression.filter(|expression| expression.kind() == "string") {
        Some(literal) => decode_ts_string_literal(node_text(literal, source)).map(Some).ok_or(()),
        None => Err(()),
    }
}

fn angular_root_pair_key(pair: tree_sitter::Node, source: &str) -> Result<Option<String>, ()> {
    angular_root_property_name(find_child_by_field(pair, "key"), source)
}

fn angular_root_method_name(method: tree_sitter::Node, source: &str) -> Result<Option<String>, ()> {
    angular_root_property_name(find_child_by_field(method, "name"), source)
}

fn angular_static_string(node: tree_sitter::Node, source: &str) -> StaticValue<String> {
    match node.kind() {
        "string" => decode_ts_string_literal(node_text(node, source))
            .map(StaticValue::Static)
            .unwrap_or_else(|| StaticValue::Dynamic {
                reason: "invalid string literal".to_string(),
            }),
        "template_string"
            if find_descendant_by_kind(node, "template_substitution").is_none() =>
        {
            decode_ts_string_literal(node_text(node, source))
                .map(StaticValue::Static)
                .unwrap_or_else(|| StaticValue::Dynamic {
                    reason: "invalid template literal".to_string(),
                })
        }
        "template_string" => StaticValue::Dynamic {
            reason: "template interpolation is dynamic".to_string(),
        },
        _ => StaticValue::Dynamic {
            reason: format!("{} is not a static string", node.kind()),
        },
    }
}

pub(crate) fn decode_ts_string_literal(text: &str) -> Option<String> {
    fn parse_fixed_hex(chars: &mut std::str::Chars<'_>, digits: usize) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..digits {
            value = value.checked_mul(16)? + chars.next()?.to_digit(16)?;
        }
        Some(value)
    }

    fn push_scalar(decoded: &mut String, value: u32) -> Option<()> {
        decoded.push(char::from_u32(value)?);
        Some(())
    }

    if text.len() < 2 {
        return None;
    }
    let quote = text.as_bytes().first().copied()?;
    if !matches!(quote, b'\'' | b'"' | b'`') || text.as_bytes().last().copied() != Some(quote) {
        return None;
    }
    let mut decoded = String::new();
    let mut chars = text[1..text.len() - 1].chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            decoded.push(character);
            continue;
        }
        let escaped = chars.next()?;
        match escaped {
            'n' => decoded.push('\n'),
            'r' => decoded.push('\r'),
            't' => decoded.push('\t'),
            'b' => decoded.push('\u{0008}'),
            'f' => decoded.push('\u{000c}'),
            'v' => decoded.push('\u{000b}'),
            '0' if !chars
                .as_str()
                .chars()
                .next()
                .is_some_and(|character| character.is_ascii_digit()) =>
            {
                decoded.push('\0');
            }
            '\\' => decoded.push('\\'),
            '\'' => decoded.push('\''),
            '"' => decoded.push('"'),
            '`' => decoded.push('`'),
            'x' => push_scalar(&mut decoded, parse_fixed_hex(&mut chars, 2)?)?,
            'u' => {
                let value = if chars.as_str().starts_with('{') {
                    chars.next();
                    let mut value = 0u32;
                    let mut digits = 0usize;
                    loop {
                        let character = chars.next()?;
                        if character == '}' {
                            break;
                        }
                        if digits == 6 {
                            return None;
                        }
                        value = value.checked_mul(16)? + character.to_digit(16)?;
                        digits += 1;
                    }
                    if digits == 0 {
                        return None;
                    }
                    value
                } else {
                    parse_fixed_hex(&mut chars, 4)?
                };
                push_scalar(&mut decoded, value)?;
            }
            '\n' => {}
            '\r' => {
                if chars.as_str().starts_with('\n') {
                    chars.next();
                }
            }
            _ => return None,
        }
    }
    Some(decoded)
}

// ─── AST walking ────────────────────────────────────────────────────

type TsWalkOutputs<'out, 'tree> = (
    &'out mut Vec<DefinitionEntry>,
    &'out mut Vec<(usize, tree_sitter::Node<'tree>)>,
    &'out mut ModuleFacts,
);

fn walk_typescript_node_collecting<'a>(
    node: tree_sitter::Node<'a>,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
    outputs: TsWalkOutputs<'_, 'a>,
    mut angular_components: Option<&mut Vec<ParsedAngularComponentRecord>>,
    depth: usize,
) {
    let (defs, method_nodes, facts) = outputs;
    // MINOR-27: hard cap recursion. Normal TS code is well under 50 levels.
    if depth > MAX_TYPESCRIPT_AST_RECURSION_DEPTH {
        warn_ast_depth_exceeded_at(
            "typescript",
            node,
            MAX_TYPESCRIPT_AST_RECURSION_DEPTH,
        );
        return;
    }
    let kind = node.kind();

    match kind {
        "class_declaration" | "abstract_class_declaration" => {
            if let Some(def) = extract_ts_class_def(node, source, file_id, parent_name) {
                let name = def.name.clone();
                let local_def_index = defs.len();
                defs.push(def);
                if let Some(angular_components) = angular_components.as_deref_mut()
                    && let Some(component) = extract_angular_component_record(node, source)
                {
                    let template_children = match &component.template {
                        AngularTemplateSource::Inline { content } => {
                            super::extract_custom_elements(content)
                        }
                        _ => Vec::new(),
                    };
                    angular_components.push(ParsedAngularComponentRecord {
                        local_def_index,
                        component,
                        template_children,
                    });
                }
                // Walk into class body
                if let Some(body) = find_child_by_kind(node, "class_body") {
                    let mut cursor = body.walk();
                    let mut implementations = HashMap::new();
                    if body.named_children(&mut cursor).any(|member| is_ts_method_signature(member)) {
                        for method in body.named_children(&mut cursor).filter(|node| is_ts_overload_body(*node)) {
                            if let Some(key) = ts_overload_member_key(method, source) {
                                *implementations.entry(key).or_insert(0usize) += 1;
                            }
                        }
                    }
                    let mut pending = Vec::new();
                    let mut previous_key = None;
                    let mut bodyless = TsBodylessGroups::new();
                    for i in 0..body.child_count() {
                        if let Some(child) = body.child(i) {
                            if !child.is_named() || child.kind() == "comment" {
                                continue;
                            }
                            let local = defs.len();
                            walk_typescript_node_collecting(
                                child,
                                source,
                                file_id,
                                Some(&name),
                                (defs, method_nodes, facts),
                                angular_components.as_deref_mut(),
                                depth + 1,
                            );
                            if child.kind() == "decorator" {
                                continue;
                            }
                            let member = defs.get(local);
                            let key = member.and_then(|member| {
                                ts_overload_member_key(child, source).map(|key| (key, member.kind))
                            });
                            if key != previous_key {
                                pending.clear();
                            }
                            previous_key = key;
                            if let Some((member_key, _)) = key
                                && is_ts_method_signature(child) && !implementations.contains_key(&member_key)
                            {
                                bodyless.entry(member_key).or_default().push((local, ts_overload_signature(child, source)));
                            }
                            match child.kind() {
                                "method_signature" if key.is_some() && is_ts_method_signature(child) => {
                                    pending.push((local, ts_overload_signature(child, source)));
                                }
                                "method_definition" if !pending.is_empty() && is_ts_overload_body(child)
                                    && key.is_some_and(|(key, _)| implementations.get(&key) == Some(&1)) =>
                                {
                                    if let Some((("property_identifier", name, _), _)) = key {
                                        for ordinal in pending.iter().map(|&(ordinal, _)| ordinal)
                                            .chain(std::iter::once(local))
                                        {
                                            if defs[ordinal].name != name {
                                                name.clone_into(&mut defs[ordinal].name);
                                            }
                                        }
                                    }
                                    let signatures = pending.drain(..).map(|(declaration, signature)| {
                                        facts.method_declarations.insert(declaration, Some(local));
                                        signature
                                    }).collect();
                                    facts.overloads.insert(local, TsOverloadGroup {
                                        owner: local_def_index, signatures,
                                    });
                                }
                                _ => pending.clear(),
                            }
                        }
                    }
                    finish_ts_bodyless_groups(bodyless, local_def_index, defs, facts);
                }
                return;
            }
        }
        "interface_declaration" => {
            if let Some(def) = extract_ts_interface_def(node, source, file_id, parent_name) {
                let name = def.name.clone();
                let owner = defs.len();
                defs.push(def);
                // Walk into interface body for property signatures
                if let Some(body) = find_child_by_kind(node, "object_type")
                    .or_else(|| find_child_by_kind(node, "interface_body"))
                {
                    let mut bodyless = TsBodylessGroups::new();
                    for i in 0..body.child_count() {
                        if let Some(child) = body.child(i) {
                            let local = defs.len();
                            walk_typescript_node_collecting(
                                child,
                                source,
                                file_id,
                                Some(&name),
                                (defs, method_nodes, facts),
                                angular_components.as_deref_mut(),
                                depth + 1,
                            );
                            if defs.len() > local && is_ts_method_signature(child)
                                && let Some(key) = ts_overload_member_key(child, source)
                            {
                                bodyless.entry(key).or_default().push((local, ts_overload_signature(child, source)));
                            }
                        }
                    }
                    finish_ts_bodyless_groups(bodyless, owner, defs, facts);
                }
                return;
            }
        }
        "enum_declaration" => {
            if let Some(def) = extract_ts_enum_def(node, source, file_id, parent_name) {
                let name = def.name.clone();
                defs.push(def);
                // Walk into enum body for members
                if let Some(body) = find_child_by_kind(node, "enum_body") {
                    for i in 0..body.child_count() {
                        if let Some(child) = body.child(i) {
                            walk_typescript_node_collecting(
                                child,
                                source,
                                file_id,
                                Some(&name),
                                (defs, method_nodes, facts),
                                angular_components.as_deref_mut(),
                                depth + 1,
                            );
                        }
                    }
                }
                return;
            }
        }
        "function_declaration" | "function_signature" => {
            if let Some(def) = extract_ts_function_def(node, source, file_id, parent_name) {
                let idx = defs.len();
                if kind == "function_signature" {
                    record_ts_optional_parameters(&mut facts.optional_parameters, idx, node);
                    facts.method_declarations.insert(idx, None);
                }
                defs.push(def);
                method_nodes.push((idx, node));
                return;
            }
        }
        "method_definition" => {
            if let Some(def) = extract_ts_method_def(node, source, file_id, parent_name) {
                let idx = defs.len();
                defs.push(def);
                method_nodes.push((idx, node));
                return;
            }
        }
        "abstract_method_signature" => {
            if let Some(def) = extract_ts_abstract_method_sig(node, source, file_id, parent_name) {
                record_ts_optional_parameters(&mut facts.optional_parameters, defs.len(), node);
                facts.method_declarations.insert(defs.len(), None);
                method_nodes.push((defs.len(), node));
                defs.push(def);
                return;
            }
        }
        "method_signature" => {
            if let Some(def) = extract_ts_method_signature(node, source, file_id, parent_name) {
                record_ts_optional_parameters(&mut facts.optional_parameters, defs.len(), node);
                if def.kind != DefinitionKind::Property {
                    facts.method_declarations.insert(defs.len(), None);
                    method_nodes.push((defs.len(), node));
                }
                defs.push(def);
                return;
            }
        }
        "public_field_definition" => {
            if let Some(mut def) = extract_ts_field_def(node, source, file_id, parent_name) {
                let idx = defs.len();
                // Collect arrow function fields for call-site extraction and root election.
                if let Some(arrow) = ts_arrow_function_value(node) {
                    def.modifiers.push("callable".to_string());
                    record_ts_optional_parameters(&mut facts.optional_parameters, idx, arrow);
                    method_nodes.push((idx, node));
                }
                defs.push(def);
                return;
            }
        }
        "property_signature" => {
            if let Some(def) = extract_ts_property_signature(node, source, file_id, parent_name) {
                defs.push(def);
                return;
            }
        }
        "type_alias_declaration" => {
            if let Some(def) = extract_ts_type_alias_def(node, source, file_id, parent_name) {
                defs.push(def);
                return;
            }
        }
        // Only extract exported variable declarations
        "lexical_declaration" if is_exported(node) => {
            let first_definition = defs.len();
            extract_ts_variable_defs(node, source, file_id, parent_name, defs);
            collect_ts_exported_callable_nodes(
                node,
                source,
                first_definition,
                defs,
                method_nodes,
            );
            return;
        }
        "enum_member" | "enum_assignment" => {
            if let Some(def) = extract_ts_enum_member(node, source, file_id, parent_name) {
                defs.push(def);
                return;
            }
        }
        // In tree-sitter-typescript, enum members can also be plain property_identifier
        // nodes inside enum_body (without an enum_member wrapper)
        "property_identifier" if is_inside_enum_body(node) => {
            let name = node_text(node, source).to_string();
            if !name.is_empty() {
                defs.push(DefinitionEntry {
                    file_id,
                    name,
                    kind: DefinitionKind::EnumMember,
                    line_start: node.start_position().row as u32 + 1,
                    line_end: node.end_position().row as u32 + 1,
                    parent: parent_name.map(|s| s.to_string()),
                    signature: None,
                    modifiers: Vec::new(),
                    attributes: Vec::new(),
                    base_types: Vec::new(),
                });
                return;
            }
        }
        // For export_statement, walk into the child declaration
        "export_statement" => {
            if has_ts_token(node, "default")
                && let Some(value) = node.child_by_field_name("value")
                && matches!(value.kind(), "function_expression" | "arrow_function" | "generator_function")
            {
                let idx = defs.len();
                defs.push(DefinitionEntry {
                    file_id,
                    name: "default".to_string(),
                    kind: DefinitionKind::Function,
                    line_start: value.start_position().row as u32 + 1,
                    line_end: value.end_position().row as u32 + 1,
                    parent: parent_name.map(str::to_owned),
                    signature: extract_params_text(value, source)
                        .map(|params| build_function_signature("default", Some(&params), None, &[])),
                    modifiers: vec!["export".to_string(), "default".to_string()],
                    attributes: Vec::new(),
                    base_types: Vec::new(),
                });
                method_nodes.push((idx, value));
                return;
            }
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    walk_typescript_node_collecting(
                        child,
                        source,
                        file_id,
                        parent_name,
                        (defs, method_nodes, facts),
                        angular_components.as_deref_mut(),
                        depth + 1,
                    );
                }
            }
            return;
        }
        _ => {}
    }

    // Default: recurse into children
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            walk_typescript_node_collecting(
                child,
                source,
                file_id,
                parent_name,
                (defs, method_nodes, facts),
                angular_components.as_deref_mut(),
                depth + 1,
            );
        }
    }
}

// ─── Helper utilities ───────────────────────────────────────────────

/// TypeScript-specific wrapper for `node_text` that accepts `&str` source.
/// Delegates to the shared `tree_sitter_utils::node_text` with `source.as_bytes()`.
/// This avoids changing 50+ call sites that pass `source: &str`.
fn node_text<'a>(node: tree_sitter::Node, source: &'a str) -> &'a str {
    super::tree_sitter_utils::node_text(node, source.as_bytes())
}

/// Check if a node is exported (its parent is an export_statement).
fn is_exported(node: tree_sitter::Node) -> bool {
    if let Some(parent) = node.parent() {
        return parent.kind() == "export_statement";
    }
    false
}

/// Extract modifiers from a TypeScript node.
/// Handles: accessibility_modifier (public/private/protected), static, async,
/// abstract, readonly, export, override.
fn extract_ts_modifiers(node: tree_sitter::Node, source: &str) -> Vec<String> {
    let mut modifiers = Vec::new();
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            match child.kind() {
                "accessibility_modifier" => {
                    modifiers.push(node_text(child, source).to_string());
                }
                "static" | "async" | "abstract" | "readonly" | "override" | "declare" | "const" => {
                    modifiers.push(node_text(child, source).to_string());
                }
                "?" => modifiers.push("optional".to_string()),
                _ => {}
            }
        }
    }
    // Check if exported
    if is_exported(node) {
        modifiers.push("export".to_string());
    }
    modifiers
}

/// Extract decorators from a TypeScript node (equivalent to C# attributes).
/// Also checks the parent `export_statement` for decorators, because tree-sitter-typescript
/// places decorators as siblings of the class_declaration inside export_statement:
///   export_statement → [decorator, class_declaration]
fn extract_ts_decorators(node: tree_sitter::Node, source: &str) -> Vec<String> {
    let mut decorators = Vec::new();
    // Check direct children of this node
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i)
            && child.kind() == "decorator" {
                let text = node_text(child, source);
                let trimmed = text.strip_prefix('@').unwrap_or(text).to_string();
                decorators.push(trimmed);
            }
    }
    // If no decorators found and parent is export_statement, check parent's children
    // (tree-sitter-typescript places decorators as siblings inside export_statement)
    if decorators.is_empty()
        && let Some(parent) = node.parent()
            && parent.kind() == "export_statement" {
                for i in 0..parent.child_count() {
                    if let Some(child) = parent.child(i)
                        && child.kind() == "decorator" {
                            let text = node_text(child, source);
                            let trimmed = text.strip_prefix('@').unwrap_or(text).to_string();
                            decorators.push(trimmed);
                        }
                }
            }
    decorators
}


/// Extract base types / heritage (extends/implements) from a class or interface.
fn extract_ts_heritage(node: tree_sitter::Node, source: &str) -> Vec<String> {
    let mut base_types = Vec::new();
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            match child.kind() {
                "class_heritage" | "extends_clause" | "implements_clause"
                | "extends_type_clause" => {
                    // Walk the clause children to find type identifiers
                    for j in 0..child.child_count() {
                        if let Some(type_node) = child.child(j) {
                            match type_node.kind() {
                                // In class_heritage, there may be nested extends_clause/implements_clause
                                "extends_clause" | "implements_clause" => {
                                    for k in 0..type_node.child_count() {
                                        if let Some(t) = type_node.child(k)
                                            && t.is_named() && t.kind() != "extends" && t.kind() != "implements" {
                                                base_types.push(node_text(t, source).to_string());
                                            }
                                    }
                                }
                                _ if type_node.is_named()
                                    && type_node.kind() != "extends"
                                    && type_node.kind() != "implements" =>
                                {
                                    base_types.push(node_text(type_node, source).to_string());
                                }
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    base_types
}

/// Extract type annotation string from a node (looks for type_annotation child).
fn extract_type_annotation(node: tree_sitter::Node, source: &str) -> Option<String> {
    find_child_by_kind(node, "type_annotation").map(|ta| {
        // type_annotation is ": Type", we want the Type part
        let text = node_text(ta, source).trim();
        // Strip leading ':'
        text.strip_prefix(':').unwrap_or(text).trim().to_string()
    })
}

/// Extract formal parameters text from a function/method node.
fn extract_params_text(node: tree_sitter::Node, source: &str) -> Option<String> {
    find_child_by_kind(node, "formal_parameters").map(|params| {
        node_text(params, source).to_string()
    })
}

fn record_ts_optional_parameters(
    optional_parameters: &mut BTreeMap<usize, Vec<usize>>,
    definition: usize,
    node: tree_sitter::Node,
) {
    let Some(parameters) = find_child_by_kind(node, "formal_parameters") else { return };
    let mut cursor = parameters.walk();
    let marked: Vec<_> = parameters.named_children(&mut cursor)
        .filter(|parameter| matches!(parameter.kind(), "required_parameter" | "optional_parameter"))
        .enumerate()
        .filter_map(|(position, parameter)| has_ts_token(parameter, "?").then_some(position))
        .collect();
    if !marked.is_empty() {
        optional_parameters.insert(definition, marked);
    }
}

type TsMemberKey<'a> = (&'static str, &'a str, bool);
type TsBodylessGroups<'a> = HashMap<TsMemberKey<'a>, Vec<(usize, TsOverloadSignature)>>;

fn ts_overload_member_key<'a>(node: tree_sitter::Node, source: &'a str) -> Option<TsMemberKey<'a>> {
    let name = node.child_by_field_name("name")?;
    let raw = node_text(name, source);
    let literal = if name.kind() == "string" && !raw.contains('\\') {
        raw.strip_prefix('"').and_then(|text| text.strip_suffix('"'))
            .or_else(|| raw.strip_prefix('\'').and_then(|text| text.strip_suffix('\'')))
    } else {
        None
    };
    // Keep computed/private/escaped spellings separate from literal property names.
    let kind = if literal.is_some() { "property_identifier" } else { name.kind() };
    Some((kind, literal.unwrap_or(raw), has_ts_token(node, "static")))
}

fn is_ts_method_signature(node: tree_sitter::Node) -> bool {
    matches!(node.kind(), "method_signature" | "abstract_method_signature")
        && !is_ts_accessor(node)
}

fn is_ts_accessor(node: tree_sitter::Node) -> bool {
    has_ts_token(node, "get") || has_ts_token(node, "set")
}

fn finish_ts_bodyless_groups(
    bodyless: TsBodylessGroups<'_>, owner: usize, defs: &mut [DefinitionEntry], facts: &mut ModuleFacts,
) {
    for ((kind, name, _), members) in bodyless {
        if members.len() < 2 {
            continue;
        }
        let representative = members[0].0;
        let signatures = members.into_iter().map(|(local, signature)| {
            if kind == "property_identifier" && defs[local].name != name {
                name.clone_into(&mut defs[local].name);
            }
            if local != representative {
                facts.declaration_group_members.insert(local, representative);
            }
            signature
        }).collect();
        facts.overloads.insert(representative, TsOverloadGroup { owner, signatures });
    }
}

fn is_ts_overload_body(node: tree_sitter::Node) -> bool {
    node.kind() == "method_definition" && node.child_by_field_name("body").is_some()
        && !is_ts_accessor(node)
}

const TS_STRING: u8 = 1;
const TS_NUMBER: u8 = 2;
const TS_BOOLEAN: u8 = 4;

fn ts_primitive_mask(node: tree_sitter::Node, source: &str, depth: usize) -> u8 {
    if depth >= MAX_TYPESCRIPT_AST_RECURSION_DEPTH {
        return 0;
    }
    match node.kind() {
        "predefined_type" => match node_text(node, source) {
            "string" => TS_STRING,
            "number" => TS_NUMBER,
            "boolean" => TS_BOOLEAN,
            _ => 0,
        },
        "union_type" => {
            let mut cursor = node.walk();
            let mut types = 0;
            for part in node.named_children(&mut cursor).filter(|part| part.kind() != "comment") {
                let mask = ts_primitive_mask(part, source, depth + 1);
                if mask == 0 { return 0; }
                types |= mask;
            }
            types
        }
        "parenthesized_type" => node.named_child(0)
            .map_or(0, |inner| ts_primitive_mask(inner, source, depth + 1)),
        _ => 0,
    }
}

fn ts_provably_required(node: tree_sitter::Node, source: &str, depth: usize) -> bool {
    if depth >= MAX_TYPESCRIPT_AST_RECURSION_DEPTH {
        return false;
    }
    match node.kind() {
        "predefined_type" => node_text(node, source) != "void",
        "array_type" | "tuple_type" | "object_type" | "function_type" | "literal_type" => true,
        "union_type" | "parenthesized_type" | "readonly_type" => {
            let mut cursor = node.walk();
            let mut parts = node.named_children(&mut cursor).filter(|part| part.kind() != "comment").peekable();
            parts.peek().is_some() && parts.all(|part| ts_provably_required(part, source, depth + 1))
        }
        _ => false,
    }
}

fn link_ts_function_overloads(
    nodes: &[(usize, tree_sitter::Node<'_>)],
    defs: &[DefinitionEntry],
    facts: &mut ModuleFacts,
    source: &str,
) {
    let scope = |node: tree_sitter::Node<'_>| {
        let parent = node.parent()?;
        if parent.kind() == "export_statement" { parent.parent() } else { Some(parent) }
            .map(|scope| scope.id())
    };
    let mut declarations = HashMap::<_, Vec<_>>::new();
    for &(local, node) in nodes {
        if node.kind() == "function_signature" && let Some(scope) = scope(node) {
            declarations.entry((scope, defs[local].name.as_str())).or_default()
                .push((local, ts_overload_signature(node, source)));
        }
    }
    if declarations.is_empty() { return; }
    let mut bodies = HashMap::<_, Vec<_>>::new();
    for &(local, node) in nodes {
        if node.kind() == "function_declaration" && let Some(scope) = scope(node) {
            let key = (scope, defs[local].name.as_str());
            if declarations.contains_key(&key) {
                bodies.entry(key).or_default().push(local);
            }
        }
    }
    for (key, signatures) in declarations {
        let locals = signatures.iter().map(|(local, _)| *local);
        let representative = match bodies.get(&key).map(Vec::as_slice) {
            Some([implementation]) => {
                for local in locals {
                    facts.method_declarations.insert(local, Some(*implementation));
                }
                *implementation
            }
            None => {
                let first = signatures[0].0;
                for local in locals.skip(1) {
                    facts.declaration_group_members.insert(local, first);
                }
                first
            }
            _ => continue,
        };
        facts.overloads.insert(representative, TsOverloadGroup {
            owner: representative,
            signatures: signatures.into_iter().map(|(_, shape)| shape).collect(),
        });
    }
}

fn record_ts_symbol(
    facts: &mut ModuleFacts, local: usize, node: tree_sitter::Node<'_>,
    definition: &DefinitionEntry, source: &str,
) {
    let callable = ts_arrow_function_value(node).unwrap_or(node);
    let mut owners = Vec::new();
    let mut ancestor = node.parent();
    while let Some(owner) = ancestor {
        match owner.kind() {
            "class_declaration" | "abstract_class_declaration" | "interface_declaration"
            | "internal_module" | "module" | "function_declaration" | "generator_function_declaration"
            | "method_definition" => {
                let Some(name) = owner.child_by_field_name("name") else { return };
                owners.push((owner, name));
            }
            "arrow_function" | "function_expression" | "generator_function" => {
                let name = owner.child_by_field_name("name").or_else(|| {
                    let binding = owner.parent()?;
                    (matches!(binding.kind(), "variable_declarator" | "public_field_definition")
                        && binding.child_by_field_name("value") == Some(owner))
                        .then(|| binding.child_by_field_name("name")).flatten()
                });
                let Some(name) = name else { return };
                owners.push((owner, name));
            }
            _ => {}
        }
        ancestor = owner.parent();
    }

    let mut hash = Sha256::new();
    for (owner, name) in owners.into_iter().rev() {
        ts_hash_part(&mut hash, owner.kind().as_bytes());
        ts_hash_tokens(&mut hash, name, source);
        ts_hash_callable_header(&mut hash, owner, source);
    }
    ts_hash_part(&mut hash, b"callable");
    ts_hash_part(&mut hash, definition.kind.as_str().as_bytes());
    if let Some(name) = node.child_by_field_name("name")
        && matches!(node.kind(), "method_definition" | "method_signature" | "abstract_method_signature")
    {
        ts_hash_tokens(&mut hash, name, source);
    } else {
        ts_hash_part(&mut hash, definition.name.as_bytes());
    }
    ts_hash_part(&mut hash, callable.kind().as_bytes());
    for modifier in ["static", "get", "set", "?", "async", "*"] {
        if has_ts_token(node, modifier) || (node != callable && has_ts_token(callable, modifier)) {
            ts_hash_part(&mut hash, modifier.as_bytes());
        }
    }
    ts_hash_callable_header(&mut hash, callable, source);
    facts.symbols.insert(local, TsSymbolFacts {
        digest: hash.finalize().into(),
        overload: facts.method_declarations.contains_key(&local)
            .then(|| ts_overload_signature(callable, source)),
    });
}

fn ts_hash_callable_header(hash: &mut Sha256, node: tree_sitter::Node<'_>, source: &str) {
    for field in ["type_parameters", "parameters", "parameter", "return_type"] {
        ts_hash_part(hash, field.as_bytes());
        if let Some(value) = node.child_by_field_name(field) {
            ts_hash_tokens(hash, value, source);
        }
    }
}

fn ts_hash_part(hash: &mut Sha256, part: &[u8]) {
    hash.update((part.len() as u64).to_le_bytes());
    hash.update(part);
}

fn ts_hash_tokens(hash: &mut Sha256, node: tree_sitter::Node<'_>, source: &str) {
    let mut tokens = Sha256::new();
    let mut pending = vec![node];
    while let Some(part) = pending.pop() {
        if part.kind() == "comment" || part.is_missing() { continue; }
        if part.child_count() == 0 {
            if matches!(part.kind(), "," | ";")
                && part.parent().is_some_and(|parent| parent.kind() == "object_type")
            {
                continue;
            }
            if part.kind() == "," {
                let mut next = part.next_sibling();
                while let Some(comment) = next.filter(|node| node.kind() == "comment") {
                    next = comment.next_sibling();
                }
                if next.is_some_and(|node| matches!(node.kind(), ")" | "]" | "}" | ">")) {
                    continue;
                }
            }
            ts_hash_part(&mut tokens, node_text(part, source).as_bytes());
        } else {
            pending.extend((0..part.child_count()).rev().filter_map(|i| part.child(i)));
        }
    }
    ts_hash_part(hash, &tokens.finalize());
}

fn ts_overload_signature(node: tree_sitter::Node, source: &str) -> TsOverloadSignature {
    let mut shape = TsOverloadSignature {
        required: 0, required_without_type_arguments: 0, parameters: Vec::new(), rest: None,
    };
    let required_type_parameters: Vec<_> = find_child_by_kind(node, "type_parameters").map_or_else(Vec::new, |list| {
        let mut cursor = list.walk();
        list.named_children(&mut cursor)
            .filter(|param| param.kind() == "type_parameter"
                && param.child_by_field_name("constraint").is_none()
                && param.child_by_field_name("value").is_none())
            .filter_map(|param| param.child_by_field_name("name").map(|name| node_text(name, source)))
            .collect()
    });
    let Some(parameters) = find_child_by_kind(node, "formal_parameters") else { return shape };
    let mut cursor = parameters.walk();
    for param in parameters.named_children(&mut cursor) {
        if !matches!(param.kind(), "required_parameter" | "optional_parameter")
            || find_child_by_kind(param, "this").is_some()
        {
            continue;
        }
        let annotation = find_child_by_kind(param, "type_annotation")
            .and_then(|annotation| annotation.named_child(0));
        if find_child_by_kind(param, "rest_pattern").is_some() {
            let element = annotation.filter(|ty| ty.kind() == "array_type")
                .and_then(|array| array.named_child(0));
            shape.rest = Some(element.map_or(0, |ty| ts_primitive_mask(ty, source, 0)));
            break;
        }
        shape.parameters.push(annotation.map_or(0, |ty| ts_primitive_mask(ty, source, 0)));
        if param.kind() == "required_parameter" && !has_ts_token(param, "=")
            && let Some(ty) = annotation
        {
            if ts_provably_required(ty, source, 0) {
                shape.required = shape.parameters.len();
                shape.required_without_type_arguments = shape.required;
            } else if ty.kind() == "type_identifier" && required_type_parameters.contains(&node_text(ty, source)) {
                shape.required_without_type_arguments = shape.parameters.len();
            }
        }
    }
    shape
}

fn ts_method_signature_name(name: &str, node: tree_sitter::Node, source: &str) -> String {
    find_child_by_kind(node, "type_parameters").map_or_else(
        || name.to_string(),
        |params| format!("{name}{}", node_text(params, source)),
    )
}

fn push_ts_optional_marker(signature: &mut String, modifiers: &[String]) {
    if modifiers.iter().any(|modifier| modifier == "optional") {
        signature.push('?');
    }
}

/// Build a signature for a function/method-like declaration.
fn build_function_signature(
    name: &str,
    params: Option<&str>,
    return_type: Option<&str>,
    prefix_modifiers: &[String],
) -> String {
    let mut sig = String::new();
    for m in prefix_modifiers {
        if matches!(m.as_str(), "async" | "static" | "abstract" | "export") {
            sig.push_str(m);
            sig.push(' ');
        }
    }
    sig.push_str(name);
    push_ts_optional_marker(&mut sig, prefix_modifiers);
    if let Some(p) = params {
        sig.push_str(p);
    } else {
        sig.push_str("()");
    }
    if let Some(rt) = return_type {
        sig.push_str(": ");
        sig.push_str(rt);
    }
    sig
}

// ─── Definition extraction helpers ──────────────────────────────────

fn extract_ts_class_def(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let mut modifiers = extract_ts_modifiers(node, source);
    let decorators = extract_ts_decorators(node, source);
    let base_types = extract_ts_heritage(node, source);

    // Add "abstract" for abstract_class_declaration if not already present
    if node.kind() == "abstract_class_declaration" && !modifiers.contains(&"abstract".to_string()) {
        modifiers.push("abstract".to_string());
    }

    // Build signature: everything up to the class body
    let sig = build_type_signature(node, source);

    Some(DefinitionEntry {
        file_id,
        name,
        kind: DefinitionKind::Class,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig),
        modifiers,
        attributes: decorators,
        base_types,
    })
}

fn extract_ts_interface_def(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let modifiers = extract_ts_modifiers(node, source);
    let base_types = extract_ts_heritage(node, source);
    let sig = build_type_signature(node, source);

    Some(DefinitionEntry {
        file_id,
        name,
        kind: DefinitionKind::Interface,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig),
        modifiers,
        attributes: Vec::new(),
        base_types,
    })
}

fn extract_ts_enum_def(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let modifiers = extract_ts_modifiers(node, source);
    let sig = build_type_signature(node, source);

    Some(DefinitionEntry {
        file_id,
        name,
        kind: DefinitionKind::Enum,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig),
        modifiers,
        attributes: Vec::new(),
        base_types: Vec::new(),
    })
}

fn extract_ts_function_def(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let mut modifiers = extract_ts_modifiers(node, source);
    if parent_name.is_none() && !is_exported(node) {
        modifiers.push("local".to_string());
    }
    let decorators = extract_ts_decorators(node, source);
    let params = extract_params_text(node, source);
    let return_type = extract_type_annotation(node, source);
    let sig = build_function_signature(
        &name,
        params.as_deref(),
        return_type.as_deref(),
        &modifiers,
    );

    Some(DefinitionEntry {
        file_id,
        name,
        kind: DefinitionKind::Function,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig),
        modifiers,
        attributes: decorators,
        base_types: Vec::new(),
    })
}

fn extract_ts_method_def(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();

    // Detect constructor
    let is_constructor = name == "constructor";
    let kind = if is_constructor {
        DefinitionKind::Constructor
    } else {
        DefinitionKind::Method
    };

    let modifiers = extract_ts_modifiers(node, source);
    let decorators = extract_ts_decorators(node, source);
    let params = extract_params_text(node, source);
    let return_type = extract_type_annotation(node, source);
    let sig = build_function_signature(
        &ts_method_signature_name(&name, node, source),
        params.as_deref(),
        return_type.as_deref(),
        &modifiers,
    );

    Some(DefinitionEntry {
        file_id,
        name,
        kind,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig),
        modifiers,
        attributes: decorators,
        base_types: Vec::new(),
    })
}

fn extract_ts_field_def(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")
        .or_else(|| find_child_by_kind(node, "property_identifier"))?;
    let name = node_text(name_node, source).to_string();
    let modifiers = extract_ts_modifiers(node, source);
    let decorators = extract_ts_decorators(node, source);
    let type_ann = extract_type_annotation(node, source);
    let sig = build_ts_property_signature(&name, type_ann.as_deref(), &modifiers);

    Some(DefinitionEntry {
        file_id,
        name,
        kind: DefinitionKind::Field,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig),
        modifiers,
        attributes: decorators,
        base_types: Vec::new(),
    })
}

fn extract_ts_property_signature(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")
        .or_else(|| find_child_by_kind(node, "property_identifier"))?;
    let name = node_text(name_node, source).to_string();
    let mut modifiers = Vec::new();
    // Check for readonly
    if find_child_by_kind(node, "readonly").is_some() {
        modifiers.push("readonly".to_string());
    }
    if has_ts_token(node, "?") {
        modifiers.push("optional".to_string());
    }
    let type_ann = extract_type_annotation(node, source);
    let sig = build_ts_property_signature(&name, type_ann.as_deref(), &modifiers);

    Some(DefinitionEntry {
        file_id,
        name,
        kind: DefinitionKind::Property,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig),
        modifiers,
        attributes: Vec::new(),
        base_types: Vec::new(),
    })
}

fn build_ts_property_signature(name: &str, ty: Option<&str>, modifiers: &[String]) -> String {
    let mut signature = name.to_string();
    push_ts_optional_marker(&mut signature, modifiers);
    if let Some(ty) = ty {
        signature.push_str(": ");
        signature.push_str(ty);
    }
    signature
}

fn extract_ts_type_alias_def(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let modifiers = extract_ts_modifiers(node, source);

    // Build signature from the full type alias text (excluding body/semicolon)
    let sig = {
        let text = node_text(node, source);
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };

    Some(DefinitionEntry {
        file_id,
        name,
        kind: DefinitionKind::TypeAlias,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig),
        modifiers,
        attributes: Vec::new(),
        base_types: Vec::new(),
    })
}

fn extract_ts_variable_defs(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
    defs: &mut Vec<DefinitionEntry>,
) {
    // lexical_declaration contains "const"/"let" keyword and variable_declarator(s)
    let mut decl_keyword = String::new();
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i)
            && (child.kind() == "const" || child.kind() == "let" || child.kind() == "var") {
                decl_keyword = node_text(child, source).to_string();
            }
    }

    let mut modifiers = vec![];
    if !decl_keyword.is_empty() {
        modifiers.push(decl_keyword.clone());
    }
    if is_exported(node) {
        modifiers.push("export".to_string());
    }

    for i in 0..node.child_count() {
        if let Some(child) = node.child(i)
            && child.kind() == "variable_declarator"
                && let Some(name_node) = find_child_by_field(child, "name") {
                    let name = node_text(name_node, source).to_string();
                    let type_ann = extract_type_annotation(child, source);
                    let sig = if let Some(ref t) = type_ann {
                        format!("{} {}: {}", decl_keyword, name, t)
                    } else {
                        format!("{} {}", decl_keyword, name)
                    };

                    defs.push(DefinitionEntry {
                        file_id,
                        name,
                        kind: DefinitionKind::Variable,
                        line_start: child.start_position().row as u32 + 1,
                        line_end: child.end_position().row as u32 + 1,
                        parent: parent_name.map(|s| s.to_string()),
                        signature: Some(sig.trim().to_string()),
                        modifiers: modifiers.clone(),
                        attributes: Vec::new(),
                        base_types: Vec::new(),
                    });
                }
    }
}

fn collect_ts_exported_callable_nodes<'tree>(
    declaration: tree_sitter::Node<'tree>,
    source: &str,
    first_definition: usize,
    defs: &mut [DefinitionEntry],
    method_nodes: &mut Vec<(usize, tree_sitter::Node<'tree>)>,
) {
    for index in 0..declaration.child_count() {
        let Some(declarator) = declaration
            .child(index)
            .filter(|child| child.kind() == "variable_declarator")
        else {
            continue;
        };
        let Some(name_node) = find_child_by_field(declarator, "name") else {
            continue;
        };
        let Some(value) = find_child_by_field(declarator, "value")
            .filter(|value| matches!(value.kind(), "arrow_function" | "function_expression"))
        else {
            continue;
        };
        let name = node_text(name_node, source);
        if let Some(definition_index) = defs[first_definition..]
            .iter()
            .position(|definition| definition.name == name)
            .map(|offset| first_definition + offset)
        {
            if !defs[definition_index]
                .modifiers
                .iter()
                .any(|modifier| modifier == "callable")
            {
                defs[definition_index].modifiers.push("callable".to_string());
            }
            method_nodes.push((definition_index, value));
        }
    }
}

fn extract_ts_enum_member(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")
        .or_else(|| find_child_by_kind(node, "property_identifier"))?;
    let name = node_text(name_node, source).to_string();

    // Check for initializer
    let sig = {
        let text = node_text(node, source).trim().to_string();
        if text.is_empty() { None } else { Some(text) }
    };

    Some(DefinitionEntry {
        file_id,
        name,
        kind: DefinitionKind::EnumMember,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: sig,
        modifiers: Vec::new(),
        attributes: Vec::new(),
        base_types: Vec::new(),
    })
}

/// Build a type signature from everything before the body (class_body, object_type, enum_body).
fn build_type_signature(node: tree_sitter::Node, source: &str) -> String {
    let start = node.start_byte();
    let mut end = node.end_byte();
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            match child.kind() {
                "class_body" | "object_type" | "interface_body" | "enum_body" | "{" => {
                    end = child.start_byte();
                    break;
                }
                _ => {}
            }
        }
    }
    let text = &source[start..end];
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Check if a node is directly inside an enum_body (its parent is enum_body).
fn is_inside_enum_body(node: tree_sitter::Node) -> bool {
    if let Some(parent) = node.parent() {
        return parent.kind() == "enum_body";
    }
    false
}

fn ts_arrow_function_value(node: tree_sitter::Node) -> Option<tree_sitter::Node> {
    find_child_by_field(node, "value").filter(|value| value.kind() == "arrow_function")
}

/// Extract an abstract method signature (e.g., `abstract handle(): void;`).
fn extract_ts_abstract_method_sig(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let mut modifiers = extract_ts_modifiers(node, source);
    if !modifiers.contains(&"abstract".to_string()) {
        modifiers.push("abstract".to_string());
    }
    let params = extract_params_text(node, source);
    let return_type = extract_type_annotation(node, source);
    let sig = build_function_signature(
        &ts_method_signature_name(&name, node, source), params.as_deref(), return_type.as_deref(), &modifiers,
    );

    Some(DefinitionEntry {
        file_id,
        name,
        kind: DefinitionKind::Method,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig),
        modifiers,
        attributes: Vec::new(),
        base_types: Vec::new(),
    })
}

/// Extract a method signature from an interface body (e.g., `process(order: Order): Promise<void>;`).
fn extract_ts_method_signature(
    node: tree_sitter::Node,
    source: &str,
    file_id: u32,
    parent_name: Option<&str>,
) -> Option<DefinitionEntry> {
    let name_node = find_child_by_field(node, "name")?;
    let name = node_text(name_node, source).to_string();
    let kind = if is_ts_accessor(node) {
        DefinitionKind::Property
    } else if name == "constructor" && node.parent().is_some_and(|p| p.kind() == "class_body") {
        DefinitionKind::Constructor
    } else {
        DefinitionKind::Method
    };
    let modifiers = extract_ts_modifiers(node, source);
    let params = extract_params_text(node, source);
    let return_type = extract_type_annotation(node, source);
    let sig = build_function_signature(
        &ts_method_signature_name(&name, node, source), params.as_deref(), return_type.as_deref(), &modifiers,
    );

    Some(DefinitionEntry {
        file_id,
        name,
        kind,
        line_start: node.start_position().row as u32 + 1,
        line_end: node.end_position().row as u32 + 1,
        parent: parent_name.map(|s| s.to_string()),
        signature: Some(sig),
        modifiers,
        attributes: Vec::new(),
        base_types: Vec::new(),
    })
}

// ─── Angular inject() extraction ────────────────────────────────────

/// Extract field types from Angular `inject()` patterns in class bodies.
///
/// Supports two patterns:
/// - **Field initializer**: `private zone = inject(NgZone);`
/// - **Constructor assignment**: `this.store = inject(Store);` inside constructor body
///
/// Handles generic type arguments: `inject(Store<AppState>)` → extracts `"Store"`.
fn extract_ts_inject_types(
    node: tree_sitter::Node,
    source: &str,
    class_field_types: &mut HashMap<String, HashMap<String, String>>,
) {
    let kind = node.kind();
    match kind {
        "class_declaration" | "abstract_class_declaration" => {
            let class_name = find_child_by_field(node, "name")
                .map(|n| node_text(n, source).to_string());
            if let (Some(class_name), Some(body)) = (class_name, find_child_by_kind(node, "class_body")) {
                extract_inject_from_class_body(body, source, &class_name, class_field_types);
            }
            // Don't recurse further for nested classes — they'll be handled by their own match
        }
        _ => {}
    }

    // Recurse into children to find all class declarations
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            extract_ts_inject_types(child, source, class_field_types);
        }
    }
}

/// Walk a class body looking for inject() patterns.
fn extract_inject_from_class_body(
    body: tree_sitter::Node,
    source: &str,
    class_name: &str,
    class_field_types: &mut HashMap<String, HashMap<String, String>>,
) {
    for i in 0..body.child_count() {
        if let Some(child) = body.child(i) {
            match child.kind() {
                // Pattern 1: Field initializer — `private zone = inject(NgZone);`
                "public_field_definition" => {
                    if let Some((field_name, type_name)) = extract_inject_from_field(child, source) {
                        class_field_types
                            .entry(class_name.to_string())
                            .or_default()
                            .insert(field_name, type_name);
                    }
                }
                // Pattern 2: Constructor assignment — `this.store = inject(Store);`
                "method_definition" => {
                    let is_constructor = find_child_by_field(child, "name")
                        .map(|n| node_text(n, source) == "constructor")
                        .unwrap_or(false);
                    if is_constructor
                        && let Some(stmt_block) = find_child_by_kind(child, "statement_block") {
                            extract_inject_from_statement_block(stmt_block, source, class_name, class_field_types);
                        }
                }
                _ => {}
            }
        }
    }
}

/// Extract inject() from a field initializer: `private zone = inject(NgZone);`
fn extract_inject_from_field(node: tree_sitter::Node, source: &str) -> Option<(String, String)> {
    // Get field name
    let name_node = find_child_by_field(node, "name")
        .or_else(|| find_child_by_kind(node, "property_identifier"))?;
    let field_name = node_text(name_node, source).to_string();

    // Get the value (initializer)
    let value_node = find_child_by_field(node, "value")?;

    // Check if it's a call_expression with function name "inject"
    extract_inject_class_name(value_node, source)
        .map(|type_name| (field_name, type_name))
}

/// Extract inject() assignments from a statement block (constructor body).
/// Looks for: `this.fieldName = inject(ClassName);`
fn extract_inject_from_statement_block(
    block: tree_sitter::Node,
    source: &str,
    class_name: &str,
    class_field_types: &mut HashMap<String, HashMap<String, String>>,
) {
    for i in 0..block.child_count() {
        if let Some(child) = block.child(i) {
            // expression_statement → assignment_expression
            if child.kind() == "expression_statement" {
                for j in 0..child.child_count() {
                    if let Some(expr) = child.child(j)
                        && expr.kind() == "assignment_expression"
                            && let Some((field_name, type_name)) = extract_inject_from_assignment(expr, source) {
                                class_field_types
                                    .entry(class_name.to_string())
                                    .or_default()
                                    .insert(field_name, type_name);
                            }
                }
            }
        }
    }
}

/// Extract inject() from an assignment expression: `this.store = inject(Store)`
fn extract_inject_from_assignment(node: tree_sitter::Node, source: &str) -> Option<(String, String)> {
    // Left side should be member_expression: this.fieldName
    let left = find_child_by_field(node, "left")?;
    if left.kind() != "member_expression" {
        return None;
    }
    let obj = find_child_by_field(left, "object")?;
    if node_text(obj, source).trim() != "this" && obj.kind() != "this" {
        return None;
    }
    let prop = find_child_by_field(left, "property")?;
    let field_name = node_text(prop, source).to_string();

    // Right side should be inject(ClassName)
    let right = find_child_by_field(node, "right")?;
    let type_name = extract_inject_class_name(right, source)?;

    Some((field_name, type_name))
}

/// Check if a node is a call_expression to `inject(ClassName)` and extract the class name.
/// Handles generic type params: `inject(Store<AppState>)` → `"Store"`.
fn extract_inject_class_name(node: tree_sitter::Node, source: &str) -> Option<String> {
    if node.kind() != "call_expression" {
        return None;
    }

    // Check function name is "inject"
    let func = find_child_by_field(node, "function").or_else(|| node.child(0))?;
    if node_text(func, source).trim() != "inject" {
        return None;
    }

    // Get arguments
    let args = find_child_by_kind(node, "arguments")?;

    // Find the first real argument (skip parentheses and commas)
    for k in 0..args.child_count() {
        if let Some(arg) = args.child(k)
            && arg.is_named() {
                let arg_text = node_text(arg, source).trim().to_string();
                // Strip generic type params: Store<AppState> → Store
                let base_name = arg_text
                    .split('<')
                    .next()
                    .unwrap_or(&arg_text)
                    .trim()
                    .to_string();
                if !base_name.is_empty() {
                    return Some(base_name);
                }
            }
    }
    None
}

// ─── Call-site extraction ───────────────────────────────────────────

/// Read the receiver type without treating the displayed `?` as part of the name.
fn parse_ts_field_type(sig: &str, name: &str) -> Option<String> {
    let suffix = sig.strip_prefix(name)?;
    let type_str = suffix.strip_prefix('?').unwrap_or(suffix).strip_prefix(':')?;
    let base_type = type_str.split('<').next()?.trim();
    (!base_type.is_empty()).then(|| base_type.to_string())
}

/// Extract parameter names and types from a TS constructor signature.
/// TS format: `constructor(private userService: UserService, logger: Logger)`
fn extract_ts_constructor_param_types(sig: &str) -> Vec<(String, String)> {
    let mut result = Vec::new();
    let start = match sig.find('(') {
        Some(i) => i + 1,
        None => return result,
    };
    let end = match sig.rfind(')') {
        Some(i) => i,
        None => return result,
    };
    if start >= end {
        return result;
    }

    let params_str = &sig[start..end];
    for param in params_str.split(',') {
        let param = param.trim();
        if param.is_empty() {
            continue;
        }
        // TS params: "private readonly name: Type" or "name: Type"
        let parts: Vec<&str> = param.splitn(2, ':').collect();
        if parts.len() == 2 {
            let name_part = parts[0].trim();
            let type_part = parts[1].trim();
            // Last word of name_part is the param name (skip modifiers)
            let name = name_part
                .split_whitespace()
                .last()
                .unwrap_or("")
                .to_string();
            let base_type = type_part
                .split('<')
                .next()
                .unwrap_or(type_part)
                .trim()
                .to_string();
            if !name.is_empty() && !base_type.is_empty() {
                result.push((name, base_type));
            }
        }
    }
    result
}

/// Extracts type annotations from local variable declarations in a method body.
/// Handles two patterns:
/// 1. Explicit type annotation: const x: Foo = ...
/// 2. Constructor inference: const x = new Foo(...)
///    Returns a map of variable_name -> base_type.
fn extract_ts_local_var_types(
    body_node: tree_sitter::Node,
    source: &str,
) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    collect_ts_local_var_types(body_node, source, &mut vars);
    vars
}

fn collect_ts_local_var_types(
    node: tree_sitter::Node,
    source: &str,
    vars: &mut HashMap<String, String>,
) {
    match node.kind() {
        "lexical_declaration" | "variable_declaration" => {
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i)
                    && child.kind() == "variable_declarator" {
                        extract_ts_var_declarator_type(child, source, vars);
                    }
            }
        }
        // Don't recurse into nested functions/classes/arrow functions
        "function_declaration" | "arrow_function" | "class_declaration"
        | "method_definition" => return,
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_ts_local_var_types(child, source, vars);
    }
}

fn extract_ts_var_declarator_type(
    node: tree_sitter::Node,
    source: &str,
    vars: &mut HashMap<String, String>,
) {
    // Get variable name
    let name_node = match node.child_by_field_name("name") {
        Some(n) => n,
        None => return,
    };
    let name = node_text(name_node, source).trim().to_string();
    if name.is_empty() { return; }

    // Path 1: explicit type annotation — const x: Foo = ...
    if let Some(type_node) = find_child_by_kind(node, "type_annotation") {
        let type_text = node_text(type_node, source).trim();
        let type_str = type_text.strip_prefix(':').unwrap_or(type_text).trim();
        let base_type = type_str
            .split('<')
            .next()
            .unwrap_or(type_str)
            .trim()
            .to_string();
        if !base_type.is_empty() && base_type.chars().next().is_some_and(|c| c.is_uppercase()) {
            vars.insert(name, base_type);
            return;
        }
    }

    // Path 2: infer from new expression — const x = new Foo(...)
    if let Some(value_node) = node.child_by_field_name("value")
        && let Some(new_type) = extract_type_from_new_expr(value_node, source) {
            vars.insert(name, new_type);
        }
}

/// Extracts the constructor name from a `new_expression` node or its wrapper.
/// Handles: new Foo(), new Foo<T>(), new ns.Foo()
/// Returns the simple class name (last segment, without generics).
fn extract_type_from_new_expr(
    node: tree_sitter::Node,
    source: &str,
) -> Option<String> {
    let new_expr = if node.kind() == "new_expression" {
        Some(node)
    } else {
        find_descendant_by_kind(node, "new_expression")
    };

    let new_expr = new_expr?;
    // In tree-sitter-typescript, new_expression children:
    // child(0) = "new" keyword, child(1) = constructor identifier/member_expression
    let constructor_node = new_expr.child(1)?;
    let text = node_text(constructor_node, source).trim().to_string();

    // Handle ns.Foo → take "Foo" (last segment)
    let simple_name = text.rsplit('.').next().unwrap_or(&text);
    // Strip generics: Foo<T> → Foo
    let base = simple_name
        .split('<')
        .next()
        .unwrap_or(simple_name)
        .trim()
        .to_string();

    if !base.is_empty() && base.chars().next().is_some_and(|c| c.is_uppercase()) {
        Some(base)
    } else {
        None
    }
}

/// Extract call sites from a method/function body node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TsBareCallBindingKind {
    Class { definition_line: u32 },
    SameFile { definition_line: u32, node: usize },
    LocalCallable { definition_line: u32, node: usize },
    DynamicCallableParameter,
    UnresolvedLocal,
    Imported { binding: u32 },
}

#[derive(Clone, Debug)]
struct TsLexicalBinding {
    kind: TsBareCallBindingKind,
    reassigned_at: Vec<usize>,
}

#[derive(Default)]
struct TsLexicalScope {
    parent: Option<usize>,
    bindings: HashMap<String, TsLexicalBinding>,
    function_scope: bool,
}

struct TsCallableDefinition<'tree> {
    name: String,
    parent: Option<String>,
    node: tree_sitter::Node<'tree>,
    line_start: u32,
    line_end: u32,
    is_local: bool,
}

fn ts_callable_signature(callable: &TsCallableDefinition<'_>, source: &str) -> String {
    let params = extract_params_text(callable.node, source).or_else(|| {
        find_child_by_field(callable.node, "parameter")
            .map(|parameter| format!("({})", node_text(parameter, source)))
    });
    let return_type = extract_type_annotation(callable.node, source);
    build_function_signature(
        &callable.name,
        params.as_deref(),
        return_type.as_deref(),
        &[],
    )
}

struct TsLexicalModel<'tree> {
    scopes: Vec<TsLexicalScope>,
    scope_by_node: HashMap<usize, usize>,
    callable_definitions: Vec<TsCallableDefinition<'tree>>,
    named_callable_nodes: std::collections::HashSet<usize>,
    analysis_incomplete: bool,
    imports: Vec<ImportFact>,
}

impl<'tree> TsLexicalModel<'tree> {
    fn new(root: tree_sitter::Node<'tree>) -> Self {
        let mut scope_by_node = HashMap::new();
        scope_by_node.insert(root.id(), 0);
        Self {
            scopes: vec![TsLexicalScope {
                parent: None,
                bindings: HashMap::new(),
                function_scope: true,
            }],
            scope_by_node,
            callable_definitions: Vec::new(),
            named_callable_nodes: std::collections::HashSet::new(),
            analysis_incomplete: false,
            imports: Vec::new(),
        }
    }

    fn add_scope(
        &mut self,
        parent: usize,
        node: tree_sitter::Node<'tree>,
        function_scope: bool,
    ) -> usize {
        let scope = self.scopes.len();
        self.scopes.push(TsLexicalScope {
            parent: Some(parent),
            bindings: HashMap::new(),
            function_scope,
        });
        self.scope_by_node.insert(node.id(), scope);
        scope
    }

    fn insert_binding(&mut self, scope: usize, name: String, kind: TsBareCallBindingKind) {
        if let Some(binding) = self.scopes[scope].bindings.get_mut(&name) {
            binding.kind = TsBareCallBindingKind::UnresolvedLocal;
            return;
        }
        self.scopes[scope].bindings.insert(
            name,
            TsLexicalBinding {
                kind,
                reassigned_at: Vec::new(),
            },
        );
    }

    fn binding_scope(&self, mut scope: usize, name: &str) -> Option<usize> {
        loop {
            if self.scopes[scope].bindings.contains_key(name) {
                return Some(scope);
            }
            scope = self.scopes[scope].parent?;
        }
    }

    fn call_crosses_function_scope(&self, mut scope: usize, binding_scope: usize) -> bool {
        while scope != binding_scope {
            if self.scopes[scope].function_scope {
                return true;
            }
            let Some(parent) = self.scopes[scope].parent else {
                return false;
            };
            scope = parent;
        }
        false
    }

    fn nearest_function_scope(&self, mut scope: usize) -> usize {
        loop {
            if self.scopes[scope].function_scope {
                return scope;
            }
            scope = self.scopes[scope].parent.unwrap_or(0);
        }
    }

    fn classify_bare_call(&self, scope: usize, name: &str, call_start: usize) -> CallSiteKind {
        if self.analysis_incomplete {
            return CallSiteKind::TypeScriptAnalysisIncomplete;
        }
        let Some(binding_scope) = self.binding_scope(scope, name) else {
            return CallSiteKind::TypeScriptUnknownGlobal;
        };
        let Some(kind) = self.binding_kind_at(scope, binding_scope, name, call_start) else {
            return CallSiteKind::TypeScriptUnresolvedLocal;
        };
        match kind {
            TsBareCallBindingKind::SameFile { definition_line, .. } => {
                CallSiteKind::TypeScriptSameFile { definition_line }
            }
            TsBareCallBindingKind::LocalCallable { definition_line, .. } => {
                CallSiteKind::TypeScriptLocalCallable { definition_line }
            }
            TsBareCallBindingKind::DynamicCallableParameter => {
                CallSiteKind::TypeScriptDynamicCallableParameter
            }
            TsBareCallBindingKind::Class { .. } | TsBareCallBindingKind::UnresolvedLocal => {
                CallSiteKind::TypeScriptUnresolvedLocal
            }
            TsBareCallBindingKind::Imported { binding } => {
                CallSiteKind::TypeScriptModuleCall { binding, member: false }
            }
        }
    }

    fn binding_kind_at(&self, scope: usize, binding_scope: usize, name: &str, call_start: usize)
        -> Option<TsBareCallBindingKind>
    {
        let binding = self.scopes[binding_scope].bindings.get(name)?;
        let may_run_after_reassignment = self.call_crosses_function_scope(scope, binding_scope)
            && !binding.reassigned_at.is_empty();
        (!may_run_after_reassignment
            && !binding.reassigned_at.iter().any(|&assignment_start| assignment_start <= call_start))
            .then_some(binding.kind)
    }

    fn scope_for_node(&self, node: tree_sitter::Node, fallback: usize) -> usize {
        self.scope_by_node.get(&node.id()).copied().unwrap_or(fallback)
    }
}

fn collect_ts_binding_names(
    node: tree_sitter::Node,
    source: &str,
    names: &mut Vec<String>,
    depth: usize,
    analysis_incomplete: &mut bool,
) {
    if depth > MAX_TYPESCRIPT_AST_RECURSION_DEPTH {
        warn_ast_depth_exceeded_at(
            "typescript",
            node,
            MAX_TYPESCRIPT_AST_RECURSION_DEPTH,
        );
        *analysis_incomplete = true;
        return;
    }
    match node.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => {
            names.push(node_text(node, source).to_string());
            return;
        }
        "pair_pattern" => {
            if let Some(value) = find_child_by_field(node, "value") {
                collect_ts_binding_names(
                    value,
                    source,
                    names,
                    depth + 1,
                    analysis_incomplete,
                );
            }
            return;
        }
        "member_expression" | "subscript_expression" => return,
        _ => {}
    }

    if let Some(pattern) = find_child_by_field(node, "pattern")
        .or_else(|| find_child_by_field(node, "name"))
        .or_else(|| find_child_by_field(node, "left"))
        .or_else(|| find_child_by_field(node, "argument"))
    {
        collect_ts_binding_names(
            pattern,
            source,
            names,
            depth + 1,
            analysis_incomplete,
        );
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_ts_binding_names(
            child,
            source,
            names,
            depth + 1,
            analysis_incomplete,
        );
    }
}

fn ts_binding_names(
    node: tree_sitter::Node,
    source: &str,
    model: &mut TsLexicalModel<'_>,
) -> Vec<String> {
    let mut names = Vec::new();
    collect_ts_binding_names(
        node,
        source,
        &mut names,
        0,
        &mut model.analysis_incomplete,
    );
    names.sort();
    names.dedup();
    names
}

fn ts_reassignment_may_repeat(node: tree_sitter::Node) -> bool {
    let mut ancestor = node.parent();
    while let Some(parent) = ancestor {
        match parent.kind() {
            "for_statement" | "for_in_statement" | "for_of_statement"
            | "while_statement" | "do_statement" => return true,
            "function_declaration" | "method_definition" | "function_expression"
            | "arrow_function" => return false,
            _ => ancestor = parent.parent(),
        }
    }
    false
}

fn register_ts_parameters(
    callable: tree_sitter::Node,
    source: &str,
    scope: usize,
    model: &mut TsLexicalModel,
) {
    if let Some(parameters) = find_child_by_kind(callable, "formal_parameters") {
        let mut cursor = parameters.walk();
        for parameter in parameters.named_children(&mut cursor) {
            for name in ts_binding_names(parameter, source, model) {
                model.insert_binding(scope, name, TsBareCallBindingKind::DynamicCallableParameter);
            }
        }
    } else if callable.kind() == "arrow_function"
        && let Some(parameter) = find_child_by_field(callable, "parameter")
    {
        for name in ts_binding_names(parameter, source, model) {
            model.insert_binding(scope, name, TsBareCallBindingKind::DynamicCallableParameter);
        }
    }
}

fn has_ts_token(node: tree_sitter::Node, kind: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| child.kind() == kind)
}

fn ts_module_name<'a>(node: tree_sitter::Node, source: &'a str) -> &'a str {
    let text = node_text(node, source);
    if node.kind() == "string" {
        text.get(1..text.len().saturating_sub(1)).unwrap_or("")
    } else {
        text
    }
}

fn collect_ts_imports(node: tree_sitter::Node, source: &str) -> Vec<ImportFact> {
    let Some(clause) = find_child_by_kind(node, "import_clause") else { return Vec::new() };
    let module = node.child_by_field_name("source")
        .map_or("", |node| ts_module_name(node, source));
    let type_only = has_ts_token(node, "type");
    let binding = |local: &str, name: &str, kind, type_only| ImportFact {
        module: module.to_owned(),
        local: local.to_owned(),
        name: name.to_owned(),
        kind,
        type_only,
    };
    let mut imports = Vec::new();
    let mut cursor = clause.walk();
    for child in clause.named_children(&mut cursor) {
        match child.kind() {
            "identifier" => imports.push(binding(
                node_text(child, source), "default", ImportKind::Default, type_only,
            )),
            "namespace_import" => {
                if let Some(local) = find_child_by_kind(child, "identifier") {
                    imports.push(binding(node_text(local, source), "*", ImportKind::Namespace, type_only));
                }
            }
            "named_imports" => {
                let mut cursor = child.walk();
                for spec in child.named_children(&mut cursor).filter(|node| node.kind() == "import_specifier") {
                    if let Some(name) = spec.child_by_field_name("name") {
                        let local = spec.child_by_field_name("alias").unwrap_or(name);
                        imports.push(binding(
                            node_text(local, source), ts_module_name(name, source),
                            ImportKind::Named, type_only || has_ts_token(spec, "type"),
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    imports
}

struct AngularRootCollector<'a, 'tree> {
    source: &'a str,
    model: &'a TsLexicalModel<'tree>,
    root: tree_sitter::Node<'tree>,
    visited_routes: std::collections::HashSet<usize>,
    facts: Vec<AngularRootFact>,
}

/// Collects statically written Angular route and bootstrap component references.
/// Framework entry points count only when imported from their Angular package.
fn collect_angular_roots<'tree>(
    root: tree_sitter::Node<'tree>,
    source: &str,
    model: &TsLexicalModel<'tree>,
) -> Vec<AngularRootFact> {
    let mut collector = AngularRootCollector {
        source,
        model,
        root,
        visited_routes: std::collections::HashSet::new(),
        facts: Vec::new(),
    };
    if !model.analysis_incomplete && model.imports.iter().any(|fact| fact.module.starts_with("@angular/")) {
        collector.walk(root, 0);
    }
    let mut facts = collector.facts;
    facts.sort_by_key(|fact| fact.line);
    facts
}

impl<'tree> AngularRootCollector<'_, 'tree> {
    fn line(node: tree_sitter::Node) -> u32 {
        node.start_position().row as u32 + 1
    }

    fn scope(&self, node: tree_sitter::Node) -> usize {
        let mut current = Some(node);
        while let Some(candidate) = current {
            if let Some(&scope) = self.model.scope_by_node.get(&candidate.id()) {
                return scope;
            }
            current = candidate.parent();
        }
        0
    }

    fn binding(&self, node: tree_sitter::Node, name: &str) -> Option<(usize, TsBareCallBindingKind)> {
        let scope = self.scope(node);
        let owner = self.model.binding_scope(scope, name)?;
        Some((owner, self.model.binding_kind_at(scope, owner, name, node.start_byte())?))
    }

    /// Whether the identifier is an unshadowed import of `name` from `module`.
    fn is_angular_import(&self, node: tree_sitter::Node, module: &str, name: &str) -> bool {
        (node.kind() == "identifier" || node.kind() == "type_identifier")
            && matches!(
                self.binding(node, node_text(node, self.source)),
                Some((_, TsBareCallBindingKind::Imported { binding }))
                    if self.model.imports.get(binding as usize).is_some_and(|fact| {
                        fact.module == module && fact.name == name && fact.kind == ImportKind::Named
                    })
            )
    }

    fn walk(&mut self, node: tree_sitter::Node<'tree>, depth: usize) {
        if depth > MAX_TYPESCRIPT_AST_RECURSION_DEPTH {
            return;
        }
        match node.kind() {
            "variable_declarator" => {
                if let (Some(annotation), Some(value)) =
                    (find_child_by_field(node, "type"), find_child_by_field(node, "value"))
                {
                    self.typed_routes(annotation, value);
                }
            }
            "as_expression" | "satisfies_expression" => {
                if let (Some(value), Some(annotation)) = (node.named_child(0), node.named_child(1)) {
                    self.typed_routes(annotation, value);
                }
            }
            "call_expression" => self.call(node),
            "decorator" => self.decorator(node),
            _ => {}
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.walk(child, depth + 1);
        }
    }

    fn typed_routes(&mut self, annotation: tree_sitter::Node<'tree>, value: tree_sitter::Node<'tree>) {
        let annotation = if annotation.kind() == "type_annotation" {
            match annotation.named_child(0) {
                Some(child) => child,
                None => return,
            }
        } else {
            annotation
        };
        let router = "@angular/router";
        let element = match annotation.kind() {
            "type_identifier" if self.is_angular_import(annotation, router, "Routes") => Some(false),
            "type_identifier" if self.is_angular_import(annotation, router, "Route") => Some(true),
            "array_type" => annotation.named_child(0)
                .filter(|inner| inner.kind() == "type_identifier" && self.is_angular_import(*inner, router, "Route"))
                .map(|_| false),
            "generic_type" => {
                let name = find_child_by_field(annotation, "name");
                let argument = find_child_by_field(annotation, "type_arguments")
                    .and_then(|arguments| arguments.named_child(0));
                (name.is_some_and(|name| node_text(name, self.source) == "Array")
                    && argument.is_some_and(|argument| {
                        argument.kind() == "type_identifier" && self.is_angular_import(argument, router, "Route")
                    }))
                .then_some(false)
            }
            _ => None,
        };
        match element {
            Some(true) => self.route(unwrap_ts_expression(value), 0),
            Some(false) => self.routes(value, 0),
            None => {}
        }
    }

    fn call(&mut self, node: tree_sitter::Node<'tree>) {
        let (Some(function), Some(arguments)) =
            (find_child_by_field(node, "function"), find_child_by_field(node, "arguments"))
        else {
            return;
        };
        let Some(first) = arguments.named_child(0) else { return };
        let router = "@angular/router";
        let routes = match function.kind() {
            "identifier" => self.is_angular_import(function, router, "provideRouter"),
            "member_expression" => {
                let object = find_child_by_field(function, "object");
                let property = find_child_by_field(function, "property")
                    .map(|property| node_text(property, self.source));
                matches!(property, Some("forRoot" | "forChild"))
                    && object.is_some_and(|object| self.is_angular_import(object, router, "RouterModule"))
            }
            _ => false,
        };
        if routes {
            self.routes(first, 0);
        } else if function.kind() == "identifier"
            && self.is_angular_import(function, "@angular/platform-browser", "bootstrapApplication")
        {
            let target = self.component_target(unwrap_ts_expression(first));
            self.push(AngularRootEvidence::BootstrapApplication, first, target);
        }
    }

    fn decorator(&mut self, node: tree_sitter::Node<'tree>) {
        let Some(call) = node.named_child(0).filter(|call| call.kind() == "call_expression") else { return };
        let is_ng_module = find_child_by_field(call, "function")
            .is_some_and(|function| self.is_angular_import(function, "@angular/core", "NgModule"));
        let Some(metadata) = is_ng_module
            .then(|| find_child_by_field(call, "arguments").and_then(|arguments| arguments.named_child(0)))
            .flatten()
            .filter(|metadata| metadata.kind() == "object")
        else {
            return;
        };
        // As in routes, only the last `bootstrap` counts and a later spread or
        // unknown computed key may replace it.
        let mut bootstrap = None;
        let mut last_spread = None;
        let mut cursor = metadata.walk();
        for (position, property) in metadata.named_children(&mut cursor).enumerate() {
            match property.kind() {
                "pair" => match angular_root_pair_key(property, self.source) {
                    Ok(Some(key)) if key == "bootstrap" => {
                        bootstrap = Some((position, property, find_child_by_field(property, "value")));
                    }
                    Ok(_) => {}
                    Err(()) => last_spread = Some((position, property)),
                },
                "shorthand_property_identifier" if node_text(property, self.source) == "bootstrap" => {
                    bootstrap = Some((position, property, None));
                }
                "method_definition" => match angular_root_method_name(property, self.source) {
                    Ok(Some(name)) if name == "bootstrap" => bootstrap = Some((position, property, None)),
                    Ok(_) => {}
                    Err(()) => last_spread = Some((position, property)),
                },
                "spread_element" => last_spread = Some((position, property)),
                _ => {}
            }
        }
        match (bootstrap, last_spread) {
            (Some((position, _, _)), Some((spread_position, spread))) if spread_position > position => {
                self.push(AngularRootEvidence::NgModuleBootstrap, spread, AngularRootTarget::Dynamic);
            }
            (None, Some((_, spread))) => {
                self.push(AngularRootEvidence::NgModuleBootstrap, spread, AngularRootTarget::Dynamic);
            }
            (Some((_, property, value)), _) => {
                let Some(value) = value.map(unwrap_ts_expression) else {
                    self.push(AngularRootEvidence::NgModuleBootstrap, property, AngularRootTarget::Dynamic);
                    return;
                };
                if value.kind() != "array" {
                    self.push(AngularRootEvidence::NgModuleBootstrap, value, AngularRootTarget::Dynamic);
                    return;
                }
                let mut elements = value.walk();
                for element in value.named_children(&mut elements).filter(|element| element.kind() != "comment") {
                    let target = self.component_target(unwrap_ts_expression(element));
                    self.push(AngularRootEvidence::NgModuleBootstrap, element, target);
                }
            }
            (None, None) => {}
        }
    }

    /// A route array, or a same-file root-scope variable holding one.
    fn routes(&mut self, node: tree_sitter::Node<'tree>, depth: usize) {
        let node = unwrap_ts_expression(node);
        if depth > MAX_TYPESCRIPT_AST_RECURSION_DEPTH {
            return;
        }
        if node.kind() == "identifier" {
            if let Some((0, _)) = self.binding(node, node_text(node, self.source))
                && let Some(value) = self.root_variable_value(node_text(node, self.source))
            {
                self.routes(value, depth + 1);
            }
            return;
        }
        if node.kind() != "array" || !self.visited_routes.insert(node.id()) {
            return;
        }
        let mut cursor = node.walk();
        for element in node.named_children(&mut cursor) {
            let element = unwrap_ts_expression(element);
            if element.kind() == "object" {
                self.route(element, depth + 1);
            }
        }
    }

    fn root_variable_value(&self, name: &str) -> Option<tree_sitter::Node<'tree>> {
        let mut cursor = self.root.walk();
        let declarations: Vec<_> = self.root.named_children(&mut cursor).collect();
        let mut found = None;
        for statement in declarations {
            let declaration = if statement.kind() == "export_statement" {
                match find_child_by_field(statement, "declaration") {
                    Some(declaration) => declaration,
                    None => continue,
                }
            } else {
                statement
            };
            if !matches!(declaration.kind(), "lexical_declaration" | "variable_declaration") {
                continue;
            }
            let mut declarators = declaration.walk();
            for declarator in declaration.named_children(&mut declarators) {
                if declarator.kind() == "variable_declarator"
                    && find_child_by_field(declarator, "name")
                        .is_some_and(|name_node| name_node.kind() == "identifier" && node_text(name_node, self.source) == name)
                {
                    if found.is_some() {
                        return None;
                    }
                    found = find_child_by_field(declarator, "value");
                }
            }
        }
        found
    }

    fn route(&mut self, node: tree_sitter::Node<'tree>, depth: usize) {
        if node.kind() != "object" || depth > MAX_TYPESCRIPT_AST_RECURSION_DEPTH || !self.visited_routes.insert(node.id()) {
            return;
        }
        // Later properties, spreads and unknown computed keys override earlier
        // ones, so only the last binding of each key counts, and a later
        // override point makes it dynamic.
        let mut component = None;
        let mut load_component = None;
        let mut children = None;
        let mut last_spread = None;
        let mut cursor = node.walk();
        for (position, property) in node.named_children(&mut cursor).enumerate() {
            match property.kind() {
                "pair" => {
                    let Some(value) = find_child_by_field(property, "value") else { continue };
                    let Ok(key) = angular_root_pair_key(property, self.source) else {
                        last_spread = Some((position, property));
                        continue;
                    };
                    match key.as_deref() {
                        Some("component") => {
                            let target = self.component_target(unwrap_ts_expression(value));
                            component = Some((position, property, target));
                        }
                        Some("loadComponent") => {
                            let target = self.lazy_component_target(unwrap_ts_expression(value));
                            load_component = Some((position, property, target));
                        }
                        Some("children") => children = Some((position, Some(value))),
                        _ => {}
                    }
                }
                "shorthand_property_identifier" => match node_text(property, self.source) {
                    "component" => component = Some((position, property, self.identifier_target(property))),
                    "loadComponent" => load_component = Some((position, property, AngularRootTarget::Dynamic)),
                    "children" => children = Some((position, None)),
                    _ => {}
                },
                "method_definition" => match angular_root_method_name(property, self.source) {
                    Ok(Some(name)) => match name.as_str() {
                        "component" => component = Some((position, property, AngularRootTarget::Dynamic)),
                        "loadComponent" => load_component = Some((position, property, AngularRootTarget::Dynamic)),
                        "children" => children = Some((position, None)),
                        _ => {}
                    },
                    Ok(None) => {}
                    Err(()) => last_spread = Some((position, property)),
                },
                "spread_element" => last_spread = Some((position, property)),
                _ => {}
            }
        }
        let overridden = |position: usize| last_spread.is_some_and(|(spread, _)| spread > position);
        let unbound = component.is_none() && load_component.is_none();
        for (evidence, binding) in [
            (AngularRootEvidence::RouteComponent, component),
            (AngularRootEvidence::RouteLoadComponent, load_component),
        ] {
            if let Some((position, property, target)) = binding {
                let target = if overridden(position) { AngularRootTarget::Dynamic } else { target };
                self.push(evidence, property, target);
            }
        }
        if unbound && let Some((_, spread)) = last_spread {
            self.push(AngularRootEvidence::RouteComponent, spread, AngularRootTarget::Dynamic);
        }
        match children {
            Some((position, _)) if overridden(position) => {
                if !unbound && let Some((_, spread)) = last_spread {
                    self.push(AngularRootEvidence::RouteComponent, spread, AngularRootTarget::Dynamic);
                }
            }
            Some((_, Some(value))) => self.routes(value, depth + 1),
            _ => {}
        }
    }

    fn component_target(&self, value: tree_sitter::Node) -> AngularRootTarget {
        if value.kind() == "identifier" {
            self.identifier_target(value)
        } else {
            AngularRootTarget::Dynamic
        }
    }

    fn identifier_target(&self, identifier: tree_sitter::Node) -> AngularRootTarget {
        let name = node_text(identifier, self.source);
        match self.binding(identifier, name) {
            Some((0, TsBareCallBindingKind::Class { .. })) => AngularRootTarget::Local { name: name.to_owned() },
            Some((0, TsBareCallBindingKind::Imported { binding }))
                if self.model.imports.get(binding as usize).is_some_and(|fact| fact.kind != ImportKind::Namespace) =>
            {
                AngularRootTarget::Import { binding }
            }
            _ => AngularRootTarget::Dynamic,
        }
    }

    /// `() => import('m')` or `() => import('m').then(m => m.Name)`.
    fn lazy_component_target(&self, value: tree_sitter::Node) -> AngularRootTarget {
        let body = (value.kind() == "arrow_function")
            .then(|| find_child_by_field(value, "body"))
            .flatten()
            .map(unwrap_ts_expression);
        let Some(body) = body.filter(|body| body.kind() == "call_expression") else {
            return AngularRootTarget::Dynamic;
        };
        if let Some(module) = self.import_call_module(body) {
            return AngularRootTarget::Lazy { module, name: "default".to_owned() };
        }
        let Some(function) = find_child_by_field(body, "function").filter(|function| function.kind() == "member_expression")
        else {
            return AngularRootTarget::Dynamic;
        };
        let module = find_child_by_field(function, "object").and_then(|object| self.import_call_module(object));
        let is_then = find_child_by_field(function, "property")
            .is_some_and(|property| node_text(property, self.source) == "then");
        let selector = find_child_by_field(body, "arguments")
            .filter(|arguments| arguments.named_child_count() == 1)
            .and_then(|arguments| arguments.named_child(0))
            .and_then(|callback| self.module_member_selector(callback));
        match (module, is_then, selector) {
            (Some(module), true, Some(name)) => AngularRootTarget::Lazy { module, name },
            _ => AngularRootTarget::Dynamic,
        }
    }

    fn import_call_module(&self, node: tree_sitter::Node) -> Option<String> {
        if node.kind() != "call_expression" {
            return None;
        }
        let function = find_child_by_field(node, "function")?;
        if function.kind() != "import" {
            return None;
        }
        let arguments = find_child_by_field(node, "arguments")?;
        let argument = (arguments.named_child_count() == 1).then(|| arguments.named_child(0)).flatten()?;
        (argument.kind() == "string")
            .then(|| decode_ts_string_literal(node_text(argument, self.source)))
            .flatten()
            .filter(|module| !module.is_empty())
    }

    /// `m => m.Name` or `(m) => m.Name`.
    fn module_member_selector(&self, callback: tree_sitter::Node) -> Option<String> {
        if callback.kind() != "arrow_function" {
            return None;
        }
        let parameter = match find_child_by_field(callback, "parameter") {
            Some(parameter) => parameter,
            None => {
                let parameters = find_child_by_field(callback, "parameters")?;
                if parameters.named_child_count() != 1 {
                    return None;
                }
                let parameter = parameters.named_child(0)?;
                let pattern = find_child_by_field(parameter, "pattern")?;
                if parameter.kind() != "required_parameter" || find_child_by_field(parameter, "value").is_some() {
                    return None;
                }
                pattern
            }
        };
        if parameter.kind() != "identifier" {
            return None;
        }
        let body = unwrap_ts_expression(find_child_by_field(callback, "body")?);
        if body.kind() != "member_expression" {
            return None;
        }
        let object = find_child_by_field(body, "object")?;
        let property = find_child_by_field(body, "property")?;
        (object.kind() == "identifier"
            && node_text(object, self.source) == node_text(parameter, self.source)
            && property.kind() == "property_identifier")
            .then(|| node_text(property, self.source).to_owned())
    }

    fn push(&mut self, evidence: AngularRootEvidence, node: tree_sitter::Node, target: AngularRootTarget) {
        self.facts.push(AngularRootFact { evidence, line: Self::line(node), target });
    }
}

fn unwrap_ts_expression(mut node: tree_sitter::Node) -> tree_sitter::Node {
    loop {
        match node.kind() {
            "parenthesized_expression" | "as_expression" | "satisfies_expression" | "non_null_expression" => {
                match node.named_child(0) {
                    Some(inner) => node = inner,
                    None => return node,
                }
            }
            _ => return node,
        }
    }
}

fn collect_ts_exports(root: tree_sitter::Node, source: &str, model: &TsLexicalModel) -> Vec<ExportFact> {
    let mut exports = Vec::new();
    let local_export = |name: String| {
        let line = model.scopes[0].bindings.get(&name).and_then(|binding| match binding.kind {
            TsBareCallBindingKind::LocalCallable { definition_line, .. }
            | TsBareCallBindingKind::SameFile { definition_line, .. } if binding.reassigned_at.is_empty() => {
                Some(definition_line)
            }
            _ => None,
        });
        ExportTarget::Local { name, line }
    };
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor).filter(|node| node.kind() == "export_statement") {
        let module = statement.child_by_field_name("source").map(|node| ts_module_name(node, source));
        let type_only = has_ts_token(statement, "type");
        if let Some(clause) = find_child_by_kind(statement, "export_clause") {
            let mut cursor = clause.walk();
            for spec in clause.named_children(&mut cursor).filter(|node| node.kind() == "export_specifier") {
                if let Some(local) = spec.child_by_field_name("name") {
                    let name = ts_module_name(spec.child_by_field_name("alias").unwrap_or(local), source);
                    let local = ts_module_name(local, source).to_owned();
                    exports.push(ExportFact {
                        name: name.to_owned(),
                        target: match module {
                            Some(module) => ExportTarget::Reexport { module: module.to_owned(), name: local },
                            None => local_export(local),
                        },
                        type_only: type_only || has_ts_token(spec, "type"),
                    });
                }
            }
        } else if let Some(namespace) = find_child_by_kind(statement, "namespace_export") {
            if let Some(name) = namespace.named_child(0) {
                exports.push(ExportFact {
                    name: ts_module_name(name, source).to_owned(),
                    target: ExportTarget::Unsupported,
                    type_only,
                });
            }
        } else if let Some(module) = module {
            if has_ts_token(statement, "*") {
                exports.push(ExportFact {
                    name: "*".to_string(), target: ExportTarget::Star(module.to_owned()), type_only,
                });
            }
        } else if let Some(declaration) = statement.child_by_field_name("declaration") {
            let is_default = has_ts_token(statement, "default");
            let type_only = type_only || matches!(declaration.kind(), "interface_declaration" | "type_alias_declaration");
            if let Some(name) = declaration.child_by_field_name("name") {
                let name = node_text(name, source);
                exports.push(ExportFact {
                    name: if is_default { "default" } else { name }.to_owned(),
                    target: local_export(name.to_owned()),
                    type_only,
                });
            } else if matches!(declaration.kind(), "lexical_declaration" | "variable_declaration") {
                let mut cursor = declaration.walk();
                for variable in declaration.named_children(&mut cursor) {
                    if let Some(pattern) = variable.child_by_field_name("name") {
                        let mut names = Vec::new();
                        collect_ts_binding_names(pattern, source, &mut names, 0, &mut false);
                        exports.extend(names.into_iter().map(|name| ExportFact {
                            name: name.clone(), target: local_export(name), type_only,
                        }));
                    }
                }
            }
        } else if has_ts_token(statement, "default") {
            let target = match statement.child_by_field_name("value") {
                Some(value) if value.kind() == "identifier" => {
                    local_export(node_text(value, source).to_owned())
                }
                Some(value) if matches!(value.kind(), "function_expression" | "arrow_function" | "generator_function") =>
                    ExportTarget::Local { name: "default".to_string(), line: Some(value.start_position().row as u32 + 1) },
                _ => ExportTarget::Unsupported,
            };
            exports.push(ExportFact { name: "default".to_string(), target, type_only });
        }
    }
    exports
}

fn collect_ts_lexical_scopes<'tree>(
    node: tree_sitter::Node<'tree>,
    source: &str,
    scope: usize,
    class_name: Option<&str>,
    model: &mut TsLexicalModel<'tree>,
    depth: usize,
) {
    if depth > MAX_TYPESCRIPT_AST_RECURSION_DEPTH {
        warn_ast_depth_exceeded_at(
            "typescript",
            node,
            MAX_TYPESCRIPT_AST_RECURSION_DEPTH,
        );
        model.analysis_incomplete = true;
        return;
    }
    match node.kind() {
        "class_declaration" | "abstract_class_declaration" => {
            let nested_class_name = find_child_by_field(node, "name")
                .map(|name| node_text(name, source).to_string());
            if let Some(name) = &nested_class_name {
                model.insert_binding(scope, name.clone(), TsBareCallBindingKind::Class {
                    definition_line: node.start_position().row as u32 + 1,
                });
            }
            let class_name = nested_class_name.as_deref().or(class_name);
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                collect_ts_lexical_scopes(
                    child,
                    source,
                    scope,
                    class_name,
                    model,
                    depth + 1,
                );
            }
            return;
        }
        "function_declaration" => {
            let name = find_child_by_field(node, "name")
                .map(|name| node_text(name, source).to_string())
                .unwrap_or_default();
            if !name.is_empty() {
                let definition_line = node.start_position().row as u32 + 1;
                let kind = if scope == 0 {
                    TsBareCallBindingKind::SameFile { definition_line, node: node.id() }
                } else {
                    TsBareCallBindingKind::LocalCallable { definition_line, node: node.id() }
                };
                model.insert_binding(scope, name.clone(), kind);
                model.named_callable_nodes.insert(node.id());
                if scope != 0 {
                    model.callable_definitions.push(TsCallableDefinition {
                        name: name.clone(),
                        parent: class_name.map(str::to_string),
                        node,
                        line_start: definition_line,
                        line_end: node.end_position().row as u32 + 1,
                        is_local: true,
                    });
                }
            }
            let function_scope = model.add_scope(scope, node, true);
            register_ts_parameters(node, source, function_scope, model);
            if let Some(body) = find_child_by_kind(node, "statement_block") {
                collect_ts_lexical_scopes(
                    body,
                    source,
                    function_scope,
                    class_name,
                    model,
                    depth + 1,
                );
            }
            return;
        }
        "method_definition" | "function_expression" | "generator_function" | "arrow_function" => {
            let scope = if matches!(node.kind(), "function_expression" | "generator_function")
                && let Some(name) = node.child_by_field_name("name")
                && !name.is_missing()
            {
                // The expression name shadows outer bindings, but not its parameters.
                let name_scope = model.add_scope(scope, name, false);
                model.insert_binding(name_scope, node_text(name, source).to_string(),
                    TsBareCallBindingKind::UnresolvedLocal);
                name_scope
            } else {
                scope
            };
            let callable_scope = model.add_scope(scope, node, true);
            register_ts_parameters(node, source, callable_scope, model);
            if let Some(body) = find_child_by_kind(node, "statement_block")
                .or_else(|| find_child_by_field(node, "body"))
            {
                collect_ts_lexical_scopes(
                    body,
                    source,
                    callable_scope,
                    class_name,
                    model,
                    depth + 1,
                );
            }
            return;
        }
        "for_in_statement" | "for_of_statement" => {
            let loop_scope = model.add_scope(scope, node, false);
            let left = find_child_by_field(node, "left");
            if let Some(left) = left {
                for name in ts_binding_names(left, source, model) {
                    model.insert_binding(loop_scope, name, TsBareCallBindingKind::UnresolvedLocal);
                }
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if left.is_some_and(|left| left.id() == child.id()) {
                    continue;
                }
                collect_ts_lexical_scopes(
                    child,
                    source,
                    loop_scope,
                    class_name,
                    model,
                    depth + 1,
                );
            }
            return;
        }
        "for_statement" => {
            let loop_scope = model.add_scope(scope, node, false);
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                collect_ts_lexical_scopes(
                    child,
                    source,
                    loop_scope,
                    class_name,
                    model,
                    depth + 1,
                );
            }
            return;
        }

        "statement_block" => {
            let block_scope = model.add_scope(scope, node, false);
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                collect_ts_lexical_scopes(
                    child,
                    source,
                    block_scope,
                    class_name,
                    model,
                    depth + 1,
                );
            }
            return;
        }
        "catch_clause" => {
            let catch_scope = model.add_scope(scope, node, false);
            if let Some(parameter) = find_child_by_field(node, "parameter") {
                for name in ts_binding_names(parameter, source, model) {
                    model.insert_binding(catch_scope, name, TsBareCallBindingKind::UnresolvedLocal);
                }
            }
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                collect_ts_lexical_scopes(
                    child,
                    source,
                    catch_scope,
                    class_name,
                    model,
                    depth + 1,
                );
            }
            return;
        }
        "import_statement" => {
            for fact in collect_ts_imports(node, source) {
                let binding = model.imports.len() as u32;
                model.insert_binding(scope, fact.local.clone(), TsBareCallBindingKind::Imported { binding });
                model.imports.push(fact);
            }
            return;
        }
        "lexical_declaration" | "variable_declaration" => {
            let mut keyword_cursor = node.walk();
            let declaration_scope = if node
                .children(&mut keyword_cursor)
                .any(|child| child.kind() == "var")
            {
                model.nearest_function_scope(scope)
            } else {
                scope
            };
            let mut declarator_cursor = node.walk();
            for declarator in node
                .children(&mut declarator_cursor)
                .filter(|child| child.kind() == "variable_declarator")
            {
                let Some(name_node) = find_child_by_field(declarator, "name") else {
                    continue;
                };
                let names = ts_binding_names(name_node, source, model);
                if names.is_empty() {
                    continue;
                }
                let value = find_child_by_field(declarator, "value");
                let callable = name_node.kind() == "identifier"
                    && names.len() == 1
                    && value.is_some_and(|value| {
                        matches!(value.kind(), "arrow_function" | "function_expression")
                    });
                if let Some(value) = value.filter(|_| callable) {
                    let name = names[0].clone();
                    let definition_line = declarator.start_position().row as u32 + 1;
                    let kind = if declaration_scope == 0 {
                        TsBareCallBindingKind::SameFile { definition_line, node: value.id() }
                    } else {
                        TsBareCallBindingKind::LocalCallable { definition_line, node: value.id() }
                    };
                    model.insert_binding(declaration_scope, name.clone(), kind);
                    model.named_callable_nodes.insert(value.id());
                    model.callable_definitions.push(TsCallableDefinition {
                        name,
                        parent: class_name.map(str::to_string),
                        node: value,
                        line_start: definition_line,
                        line_end: value.end_position().row as u32 + 1,
                        is_local: declaration_scope != 0 || !is_exported(node),
                    });
                    collect_ts_lexical_scopes(
                        value,
                        source,
                        declaration_scope,
                        class_name,
                        model,
                        depth + 1,
                    );
                } else {
                    for name in names {
                        model.insert_binding(
                            declaration_scope,
                            name,
                            TsBareCallBindingKind::UnresolvedLocal,
                        );
                    }
                    if let Some(value) = value {
                        collect_ts_lexical_scopes(
                            value,
                            source,
                            declaration_scope,
                            class_name,
                            model,
                            depth + 1,
                        );
                    }
                }
            }
            return;
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_ts_lexical_scopes(
            child,
            source,
            scope,
            class_name,
            model,
            depth + 1,
        );
    }
}

fn collect_ts_reassignments(
    node: tree_sitter::Node,
    source: &str,
    scope: usize,
    model: &mut TsLexicalModel,
    depth: usize,
) {
    if depth > MAX_TYPESCRIPT_AST_RECURSION_DEPTH {
        warn_ast_depth_exceeded_at(
            "typescript",
            node,
            MAX_TYPESCRIPT_AST_RECURSION_DEPTH,
        );
        model.analysis_incomplete = true;
        return;
    }
    let scope = model.scope_for_node(node, scope);
    let reassigned = match node.kind() {
        "assignment_expression" | "augmented_assignment_expression" => {
            find_child_by_field(node, "left")
        }
        "update_expression" => {
            find_child_by_field(node, "argument").or_else(|| node.named_child(0))
        }
        _ => None,
    };
    if let Some(reassigned) = reassigned {
        let assignment_start = if ts_reassignment_may_repeat(node) {
            0
        } else {
            node.start_byte()
        };
        for name in ts_binding_names(reassigned, source, model) {
            if let Some(binding_scope) = model.binding_scope(scope, &name) {
                model.scopes[binding_scope].bindings.get_mut(&name)
                    .expect("binding scope must contain binding")
                    .reassigned_at
                    .push(assignment_start);
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_ts_reassignments(child, source, scope, model, depth + 1);
    }
}

fn build_ts_lexical_model<'tree>(
    root: tree_sitter::Node<'tree>,
    source: &str,
) -> TsLexicalModel<'tree> {
    let mut model = TsLexicalModel::new(root);
    collect_ts_lexical_scopes(root, source, 0, None, &mut model, 0);
    collect_ts_reassignments(root, source, 0, &mut model, 0);
    model
}


fn extract_ts_call_sites(
    method_node: tree_sitter::Node,
    source: &str,
    class_name: &str,
    field_types: &HashMap<String, String>,
    lexical_model: &TsLexicalModel,
    definition_by_callable_node: &HashMap<usize, usize>,
) -> (Vec<CallSite>, Vec<Option<TsInvocationShape>>) {
    let mut calls = Vec::new();
    if lexical_model.analysis_incomplete {
        calls.push((CallSite {
            method_name: "<ast-depth-limit>".to_string(),
            receiver_type: None,
            line: method_node.start_position().row as u32 + 1,
            call_kind: CallSiteKind::TypeScriptAnalysisIncomplete,
            receiver_is_generic: false,
        }, None));
    }

    // Find the body (statement_block for methods/functions, or walk the whole node)
    let body = find_child_by_kind(method_node, "statement_block")
        .or_else(|| find_child_by_kind(method_node, "arrow_function"))
        .unwrap_or(method_node);

    let mut combined_types = field_types.clone();
    for (name, type_name) in extract_ts_parameter_types(method_node, source) {
        combined_types.insert(name, type_name);
    }

    let local_vars = extract_ts_local_var_types(body, source);
    for (name, type_name) in local_vars {
        combined_types.entry(name).or_insert(type_name);
    }

    let callable_root = find_child_by_field(method_node, "value")
        .filter(|value| matches!(value.kind(), "arrow_function" | "function_expression"))
        .unwrap_or(method_node);
    let callable_scope = lexical_model.scope_for_node(callable_root, 0);
    let walk_context = TsInvocationWalkContext {
        source,
        class_name,
        field_types: &combined_types,
        lexical_model,
        definition_by_callable_node,
        root_callable_node: callable_root.id(),
        static_context: (method_node.kind() == "method_definition")
            .then(|| has_ts_token(method_node, "static")),
    };
    walk_ts_for_invocations(body, callable_scope, &walk_context, &mut calls, 0);

    calls.sort_by(|(a, _), (b, _)| {
        a.line
            .cmp(&b.line)
            .then_with(|| a.call_kind.jsx_column().cmp(&b.call_kind.jsx_column()))
            .then_with(|| a.method_name.cmp(&b.method_name))
            .then_with(|| a.receiver_type.cmp(&b.receiver_type))
    });
    calls.dedup_by(|(a, a_shape), (b, b_shape)| {
        a.line == b.line && a.method_name == b.method_name
            && a.receiver_type == b.receiver_type && a_shape == b_shape
            && a.call_kind.jsx_column() == b.call_kind.jsx_column()
    });

    calls.into_iter().unzip()
}

fn extract_ts_parameter_types(
    method_node: tree_sitter::Node,
    source: &str,
) -> HashMap<String, String> {
    let mut parameter_types = HashMap::new();
    let Some(parameters) = find_child_by_field(method_node, "parameters")
        .or_else(|| find_child_by_kind(method_node, "formal_parameters"))
    else {
        return parameter_types;
    };

    let mut cursor = parameters.walk();
    for parameter in parameters.named_children(&mut cursor) {
        if !matches!(parameter.kind(), "required_parameter" | "optional_parameter") {
            continue;
        }
        let Some(pattern) = find_child_by_field(parameter, "pattern")
            .or_else(|| find_child_by_field(parameter, "name"))
        else {
            continue;
        };
        if pattern.kind() != "identifier" {
            continue;
        }
        let Some(type_node) = find_child_by_field(parameter, "type") else {
            continue;
        };
        let name = node_text(pattern, source).trim();
        if !name.is_empty()
            && let Some(type_name) = extract_ts_declared_receiver_type(type_node, source)
        {
            parameter_types.insert(name.to_string(), type_name);
        }
    }

    parameter_types
}

fn extract_ts_declared_receiver_type(
    type_node: tree_sitter::Node,
    source: &str,
) -> Option<String> {
    match type_node.kind() {
        "type_annotation" | "parenthesized_type" => type_node
            .named_child(0)
            .and_then(|child| extract_ts_declared_receiver_type(child, source)),
        "type_identifier" => normalize_ts_receiver_name(node_text(type_node, source)),
        "nested_type_identifier" | "generic_type" => find_child_by_field(type_node, "name")
            .and_then(|name| extract_ts_declared_receiver_type(name, source)),
        "union_type" => {
            let mut resolved_type: Option<String> = None;
            let mut cursor = type_node.walk();
            for member in type_node.named_children(&mut cursor) {
                let member_text = node_text(member, source).trim();
                if matches!(member_text, "null" | "undefined") {
                    continue;
                }
                let member_type = extract_ts_declared_receiver_type(member, source)?;
                if let Some(ref current_type) = resolved_type {
                    if !current_type.eq_ignore_ascii_case(&member_type) {
                        return None;
                    }
                } else {
                    resolved_type = Some(member_type);
                }
            }
            resolved_type
        }
        _ => None,
    }
}

fn normalize_ts_receiver_name(type_name: &str) -> Option<String> {
    let name = type_name.trim().rsplit('.').next().unwrap_or(type_name).trim();
    if !name.is_empty() && name.chars().next().is_some_and(|character| character.is_uppercase()) {
        Some(name.to_string())
    } else {
        None
    }
}

struct TsInvocationWalkContext<'a, 'tree> {
    source: &'a str,
    class_name: &'a str,
    field_types: &'a HashMap<String, String>,
    lexical_model: &'a TsLexicalModel<'tree>,
    definition_by_callable_node: &'a HashMap<usize, usize>,
    root_callable_node: usize,
    static_context: Option<bool>,
}

fn walk_ts_for_invocations(
    node: tree_sitter::Node,
    scope: usize,
    context: &TsInvocationWalkContext<'_, '_>,
    calls: &mut Vec<(CallSite, Option<TsInvocationShape>)>,
    depth: usize,
) {
    if depth > MAX_TYPESCRIPT_AST_RECURSION_DEPTH {
        warn_ast_depth_exceeded_at(
            "typescript",
            node,
            MAX_TYPESCRIPT_AST_RECURSION_DEPTH,
        );
        if !calls
            .iter()
            .any(|(call, _)| call.call_kind == CallSiteKind::TypeScriptAnalysisIncomplete)
        {
            calls.push((CallSite {
                method_name: "<ast-depth-limit>".to_string(),
                receiver_type: None,
                line: node.start_position().row as u32 + 1,
                call_kind: CallSiteKind::TypeScriptAnalysisIncomplete,
                receiver_is_generic: false,
            }, None));
        }
        return;
    }
    let scope = context.lexical_model.scope_for_node(node, scope);
    if node.id() != context.root_callable_node
        && context.lexical_model.named_callable_nodes.contains(&node.id())
    {
        return;
    }

    match node.kind() {
        "call_expression" => {
            if let Some(call) = extract_ts_call(
                node,
                context.source,
                context.class_name,
                context.field_types,
                context.lexical_model,
                scope,
            ) {
                let shape = match call.call_kind {
                    CallSiteKind::TypeScriptMember => {
                        let mut shape = ts_invocation_shape(node, context.source, None);
                        shape.static_receiver = ts_static_member_receiver(node, scope, context);
                        Some(shape)
                    }
                    CallSiteKind::TypeScriptSameFile { .. }
                    | CallSiteKind::TypeScriptLocalCallable { .. }
                    | CallSiteKind::TypeScriptModuleCall { .. } => {
                        Some(ts_invocation_shape(node, context.source, None))
                    }
                    _ => None,
                };
                calls.push((call, shape));
            }
        }
        "new_expression" => {
            if let Some(call) = extract_ts_new_expression(node, context.source) {
                let model = context.lexical_model;
                let shape = (!model.analysis_incomplete).then(|| {
                    let binding_scope = model.binding_scope(scope, &call.method_name)?;
                    let kind = model.binding_kind_at(scope, binding_scope, &call.method_name, node.start_byte())?;
                    let TsBareCallBindingKind::Class { definition_line } = kind else { return None };
                    Some(ts_invocation_shape(node, context.source, Some(definition_line)))
                }).flatten();
                calls.push((call, shape));
            }
        }
        "jsx_opening_element" | "jsx_self_closing_element" => {
            if let Some(call) = extract_ts_jsx_site(node, scope, context) {
                calls.push((call, None));
            }
        }
        _ => {}
    }

    fn extract_ts_jsx_site(
        opening: tree_sitter::Node,
        scope: usize,
        context: &TsInvocationWalkContext<'_, '_>,
    ) -> Option<CallSite> {
        let tag = opening.child_by_field_name("name")?;
        let source = context.source;
        let (name, receiver) = match tag.kind() {
            "identifier" => {
                let name = node_text(tag, source);
                if name.starts_with(|ch: char| ch.is_ascii_lowercase()) || name.contains('-') {
                    return None;
                }
                (name, None)
            }
            "member_expression" => {
                let member = tag.child_by_field_name("property")?;
                (node_text(member, source), tag.child_by_field_name("object"))
            }
            _ => (node_text(tag, source), Some(tag)),
        };
        let model = context.lexical_model;
        let binding = |name| {
            if model.analysis_incomplete || tag.has_error() { return None; }
            let owner = model.binding_scope(scope, name)?;
            model.binding_kind_at(scope, owner, name, opening.start_byte())
        };
        let target = match receiver {
            Some(object) if object.kind() == "identifier" => {
                match binding(node_text(object, source)) {
                    Some(TsBareCallBindingKind::Imported { binding })
                        if model.imports[binding as usize].kind == ImportKind::Namespace => {
                            TsJsxTarget::Import { binding, member: true }
                        }
                    _ => TsJsxTarget::Unresolved,
                }
            }
            None => match binding(name) {
                Some(TsBareCallBindingKind::Imported { binding })
                    if model.imports[binding as usize].kind != ImportKind::Namespace => {
                        TsJsxTarget::Import { binding, member: false }
                    }
                Some(TsBareCallBindingKind::SameFile { node, .. }
                    | TsBareCallBindingKind::LocalCallable { node, .. }) => {
                    context.definition_by_callable_node.get(&node)
                        .and_then(|&ordinal| u32::try_from(ordinal).ok())
                        .map_or(TsJsxTarget::Unresolved, TsJsxTarget::Local)
                }
                _ => TsJsxTarget::Unresolved,
            },
            _ => TsJsxTarget::Unresolved,
        };
        let position = opening.start_position();
        Some(CallSite {
            method_name: name.to_string(),
            receiver_type: None,
            line: position.row as u32 + 1,
            call_kind: CallSiteKind::TypeScriptJsx { column: position.column as u32 + 1, target },
            receiver_is_generic: false,
        })
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk_ts_for_invocations(child, scope, context, calls, depth + 1);
    }
}

fn ts_invocation_shape(
    node: tree_sitter::Node, source: &str, constructor_owner_line: Option<u32>,
) -> TsInvocationShape {
    let arguments = match node.child_by_field_name("arguments") {
        Some(args) if args.kind() == "template_string" => {
            let mut cursor = args.walk();
            Some(std::iter::once(0).chain(args.named_children(&mut cursor)
                .filter(|part| part.kind() == "template_substitution")
                .map(|part| {
                    let mut cursor = part.walk();
                    part.named_children(&mut cursor).find(|child| child.kind() != "comment")
                        .map_or(0, |arg| ts_argument_primitive_mask(arg, source))
                })).collect())
        }
        Some(args) => {
            let mut cursor = args.walk();
            args.named_children(&mut cursor)
                .filter(|arg| arg.kind() != "comment")
                .map(|arg| (arg.kind() != "spread_element").then(|| ts_argument_primitive_mask(arg, source)))
                .collect()
        }
        None => Some(Vec::new()),
    };
    TsInvocationShape {
        constructor_owner_line,
        static_receiver: None,
        has_type_arguments: node.child_by_field_name("type_arguments").is_some(),
        arguments,
    }
}

fn ts_argument_primitive_mask(node: tree_sitter::Node, source: &str) -> u8 {
    match node.kind() {
        "string" | "template_string" => TS_STRING,
        "number" if !node_text(node, source).ends_with('n') => TS_NUMBER,
        "true" | "false" => TS_BOOLEAN,
        _ => 0,
    }
}

fn ts_static_member_receiver(
    node: tree_sitter::Node, scope: usize, context: &TsInvocationWalkContext<'_, '_>,
) -> Option<bool> {
    let object = node.child_by_field_name("function")?.child_by_field_name("object")?;
    match object.kind() {
        "this" => context.static_context,
        "new_expression" => Some(false),
        "identifier" => {
            let model = context.lexical_model;
            let name = node_text(object, context.source);
            let binding_scope = model.binding_scope(scope, name)?;
            if matches!(model.binding_kind_at(scope, binding_scope, name, node.start_byte()),
                Some(TsBareCallBindingKind::Class { .. }))
            {
                Some(true)
            } else {
                context.field_types.get(name)
                    .filter(|ty| !ty.starts_with("typeof ")).map(|_| false)
            }
        }
        _ => None,
    }
}

/// Extract a call site from a call_expression node.
fn extract_ts_call(
    node: tree_sitter::Node,
    source: &str,
    class_name: &str,
    field_types: &HashMap<String, String>,
    lexical_model: &TsLexicalModel,
    scope: usize,
) -> Option<CallSite> {
    let func_node = find_child_by_field(node, "function").or_else(|| node.child(0))?;
    let line = node.start_position().row as u32 + 1;

    match func_node.kind() {
        "identifier" => {
            let method_name = node_text(func_node, source).to_string();
            let call_kind = lexical_model.classify_bare_call(
                scope,
                &method_name,
                node.start_byte(),
            );
            Some(CallSite {
                method_name,
                receiver_type: None,
                line,
                call_kind,
                receiver_is_generic: false,
            })
        }
        "member_expression" => extract_ts_member_call(
            func_node,
            source,
            class_name,
            field_types,
            lexical_model,
            scope,
            line,
        ),
        _ => None,
    }
}

/// Extract a call site from a member_expression (e.g., `this.method()`, `service.method()`).
fn extract_ts_member_call(
    member_node: tree_sitter::Node,
    source: &str,
    class_name: &str,
    field_types: &HashMap<String, String>,
    lexical_model: &TsLexicalModel,
    scope: usize,
    line: u32,
) -> Option<CallSite> {
    let property_node = find_child_by_field(member_node, "property")?;
    let method_name = node_text(property_node, source).to_string();

    let object_node =
        find_child_by_field(member_node, "object").or_else(|| member_node.child(0))?;
    let call_kind = if object_node.kind() == "identifier" {
        let receiver_name = node_text(object_node, source);
        let has_known_type = field_types.contains_key(receiver_name)
            || receiver_name.chars().next().is_some_and(char::is_uppercase);
        match lexical_model.classify_bare_call(scope, receiver_name, member_node.start_byte()) {
            CallSiteKind::TypeScriptModuleCall { binding, .. } => {
                CallSiteKind::TypeScriptModuleCall { binding, member: true }
            }
            CallSiteKind::TypeScriptAnalysisIncomplete => {
                CallSiteKind::TypeScriptAnalysisIncomplete
            }
            CallSiteKind::TypeScriptUnknownGlobal if !has_known_type => {
                CallSiteKind::TypeScriptUnknownGlobal
            }
            CallSiteKind::TypeScriptDynamicCallableParameter if !has_known_type => {
                CallSiteKind::TypeScriptDynamicCallableParameter
            }
            CallSiteKind::TypeScriptUnresolvedLocal
            | CallSiteKind::TypeScriptSameFile { .. }
            | CallSiteKind::TypeScriptLocalCallable { .. }
                if !has_known_type => CallSiteKind::TypeScriptUnresolvedLocal,
            _ => CallSiteKind::TypeScriptMember,
        }
    } else {
        CallSiteKind::TypeScriptMember
    };
    // Preserve receiver telemetry even when the typed call kind suppresses an edge.
    let receiver_type = resolve_ts_receiver_type(object_node, source, class_name, field_types);

    Some(CallSite {
        method_name,
        receiver_type,
        line,
        call_kind,
        receiver_is_generic: false,
    })
}

fn resolve_known_ts_receiver_type(
    object_node: tree_sitter::Node,
    source: &str,
    class_name: &str,
    field_types: &HashMap<String, String>,
) -> Option<String> {
    if object_node.kind() == "identifier" {
        let name = node_text(object_node, source).trim();
        return field_types.get(name).cloned();
    }

    resolve_ts_receiver_type(object_node, source, class_name, field_types)
}

fn resolve_matching_ts_receiver_types(
    left: tree_sitter::Node,
    right: tree_sitter::Node,
    source: &str,
    class_name: &str,
    field_types: &HashMap<String, String>,
) -> Option<String> {
    let left_type = resolve_known_ts_receiver_type(left, source, class_name, field_types)?;
    let right_type = resolve_known_ts_receiver_type(right, source, class_name, field_types)?;
    left_type
        .eq_ignore_ascii_case(&right_type)
        .then_some(left_type)
}

fn ts_has_direct_child_kind(node: tree_sitter::Node, kind: &str) -> bool {
    (0..node.child_count())
        .any(|index| node.child(index).is_some_and(|child| child.kind() == kind))
}

/// Resolve the type of a receiver expression.
fn resolve_ts_receiver_type(
    object_node: tree_sitter::Node,
    source: &str,
    class_name: &str,
    field_types: &HashMap<String, String>,
) -> Option<String> {
    let text = node_text(object_node, source).trim();

    match object_node.kind() {
        "this" => {
            if class_name.is_empty() {
                None
            } else {
                Some(class_name.to_string())
            }
        }
        "identifier" => {
            if let Some(type_name) = field_types.get(text) {
                Some(type_name.clone())
            } else {
                // Preserve receiver name regardless of case (e.g., "dbSession", "UserService")
                Some(text.to_string())
            }
        }
        "new_expression" => extract_type_from_new_expr(object_node, source),
        "parenthesized_expression" => object_node.named_child(0).and_then(|inner| {
            resolve_known_ts_receiver_type(inner, source, class_name, field_types)
        }),
        "ternary_expression" => {
            let consequence = find_child_by_field(object_node, "consequence")?;
            let alternative = find_child_by_field(object_node, "alternative")?;
            resolve_matching_ts_receiver_types(
                consequence,
                alternative,
                source,
                class_name,
                field_types,
            )
        }
        "binary_expression" if ts_has_direct_child_kind(object_node, "??") => {
            let left = find_child_by_field(object_node, "left")?;
            let right = find_child_by_field(object_node, "right")?;
            resolve_matching_ts_receiver_types(
                left,
                right,
                source,
                class_name,
                field_types,
            )
        }
        "member_expression" => {
            // Handle this.service.method() — object is this.service
            let inner_object = find_child_by_field(object_node, "object")?;
            let inner_property = find_child_by_field(object_node, "property")?;
            let inner_obj_text = node_text(inner_object, source).trim();

            if inner_obj_text == "this" || inner_object.kind() == "this" {
                let prop_name = node_text(inner_property, source);
                field_types.get(prop_name).cloned()
            } else {
                None
            }
        }
        _ => {
            if text == "this" {
                if class_name.is_empty() {
                    None
                } else {
                    Some(class_name.to_string())
                }
            } else {
                None
            }
        }
    }
}

// ─── Code stats computation ─────────────────────────────────────────

fn compute_code_stats_typescript(
    method_node: tree_sitter::Node,
    _source: &str,
) -> CodeStats {
    let mut stats = CodeStats {
        cyclomatic_complexity: 1, // base complexity
        param_count: count_parameters_typescript(method_node),
        ..Default::default()
    };

    // Find body node — statement_block for methods/functions, or arrow body
    let body = find_child_by_kind(method_node, "statement_block")
        .or_else(|| {
            // For arrow functions assigned to fields: public_field_definition -> value -> arrow_function -> body
            find_child_by_field(method_node, "value")
                .and_then(|v| if v.kind() == "arrow_function" {
                    find_child_by_kind(v, "statement_block")
                        .or(Some(v)) // expression body arrow
                } else {
                    None
                })
        });

    if let Some(body_node) = body {
        walk_code_stats(body_node, &[], 0, 0, &mut stats, &TYPESCRIPT_CODE_STATS_CONFIG);
    }

    // callCount is filled separately from call_sites after invocations walk
    stats
}

pub(crate) fn count_parameters_typescript(method_node: tree_sitter::Node) -> u8 {
    // Direct formal_parameters child
    let count = find_child_by_kind(method_node, "formal_parameters")
        .or_else(|| {
            // For arrow function fields: public_field_definition -> value -> arrow_function -> formal_parameters
            find_child_by_field(method_node, "value")
                .filter(|v| v.kind() == "arrow_function")
                .and_then(|v| find_child_by_kind(v, "formal_parameters"))
        })
        .map(count_named_children)
        .unwrap_or(0);
    super::tree_sitter_utils::saturate_count_to_u8(count, "typescript_formal_parameters")
}

// walk_code_stats_typescript removed — replaced by unified walk_code_stats() in tree_sitter_utils.rs
// with TYPESCRIPT_CODE_STATS_CONFIG.

/// Extract a call site from a new_expression node (e.g., `new SomeClass()`).
fn extract_ts_new_expression(node: tree_sitter::Node, source: &str) -> Option<CallSite> {
    // new_expression: find the constructor identifier
    let type_node = find_child_by_field(node, "constructor").or_else(|| {
        for i in 0..node.child_count() {
            if let Some(child) = node.child(i)
                && child.kind() == "identifier" {
                    return Some(child);
                }
        }
        None
    })?;

    let type_text = node_text(type_node, source);
    // Check for generics BEFORE stripping: new Map<K,V>() → is_generic = true
    // Also check the full new_expression text for type_arguments child node
    let is_generic = type_text.contains('<') || {
        // tree-sitter may separate generics into a type_arguments child node
        let mut found = false;
        for i in 0..node.child_count() {
            if let Some(child) = node.child(i)
                && child.kind() == "type_arguments" {
                    found = true;
                    break;
                }
        }
        found
    };
    let type_name = type_text.split('<').next().unwrap_or(type_text).trim();

    if type_name.is_empty() {
        return None;
    }

    Some(CallSite {
        method_name: type_name.to_string(),
        receiver_type: Some(type_name.to_string()),
        line: node.start_position().row as u32 + 1,
        call_kind: Default::default(),
        receiver_is_generic: is_generic,
    })
}