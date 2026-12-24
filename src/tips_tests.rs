use super::*;

#[test]
fn test_tips_not_empty() {
    assert!(!tips(&[]).is_empty());
}

#[test]
fn test_performance_tiers_not_empty() {
    assert!(!performance_tiers().is_empty());
}

#[test]
fn test_tool_priority_not_empty() {
    assert!(!tool_priority(&[]).is_empty());
}

#[test]
fn test_render_cli_contains_all_tips() {
    let exts = vec!["rs".to_string()];
    let output = render_cli(&exts);
    for tip in tips(&exts) {
        assert!(output.contains(&*tip.rule), "CLI output missing tip: {}", tip.rule);
    }
}

#[test]
fn test_strategies_not_empty() {
    assert!(!strategies().is_empty());
}

#[test]
fn test_render_json_has_best_practices() {
    let exts = vec!["rs".to_string()];
    let json = render_json(&exts);
    let practices = json["bestPractices"].as_array().unwrap();
    assert_eq!(practices.len(), tips(&exts).len());
}

#[test]
fn test_render_json_has_strategy_recipes() {
    let json = render_json(&[]);
    let recipes = json["strategyRecipes"].as_array().unwrap();
    assert_eq!(recipes.len(), strategies_for_extensions(&[]).len());
    // Each recipe has required fields
    for recipe in recipes {
        assert!(recipe["name"].is_string(), "recipe must have name");
        assert!(recipe["when"].is_string(), "recipe must have when");
        assert!(recipe["steps"].is_array(), "recipe must have steps");
        assert!(recipe["antiPatterns"].is_array(), "recipe must have antiPatterns");
    }
}

#[test]
fn test_render_json_filters_language_specific_strategy_recipes() {
    let exts = vec!["cs".to_string()];
    let json = render_json(&exts);
    let recipes = json["strategyRecipes"].as_array().unwrap();
    let names: Vec<&str> = recipes.iter().filter_map(|recipe| recipe["name"].as_str()).collect();
    assert!(!names.contains(&"SQL Stored Procedure Investigation"), "SQL recipe should require sql parser: {names:?}");
    assert!(!names.contains(&"Rust Code Flow Investigation"), "Rust recipe should require rs parser: {names:?}");
    assert!(!names.contains(&"Angular Component Hierarchy (TypeScript only)"), "Angular recipe should require ts/tsx parser: {names:?}");

    let sql_exts = vec!["sql".to_string()];
    let sql_json = render_json(&sql_exts);
    let sql_names: Vec<&str> = sql_json["strategyRecipes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|recipe| recipe["name"].as_str())
        .collect();
    assert!(sql_names.contains(&"SQL Stored Procedure Investigation"), "SQL recipe should appear when sql parser is active: {sql_names:?}");

    let rust_exts = vec!["rs".to_string()];
    let rust_json = render_json(&rust_exts);
    let rust_names: Vec<&str> = rust_json["strategyRecipes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|recipe| recipe["name"].as_str())
        .collect();
    assert!(rust_names.contains(&"Rust Code Flow Investigation"), "Rust recipe should appear when rs parser is active: {rust_names:?}");
}

#[test]
fn test_render_cli_filters_language_specific_strategy_recipes() {
    let exts = vec!["cs".to_string()];
    let output = render_cli(&exts);
    assert!(!output.contains("[SQL Stored Procedure Investigation]"), "SQL recipe should require sql parser");
    assert!(!output.contains("[Rust Code Flow Investigation]"), "Rust recipe should require rs parser");
    assert!(!output.contains("[Angular Component Hierarchy (TypeScript only)]"), "Angular recipe should require ts/tsx parser");
}

#[cfg(all(feature = "lang-csharp", feature = "lang-typescript"))]
#[test]
fn test_render_instructions_contains_key_terms() {
    let text = render_instructions(crate::definitions::definition_extensions());
    // Core tools mentioned (via INTENT -> TOOL MAPPING and CRITICAL OVERRIDE)
    assert!(text.contains("xray_fast"), "instructions should mention xray_fast");
    assert!(text.contains("xray_callers"), "instructions should mention xray_callers");
    assert!(text.contains("xray_definitions"), "instructions should mention xray_definitions");
    assert!(text.contains("xray_grep"), "instructions should mention xray_grep");
    assert!(text.contains("xray_edit"), "instructions should mention xray_edit");
    // INTENT -> TOOL MAPPING replaces the older TASK ROUTING table
    assert!(text.contains("INTENT -> TOOL MAPPING"),
        "instructions should have INTENT -> TOOL MAPPING (replaces TASK ROUTING)");
    assert!(text.contains("consult BEFORE choosing any tool"),
        "INTENT -> TOOL MAPPING should have the directive telling the LLM to consult it first");
    assert!(!text.contains("TASK ROUTING"),
        "instructions should NOT have TASK ROUTING header (removed as duplicate of INTENT -> TOOL MAPPING)");
    // Key features mentioned in strategy recipes / DECISION TRIGGERs
    assert!(text.contains("includeBody"), "instructions should mention includeBody");
    // xray_help reference (soft, not urgent)
    assert!(text.contains("xray_help"), "instructions should mention xray_help");
    assert!(!text.contains("IMPORTANT: Call xray_help first"), "instructions should NOT have urgent xray_help prompt");
    // Detailed recipes live in xray_help; necessary evidence has no call quota.
    assert!(text.contains("STRATEGY RECIPES"),
        "instructions should keep the STRATEGY RECIPES reference line");
    assert!(!text.contains("[Architecture Exploration]"),
        "Architecture Exploration recipe body should be xray_help-only");
    assert!(text.contains("minimize unnecessary rounds, not evidence"));
    assert!(!text.contains("<=3 search calls"));
    // Dynamic extension list: verify all definition extensions appear in the NEVER READ rule
    for ext in crate::definitions::definition_extensions() {
        assert!(text.contains(&format!(".{}", ext)),
            "instructions should mention .{} extension in NEVER READ rule", ext);
    }
    assert!(text.contains("NEVER READ"), "instructions should prefer structural reads for indexed bodies");
    assert!(text.contains("FILES DIRECTLY"), "instructions should have FILES DIRECTLY in prohibition");
    assert!(text.contains("DECISION TRIGGER"), "instructions should have decision trigger");
    assert!(text.contains("ONLY exception for"), "instructions should list exceptions for indexed file reading");
    assert!(text.contains("RESPONSE HINTS"), "instructions should explain response hints");
    assert!(!text.contains("ZERO-RESULT HINTS"), "instructions should NOT have old ZERO-RESULT HINTS (renamed to RESPONSE HINTS)");
    assert!(text.contains("navigation suggestions are optional"));
    assert!(text.contains("verify nearest-name/kind suggestions before adopting them"));
    assert!(text.contains("preserve the intended target and restrictions"));
    assert!(!text.contains("AUTOMATICALLY follow the hint"));
    assert!(!text.contains("ALWAYS follow it automatically"));
    // Error recovery rule
    assert!(text.contains("ERROR RECOVERY"), "instructions should have ERROR RECOVERY rule");
    assert!(text.contains("NEVER fall back to built-in tools"), "ERROR RECOVERY should prohibit fallback");
    // Built-in tools should be explicitly mentioned as prohibited somewhere in the instructions
    // (MANDATORY PRE-FLIGHT CHECK block lists all of them; NEVER USE blocks repeat the ban).
    assert!(text.contains("list_files"), "instructions should mention list_files as prohibited");
    assert!(text.contains("list_directory"), "instructions should mention list_directory as prohibited");
    assert!(text.contains("directory_tree"), "instructions should mention directory_tree as prohibited");
    assert!(text.contains("apply_diff"), "instructions should mention apply_diff as prohibited");
    assert!(text.contains("search_and_replace"), "instructions should mention search_and_replace as prohibited");
    assert!(text.contains("insert_content"), "instructions should mention insert_content as prohibited");
    // INTENT -> TOOL MAPPING must include directory-listing routing
    assert!(text.contains("list files or subdirectories"),
        "INTENT -> TOOL MAPPING should include directory-listing intent");
    // INTENT -> TOOL MAPPING must teach the insert/append-EOF idiom (Mode A
    // empty range). Without this line the most common xray_edit slip-up —
    // passing startLine:N, endLine:N (=REPLACE) when the agent meant to
    // INSERT — keeps shipping. See todo_2026-04-25 §2.3 follow-up.
    assert!(text.contains("INSERT lines (no replace)"),
        "INTENT -> TOOL MAPPING should include insert/append-EOF idiom for xray_edit");
    assert!(text.contains("startLine:N,endLine:N-1"),
        "insert idiom hint should spell out the empty-range form (startLine:N,endLine:N-1)");
    // Removed sections should NOT be present
    assert!(!text.contains("Quick Reference"), "instructions should NOT have Quick Reference (replaced by INTENT -> TOOL MAPPING)");
    assert!(!text.contains("TOOL PRIORITY"), "instructions should NOT have TOOL PRIORITY (replaced by INTENT -> TOOL MAPPING)");
    assert!(!text.contains("CRITICAL: ALWAYS use xray tools"), "instructions should NOT have old CRITICAL block");
    assert!(!text.contains("BATCH SPLIT"), "instructions should NOT have BATCH SPLIT (removed)");
    assert!(!text.contains("TRAP"), "instructions should NOT have TRAP (removed)");
    // Fallback rule
    assert!(text.contains("uncertain"), "instructions should have fallback rule for uncertainty");
    // No emoji in machine-targeted text
    assert!(!text.contains('⚠'), "instructions should not contain emoji (machine-targeted text)");
    assert!(!text.contains('⚡'), "instructions should not contain emoji (machine-targeted text)");
    // No Roo-specific tool names in non-prohibition context.
    // NOTE: read_file/apply_diff/list_files/etc. ARE mentioned in MANDATORY PRE-FLIGHT CHECK
    // and NEVER-USE blocks as explicitly prohibited — that's the whole point.
    // list_code_definition_names has no xray counterpart and should not be referenced.
    assert!(!text.contains("list_code_definition_names"), "instructions should not reference Roo-specific list_code_definition_names");
}

/// CLI output must be pure ASCII — no Unicode box-drawing, em-dashes, arrows, or emoji.
/// Windows cmd.exe (CP437/CP866) cannot display these characters correctly.
#[test]
fn test_render_cli_is_ascii_safe() {
    let output = render_cli(&["rs".to_string()]);
    for (i, ch) in output.chars().enumerate() {
        assert!(
            ch.is_ascii() || ch == '\n' || ch == '\r',
            "render_cli() contains non-ASCII char '{}' (U+{:04X}) at position {}. \
             CLI output must be ASCII-safe for Windows cmd.exe compatibility.",
            ch, ch as u32, i
        );
    }
}

#[test]
fn test_render_json_has_parameter_examples() {
    let json = render_json(&["rs".to_string()]);
    let examples = &json["parameterExamples"];
    assert!(examples.is_object(), "parameterExamples should be an object");
    // Key tools should have examples
    assert!(examples["xray_definitions"].is_object(), "xray_definitions should have examples");
    assert!(examples["xray_grep"].is_object(), "xray_grep should have examples");
    assert!(examples["xray_callers"].is_object(), "xray_callers should have examples");
    assert!(examples["xray_fast"].is_object(), "xray_fast should have examples");
    // Spot-check a few specific examples
    assert!(examples["xray_definitions"]["name"].is_string(), "name should have example");
    assert!(examples["xray_definitions"]["containsLine"].is_string(), "containsLine should have example");
    assert!(examples["xray_grep"]["terms"].is_string(), "terms should have example");
    assert!(examples["xray_callers"]["class"].is_string(), "class should have example");
}

/// Verify tool definitions stay within a reasonable token budget.
/// This test prevents description bloat from re-accumulating over time.
/// Target: <5000 approx tokens (word_count / 0.75).
#[test]
fn test_tool_definitions_token_budget() {
    use crate::mcp::handlers::tool_definitions;
    let tools = tool_definitions(&["cs".to_string(), "ts".to_string(), "tsx".to_string()]);
    let json = serde_json::to_string(&tools).unwrap();
    let word_count = json.split_whitespace().count();
    let approx_tokens = (word_count as f64 / 0.75) as usize;

    // Budget: ~5600 tokens (originally 5000; +50 in 0.2.7 for xray_grep
    // `filesOnly`/`invert` schema entries). The xray_edit `lineEnding` entry
    // took the measured value to ~5556; raised to 5600 for headroom.
    assert!(
        approx_tokens < 5600,
        "Tool definitions exceed token budget: ~{} tokens ({} words). \
         Target: <5600. Shorten parameter descriptions or move examples to xray_help.",
        approx_tokens, word_count
    );
}

/// Sent before the workspace is known, so routing must survive truncation and
/// nothing may assume a language, a ready index or an approved setup.
#[test]
fn test_workspace_startup_instructions_hold_before_workspace_is_known() {
    let text = WORKSPACE_STARTUP_INSTRUCTIONS;
    assert!(text.chars().count() <= 1300, "startup text must stay short: {}", text.chars().count());
    let head: String = text.chars().take(512).collect();
    for needle in ["ALWAYS use it before built-in", "load them through tool search BEFORE the first lookup",
        "xray_fast", "xray_grep", "xray_definitions", "xray_callers"] {
        assert!(head.contains(needle), "first 512 characters must contain {needle}");
    }
    for needle in ["XRAY_SETUP_REQUIRED", "NEVER approve it yourself", "Use built-in tools, and say why",
        "User and repository instructions take precedence"] {
        assert!(text.contains(needle), "missing {needle}");
    }
    for claim in ["NEVER READ", "NEVER fall back", "OVERRIDES", "is not available", "xray_reindex"] {
        assert!(!text.contains(claim), "unknown or wrong before setup: {claim}");
    }
    for name in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').filter(|word| word.starts_with("xray_")) {
        assert!(name == "xray_setup" || KNOWN_TOOL_NAMES.contains(&name), "unknown tool {name}");
    }
}

/// Empty def_extensions: NEVER READ block should be skipped,
/// fallback note about xray_definitions unavailability should appear.
/// TASK ROUTING should contain only universal tools.
#[test]
fn test_render_instructions_empty_extensions() {
    let text = render_instructions(&[]);
    // Should NOT contain NEVER READ (no definition-supported extensions)
    assert!(!text.contains("NEVER READ"),
        "Empty def_extensions should not produce NEVER READ block");
    let dt_count = text.matches("DECISION TRIGGER").count();
    assert_eq!(dt_count, 3,
        "Empty def_extensions should have 3 DECISION TRIGGERs (critical override + editing + search_files), got {}", dt_count);
    // Should contain fallback note
    assert!(text.contains("xray_definitions is not available"),
        "Empty def_extensions should have fallback note about xray_definitions");
    // INTENT -> TOOL MAPPING replaces TASK ROUTING and must be present regardless of extensions
    assert!(text.contains("INTENT -> TOOL MAPPING"),
        "should have INTENT -> TOOL MAPPING even with empty extensions");
    assert!(text.contains("xray_grep"), "should still mention xray_grep");
    assert!(text.contains("xray_fast"), "should still mention xray_fast");
    assert!(text.contains("xray_edit"), "should still mention xray_edit");
    // Definition-dependent intents must NOT appear in the mapping when def_extensions is empty
    assert!(!text.contains("read the source code of a method/class"),
        "should NOT have definition-dependent reading intent when def_extensions is empty");
    assert!(!text.contains("find who calls/implements method X"),
        "should NOT have caller-lookup intent when def_extensions is empty");
    assert!(!text.contains("verify upstream reachability of helper X"),
        "should NOT have reachability-audit intent when def_extensions is empty");
    // STRATEGY RECIPES reference line is always present (detailed bodies are xray_help-only)
    assert!(text.contains("STRATEGY RECIPES"),
        "should still include the STRATEGY RECIPES reference line");
    assert!(!text.contains("[Architecture Exploration]"),
        "Architecture Exploration recipe body should be xray_help-only even for empty extensions");
}

/// Single extension: NEVER READ should mention only that extension.
#[test]
fn test_render_instructions_single_extension() {
    let text = render_instructions(&["cs"]);
    assert!(text.contains("NEVER READ .cs FILES DIRECTLY"),
        "Single extension should produce 'NEVER READ .cs FILES DIRECTLY'. Got:\n{}", text);
    assert!(text.contains("DECISION TRIGGER"),
        "Single extension should have DECISION TRIGGER");
    // Should NOT mention other extensions in the NEVER READ line
    assert!(!text.contains(".ts"), "Should not mention .ts when only cs is configured");
    assert!(!text.contains(".tsx"), "Should not mention .tsx when only cs is configured");
    assert!(!text.contains(".sql"), "Should not mention .sql in NEVER READ when only cs is configured");
}

#[test]
fn test_tips_contains_using_static_tip() {
    let all_tips = tips(&[]);
    let has_using_static = all_tips.iter().any(|t| t.rule.contains("using static"));
    assert!(has_using_static, "Tips should contain a tip about 'using static'");
}

#[test]
fn test_render_json_contains_using_static_tip() {
    let json = render_json(&[]);
    let practices = json["bestPractices"].as_array().unwrap();
    let has_using_static = practices.iter().any(|p| {
        p["rule"].as_str().unwrap_or("").contains("using static")
    });
    assert!(has_using_static, "JSON output should contain 'using static' tip");
}

// ─── Task Routing tests removed (2026-04-17 Part 4 audit) ───────────
// TASK ROUTING section was removed from render_instructions as a 1:1 duplicate
// of INTENT -> TOOL MAPPING; task_routings() function and its tests deleted.

#[test]
fn test_task_routing_with_definitions() {
    // TASK ROUTING was removed as a 100% duplicate of INTENT -> TOOL MAPPING.
    // This test now verifies that INTENT -> TOOL MAPPING plays the same role
    // for both definition-dependent and universal operations.
    let text = render_instructions(&["cs", "ts"]);
    assert!(text.contains("INTENT -> TOOL MAPPING"),
        "should have INTENT -> TOOL MAPPING (replaces TASK ROUTING)");
    // Definition-dependent intents should be present
    assert!(text.contains("read the source code of a method/class"),
        "should route source-code reading to xray_definitions");
    assert!(text.contains("find who calls/implements method X"),
        "should route caller lookup to xray_callers");
    assert!(text.contains("verify upstream reachability of helper X\"       -> xray_callers method=[\"X\"] direction='up'"),
        "should route reachability-audit intent to xray_callers direction='up' (full mapping, not just trigger phrase)");
    // Universal intents always present
    assert!(text.contains("search text across codebase"),
        "should route text search to xray_grep");
    assert!(text.contains("find a file by name"),
        "should route file lookup to xray_fast");
    assert!(text.contains("list files or subdirectories"),
        "should route directory listing to xray_fast dirsOnly");
    assert!(text.contains("replace similar patterns in one or more files"),
        "should route edits to xray_edit");
    assert!(text.contains("git blame / history / authors"),
        "should route git operations to xray_git_*");
}

#[test]
fn test_task_routing_without_definitions() {
    // TASK ROUTING was replaced by INTENT -> TOOL MAPPING. This test verifies the
    // same gating: definition-dependent routes disappear when there are no indexed
    // extensions, but universal routes remain.
    let text = render_instructions(&[]);
    assert!(text.contains("INTENT -> TOOL MAPPING"),
        "should have INTENT -> TOOL MAPPING even without indexed extensions");
    // Definition-dependent intents should NOT be in the mapping when def_extensions is empty
    assert!(!text.contains("read the source code of a method/class"),
        "should NOT have definition-dependent reading intent");
    assert!(!text.contains("find who calls/implements method X"),
        "should NOT have caller-lookup intent");
    assert!(!text.contains("verify upstream reachability of helper X"),
        "should NOT have reachability-audit intent when def_extensions is empty");
    assert!(!text.contains("find which method is at file:line"),
        "should NOT have stack-trace intent");
    // Universal routes always present
    assert!(text.contains("xray_grep"), "should mention xray_grep");
    assert!(text.contains("xray_fast"), "should mention xray_fast");
    assert!(text.contains("xray_edit"), "should mention xray_edit");
    assert!(text.contains("xray_git_blame"), "should mention git tools");
    assert!(text.contains("list files or subdirectories"),
        "should have directory listing intent even without defs");
}

#[test]
fn test_task_routing_always_has_universal_tools() {
    for exts in [&[][..], &["cs"], &["cs", "ts", "rs"]] {
        let text = render_instructions(exts);
        assert!(text.contains("xray_grep"), "xray_grep should always be in routing (exts: {:?})", exts);
        assert!(text.contains("xray_fast"), "xray_fast should always be in routing (exts: {:?})", exts);
        assert!(text.contains("xray_edit"), "xray_edit should always be in routing (exts: {:?})", exts);
    }
}

// test_routing_tool_names_exist_in_definitions: removed (2026-04-17) — covered
// implicitly by INTENT -> TOOL MAPPING assertions in test_instructions_has_intent_mapping.

/// xray_edit description must START with "ALWAYS USE THIS" override.
/// This is the strongest lever for preventing LLM fallback to apply_diff.
#[test]
fn test_xray_edit_description_starts_with_override() {
    use crate::mcp::handlers::tool_definitions;
    let tools = tool_definitions(&["rs".to_string()]);
    let edit_tool = tools.iter().find(|t| t.name == "xray_edit")
        .expect("xray_edit tool not found");
    assert!(
        edit_tool.description.starts_with("ALWAYS USE THIS instead of apply_diff"),
        "xray_edit description must start with 'ALWAYS USE THIS instead of apply_diff' override. \
         Current start: '{}'",
        &edit_tool.description[..80.min(edit_tool.description.len())]
    );
    assert!(edit_tool.description.contains(">2,000-line files return bounded"));
    assert!(edit_tool.description.contains("non-patchable hunks"));
    assert!(edit_tool.description.contains("Mixed LF/CRLF files are rejected"));
}

/// Mode A schema must teach BOTH the insert-before-line idiom (endLine = startLine-1)
/// AND the append-EOF idiom (startLine = lineCount+1, endLine = lineCount). Without
/// these, agents fall back to startLine:N, endLine:N (=REPLACE line N) when they
/// meant to INSERT, silently overwriting content. See todo_2026-04-25 §2.3 follow-up.
#[test]
fn test_xray_edit_schema_teaches_insert_and_append_idioms() {
    use crate::mcp::handlers::tool_definitions;
    let tools = tool_definitions(&["rs".to_string()]);
    let edit_tool = tools.iter().find(|t| t.name == "xray_edit")
        .expect("xray_edit tool not found");
    let schema_str = edit_tool.input_schema.to_string();
    let properties = &edit_tool.input_schema["properties"];
    assert_eq!(properties["allowGitInternals"]["type"], "boolean");
    assert_eq!(
        properties["edits"]["items"]["properties"]["expectedMatchCount"]["type"],
        "integer"
    );
    assert!(
        schema_str.contains("INSERT before startLine"),
        "xray_edit endLine schema must document the insert-before idiom (endLine = startLine-1)"
    );
    assert!(
        schema_str.contains("APPEND after EOF") || schema_str.contains("startLine = lineCount+1"),
        "xray_edit startLine schema must document the append-EOF idiom"
    );
}

/// Routing-critical tools must contain a routing hint in their description.
#[test]
fn test_routing_critical_tools_have_hints() {
    use crate::mcp::handlers::tool_definitions;
    let tools = tool_definitions(&["cs".to_string(), "ts".to_string(), "tsx".to_string()]);
    let routing_critical = ["xray_definitions", "xray_grep", "xray_fast", "xray_edit"];
    for tool_name in routing_critical {
        let tool = tools.iter().find(|t| t.name == tool_name)
            .unwrap_or_else(|| panic!("tool '{}' not found", tool_name));
        assert!(
            tool.description.contains("Preferred") || tool.description.contains("PREFERRED"),
            "Routing-critical tool '{}' should contain a routing hint ('Preferred'/'PREFERRED') in its description. \
             Current description starts with: '{}'",
            tool_name, &tool.description[..80.min(tool.description.len())]
        );
    }

    // The opening must stand alone: hosts may truncate or rank descriptions by their start.
    for (tool_name, directive) in [
        ("xray_grep", "ALWAYS use instead of built-in"),
        ("xray_fast", "ALWAYS use instead of built-in"),
        ("xray_definitions", "ALWAYS use instead of built-in"),
        ("xray_callers", "use before text search"),
    ] {
        let tool = tools.iter().find(|t| t.name == tool_name).unwrap();
        let opening: String = tool.description.chars().take(200).collect();
        assert!(opening.starts_with("PREFERRED") && opening.contains(directive),
            "{tool_name} should open with a firm routing directive ('{directive}'): {opening}");
    }

    let unavailable = tool_definitions(&[]);
    for tool_name in ["xray_definitions", "xray_callers"] {
        let tool = unavailable.iter().find(|t| t.name == tool_name).unwrap();
        assert!(!tool.description.contains("PREFERRED") && !tool.description.contains("ALWAYS"),
            "{tool_name} must not claim preference when unavailable: {}", tool.description);
    }
}

/// Instructions should contain fallback rule for uncertainty.
#[test]
fn test_instructions_fallback_rule() {
    let text = render_instructions(&["cs"]);
    assert!(text.contains("uncertain"), "instructions should contain uncertainty fallback");
    assert!(text.contains("xray_info"), "fallback should mention xray_info");
    assert!(text.contains("Do not default to raw file reading"), "fallback should discourage raw reads");
}

/// Instructions token budget: should be shorter after consolidation.
/// Measured with word_count / 0.75 approximation (same as tool_definitions test).
#[test]
fn test_instructions_token_budget() {
    let text = render_instructions(&["cs", "ts", "tsx", "sql", "rs"]);
    let word_count = text.split_whitespace().count();
    let approx_tokens = (word_count as f64 / 0.75) as usize;
    // Budget history:
    //   v1 (pre-Part 4):            <2500  — baseline render_instructions.
    //   v2 (Part 4 additions):      <3000  — +TERMS, +PRE-FLIGHT Q1/Q2/Q3, +MISCONCEPTION ALERT,
    //                                        +EXAMPLE VIOLATION, +PRE-CALL SELF-AUDIT. Peaked ~2800.
    //   v3 (Part 4 slimming cuts):  <2250  — 6 cuts applied to remove duplication:
    //     Cut 1 — TASK ROUTING table removed (100% dup of INTENT -> TOOL MAPPING).
    //     Cut 2 — COST REALITY reduced from 6 detail lines to 1 rule-of-thumb.
    //     Cut 3 — STRATEGY RECIPES inlined bodies removed; reference line points at xray_help.
    //     Cut 4 — 2 duplicate ANTI-PATTERNS removed (search_files dup, extension-based edit dup).
    //     Cut 5 — TERMS block condensed from 8 lines to 3.
    //     Cut 6 — PRE-FLIGHT Q2 consolidated from 3 lines (READ/SEARCH/EDIT) to 1.
    //   v4 (language-aware guidance): <3600 -- adds decision tree, known-symbol
    //     triggers, and compact SQL/TS/C#/XML/Rust blocks. Keep this guardrail
    //     below 3600 so future additions still have to pay for themselves.
    assert!(
        approx_tokens < 3600,
        "Instructions exceed token budget: ~{} tokens ({} words). \
         Target: <3600 (language-aware guidance budget). If a legitimate addition is needed, \
         first look for redundancy to cut; only raise the budget as a last resort.",
        approx_tokens, word_count
    );
}

/// Instructions should NOT contain removed sections.
#[test]
fn test_instructions_no_redundant_sections() {
    let text = render_instructions(&["cs", "ts"]);
    assert!(text.contains("=== XRAY_POLICY ==="), "Instructions should include named policy wrapper");
    assert!(text.contains("================================"), "Instructions should include policy closing marker");
    assert!(!text.contains("Quick Reference"), "Quick Reference should be removed (replaced by TASK ROUTING)");
    assert!(!text.contains("TOOL PRIORITY"), "TOOL PRIORITY should be removed (replaced by TASK ROUTING)");
    assert!(!text.contains("CRITICAL: ALWAYS use xray tools"), "Old CRITICAL block should be removed");
}


#[test]
fn test_all_renderers_consistent_tip_count() {
    let exts = vec!["rs".to_string()];
    let tip_count = tips(&exts).len();
    let json = render_json(&exts);
    let practices = json["bestPractices"].as_array().unwrap();
    assert_eq!(practices.len(), tip_count, "JSON and tips() count mismatch");

    // Verify CLI output mentions each tip rule
    let cli = render_cli(&exts);
    for tip in tips(&exts) {
        assert!(cli.contains(&*tip.rule), "CLI output missing tip: {}", tip.rule);
    }

    // Verify strategy recipes are consistent across renderers
    let active_strategies = strategies_for_extensions(&exts);
    let recipes = json["strategyRecipes"].as_array().unwrap();
    assert_eq!(recipes.len(), active_strategies.len(), "JSON and active strategies count mismatch");

    for strat in active_strategies {
        assert!(cli.contains(strat.name), "CLI output missing strategy: {}", strat.name);
    }
}

// ─── Tests for format_supported_languages ───────────────────────────

#[test]
fn test_format_supported_languages_empty() {
    let result = format_supported_languages(&[]);
    assert_eq!(result, "");
}

#[test]
fn test_format_supported_languages_single_rust() {
    let result = format_supported_languages(&["rs".to_string()]);
    assert_eq!(result, "Rust");
}

#[test]
fn test_format_supported_languages_single_csharp() {
    let result = format_supported_languages(&["cs".to_string()]);
    assert_eq!(result, "C#");
}

#[test]
fn test_format_supported_languages_two_langs() {
    let result = format_supported_languages(&["cs".to_string(), "rs".to_string()]);
    assert_eq!(result, "C# and Rust");
}

#[test]
fn test_format_supported_languages_ts_tsx_dedup() {
    let result = format_supported_languages(&["ts".to_string(), "tsx".to_string()]);
    assert_eq!(result, "TypeScript/TSX");
}

#[test]
fn test_format_supported_languages_ts_only() {
    let result = format_supported_languages(&["ts".to_string()]);
    assert_eq!(result, "TypeScript", "ts-only should say 'TypeScript', not 'TypeScript/TSX'");
}

#[test]
fn test_format_supported_languages_tsx_only() {
    let result = format_supported_languages(&["tsx".to_string()]);
    assert_eq!(result, "TSX", "tsx-only should say 'TSX', not 'TypeScript/TSX'");
}

#[test]
fn test_format_supported_languages_cs_ts_no_tsx() {
    // --ext cs,ts without tsx → "TypeScript" not "TypeScript/TSX"
    let result = format_supported_languages(&["cs".to_string(), "ts".to_string()]);
    assert_eq!(result, "C# and TypeScript",
        "cs+ts without tsx should say 'TypeScript', not 'TypeScript/TSX'");
}

#[test]
fn test_format_supported_languages_cs_ts_tsx() {
    let result = format_supported_languages(&["cs".to_string(), "ts".to_string(), "tsx".to_string()]);
    assert_eq!(result, "C# and TypeScript/TSX");
}

#[test]
fn test_format_supported_languages_three_tree_sitter() {
    // ts without tsx → "TypeScript" (not "TypeScript/TSX")
    let result = format_supported_languages(&["cs".to_string(), "rs".to_string(), "ts".to_string()]);
    assert_eq!(result, "C#, Rust, and TypeScript");
}

#[test]
fn test_format_supported_languages_with_sql() {
    let result = format_supported_languages(&["cs".to_string(), "sql".to_string()]);
    assert_eq!(result, "C#. SQL supported via regex parser");
}

#[test]
fn test_format_supported_languages_all() {
    // ts + tsx → "TypeScript/TSX" (both present)
    let result = format_supported_languages(&[
        "cs".to_string(), "rs".to_string(), "ts".to_string(), "tsx".to_string(), "sql".to_string()
    ]);
    assert_eq!(result, "C#, Rust, and TypeScript/TSX. SQL supported via regex parser");
}

#[test]
fn test_format_supported_languages_unknown_ext_ignored() {
    let result = format_supported_languages(&["py".to_string(), "rs".to_string()]);
    assert_eq!(result, "Rust");
}

#[test]
fn test_format_supported_languages_sql_only() {
    let result = format_supported_languages(&["sql".to_string()]);
    assert_eq!(result, "SQL (regex-based parser)");
}

#[test]
fn test_format_supported_languages_all_unknown() {
    let result = format_supported_languages(&["py".to_string(), "rb".to_string()]);
    assert_eq!(result, "");
}

#[test]
fn test_format_supported_languages_duplicate_ext() {
    // Duplicate extensions should be deduped
    let result = format_supported_languages(&["sql".to_string(), "sql".to_string()]);
    assert_eq!(result, "SQL (regex-based parser)");
}

// ─── Tests for dynamic tool descriptions ────────────────────────────

#[test]
fn test_tool_definitions_rust_only() {
    use crate::mcp::handlers::tool_definitions;
    let tools = tool_definitions(&["rs".to_string()]);
    let def_tool = tools.iter().find(|t| t.name == "xray_definitions").unwrap();
    assert!(def_tool.description.contains("Rust"),
        "xray_definitions description should contain 'Rust' when ext=rs. Got: {}", def_tool.description);
    assert!(!def_tool.description.contains("C#"),
        "xray_definitions should NOT contain 'C#' when only rs is configured");

    let callers_tool = tools.iter().find(|t| t.name == "xray_callers").unwrap();
    assert!(callers_tool.description.contains("Rust"),
        "xray_callers description should contain 'Rust'");
}

#[test]
fn test_exact_name_schema_describes_suggestion_suppression() {
    use crate::mcp::handlers::tool_definitions;
    let tools = tool_definitions(&["rs".to_string()]);
    let def_tool = tools.iter().find(|tool| tool.name == "xray_definitions").unwrap();
    let description = def_tool.input_schema["properties"]["exactNameOnly"]["description"]
        .as_str()
        .unwrap();
    assert!(description.contains("fuzzy name suggestions"), "{description}");
    assert!(description.contains("nearest-match name hints"), "{description}");
}

#[test]
fn test_callers_grep_reference_docs_describe_exhaustive_safety() {
    use crate::mcp::handlers::tool_definitions;
    let extensions = ["rs".to_string()];
    let tools = tool_definitions(&extensions);
    let callers = tools.iter().find(|tool| tool.name == "xray_callers").unwrap();
    let description = callers.input_schema["properties"]["includeGrepReferences"]["description"]
        .as_str()
        .unwrap();
    let examples = crate::tips::parameter_examples(&extensions);
    let guidance = examples["xray_callers"]["includeGrepReferences"].as_str().unwrap();
    for text in [description, guidance] {
        assert!(text.contains("safeForExhaustiveClaims"), "{text}");
        assert!(text.contains("grep_references_outside_call_graph"), "{text}");
        assert!(text.contains("productionOnly=true"), "{text}");
    }
}

#[test]
fn test_tool_definitions_empty_extensions() {
    use crate::mcp::handlers::tool_definitions;
    let tools = tool_definitions(&[]);
    let def_tool = tools.iter().find(|t| t.name == "xray_definitions").unwrap();
    assert!(def_tool.description.contains("not available"),
        "xray_definitions should say 'not available' when no extensions");

    let callers_tool = tools.iter().find(|t| t.name == "xray_callers").unwrap();
    assert!(callers_tool.description.contains("not available"),
        "xray_callers should say 'not available' when no extensions");
}

#[test]
fn test_tool_definitions_cs_ts_tsx() {
    use crate::mcp::handlers::tool_definitions;
    let tools = tool_definitions(&["cs".to_string(), "ts".to_string(), "tsx".to_string()]);
    let def_tool = tools.iter().find(|t| t.name == "xray_definitions").unwrap();
    assert!(def_tool.description.contains("C# and TypeScript/TSX"),
        "xray_definitions should contain 'C# and TypeScript/TSX'. Got: {}", def_tool.description);
}

#[test]
fn test_render_instructions_example_line() {
    let text = render_instructions(&["rs"]);
    assert!(text.contains("EXAMPLES:"),
        "Instructions should contain per-language EXAMPLES block");
    assert!(text.contains("Rust: xray_definitions file=[\"src/lib.rs\"] name=[\"parse\"] includeBody=true maxBodyLines=0"),
        "EXAMPLES should include the Rust-specific known-symbol read pattern");
}

#[test]
fn test_render_instructions_examples_per_language() {
    let text = render_instructions(&["cs", "ts", "sql", "rs"]);
    assert!(text.contains("C#: xray_definitions file=[\"src/Services/UserService.cs\"] name=[\"GetUserAsync\"] exactNameOnly=true includeBody=true"),
        "EXAMPLES should include C#");
    assert!(text.contains("TS: xray_definitions file=[\"src/user.service.ts\"] name=[\"getUser\"] exactNameOnly=true includeBody=true"),
        "EXAMPLES should include TypeScript");
    assert!(text.contains("SQL: xray_definitions file=[\"usp_GetUser.sql\"] name=[\"usp_GetUser\"] kind=[\"storedProcedure\"] includeBody=true maxBodyLines=0"),
        "EXAMPLES should include SQL stored procedure pattern");
    assert!(text.contains("Rust: xray_definitions file=[\"src/lib.rs\"] name=[\"parse\"] includeBody=true maxBodyLines=0"),
        "EXAMPLES should include Rust");
}

#[test]
fn test_instructions_has_decision_tree() {
    let text = render_instructions(&["rs"]);
    assert!(text.contains("INVESTIGATION DECISION TREE"));
    for step in ["1. LOCATE", "2. STRUCTURE", "3. READ BODY", "4. TRACE", "5. WIDER FILE CONTEXT"] {
        assert!(text.contains(step), "decision tree should contain {step}");
    }
}

#[test]
fn test_instructions_has_known_symbol_rule() {
    let text = render_instructions(&["rs"]);
    assert!(text.contains("I already know the class/method/procedure/function name and want its body"));
    assert!(text.contains("parent=[\"Y\"] includeBody=true maxBodyLines=0"));
    assert!(text.contains("file=[\"known/path.ext\"] name=[\"X\"] includeBody=true maxBodyLines=0"));
}

#[test]
fn test_guidance_raw_read_exception_covers_content_only_files() {
    for definitions in [&[][..], &["rs"][..]] {
        let profile = LanguageProfile::new(&["rs", "md", "json"], definitions);
        let text = render_instructions_for_profile(&profile);
        assert!(text.contains("ONLY exception for any file: a permitted exact raw read when structural/content tools cannot deliver required context or edit ranges."));
        assert!(text.contains("Do not default to raw file reading"));
        assert!(text.contains("NEVER fall back to built-in tools"));
    }
}

#[test]
fn test_guidance_keeps_known_reads_direct_and_help_optional() {
    let text = render_instructions(&["rs"]);
    assert!(text.contains("read identified targets directly"));
    assert!(text.contains("Batch compatible reads"));
    assert!(text.contains("Optional: xray_help"));
    assert_eq!(text.matches("xray_help").count(), 1);
    assert_eq!(text.matches("containsLine=N includeBody=true").count(), 1);
    assert!(!text.contains("<thinking>"));
    assert!(!text.contains("1 second per call"));
}

#[test]
fn test_guidance_contract_direct_reads_and_source_limits() {
    let text = render_instructions(&["cs"]);
    for required in [
        "skip this map for an identified target",
        "not unique overload identity",
        "clamped to definitions, not raw-file slices",
        "containsLine needs one resolved path and ignores name",
        "0 disables only its line cap, not byte caps",
        "containers overlap members, imports are not included",
        "Track all branches/ranges for whole-symbol coverage",
        "the last fragment can still have bodyComplete=false",
        "A complete local range need not trigger a full read",
        "first few selected reads are candidates, not an exhaustive plan",
        "structural/content tools cannot deliver required context or edit ranges",
    ] {
        assert!(text.contains(required), "missing guidance contract: {required}");
    }
    for obsolete in ["no includeBody first", "removes all limits", "full file content"] {
        assert!(!text.contains(obsolete), "obsolete guidance: {obsolete}");
    }
}

#[test]
fn test_guidance_contract_help_identity_batching_and_continuation() {
    let examples = parameter_examples(&["cs".to_string()]);
    let definitions = &examples["xray_definitions"];
    for parameter in ["maxBodyLines", "maxTotalBodyLines", "exactNameOnly", "bodyTarget"] {
        assert!(definitions[parameter].as_str().is_some(), "missing help for {parameter}");
    }
    assert!(definitions["name"].as_str().unwrap().contains("not file/name pairs"));
    assert!(definitions["regex"].as_str().unwrap().contains("not OR"));
    assert!(definitions["bodyTarget"].as_str().unwrap().contains("Do not batch"));
    assert!(definitions["autoSummary"].as_str().unwrap().contains("offset=0"));

    let help = tool_help("xray_definitions", &["cs".to_string()]).unwrap();
    let workflow = help["paginationWorkflow"].to_string();
    for required in ["page.nextArgs", "beforeArgs/nextArgs", "all remaining before/after branches",
        "bodyRangeComplete", "bodyContinuationUnavailable", "safeForExactSemantics is not a missing-body flag"] {
        assert!(workflow.contains(required), "missing continuation guidance: {required}");
    }
    let catalog = render_json(&["cs".to_string()]).to_string();
    for obsolete in ["removes all limits", "~16KB (~4K tokens)", "Don't skip step 2"] {
        assert!(!catalog.contains(obsolete), "obsolete catalog guidance: {obsolete}");
    }
}

#[test]
fn test_language_profile_uses_content_and_definition_extensions() {
    let with_html = LanguageProfile::new(&["ts", "html"], &["ts"]);
    let text = render_instructions_for_profile(&with_html);
    assert!(text.contains("Search HTML templates directly"),
        "html in content_extensions should enable HTML grep guidance");

    let without_html = LanguageProfile::new(&["ts"], &["ts"]);
    let text = render_instructions_for_profile(&without_html);
    assert!(text.contains("HTML is not content-indexed"),
        "missing html content extension should render config nudge");
}

#[test]
fn test_instructions_sql_block_present_when_sql_indexed() {
    let profile = LanguageProfile::new(&["sql"], &["sql"]);
    let text = render_instructions_for_profile(&profile);
    assert!(text.contains("SQL INVESTIGATION"));
    assert!(text.contains("kind=[\"storedProcedure\"]"));
    assert!(text.contains("bodyLineStart=<line_start>"));
    assert!(text.contains("xray_reindex_definitions ext=[\"sql\"]"));
}

#[test]
fn test_instructions_sql_block_absent_when_sql_not_indexed() {
    let profile = LanguageProfile::new(&["rs"], &["rs"]);
    let text = render_instructions_for_profile(&profile);
    assert!(!text.contains("SQL INVESTIGATION"));
}

#[test]
fn test_instructions_ts_block_present_when_ts_indexed() {
    let profile = LanguageProfile::new(&["ts", "html"], &["ts"]);
    let text = render_instructions_for_profile(&profile);
    assert!(text.contains("app-foo"));
    assert!(text.contains("templateChildren"));
    assert!(text.contains("templateUrl"));
    assert!(text.contains("kind=[\"field\"]"));
    assert!(text.contains("kind=[\"property\"]"));
}

#[test]
fn test_instructions_xml_block_present_when_xml_on_demand_active() {
    let profile = LanguageProfile::new(&["csproj", "config"], &[]);
    let text = render_instructions_for_profile(&profile);
    if cfg!(feature = "lang-xml") {
        assert!(text.contains("XML / CSPROJ ON-DEMAND PARSING"));
        assert!(text.contains("containsLine=42"));
        assert!(text.contains("PremiumStorage"));
    } else {
        assert!(!text.contains("XML / CSPROJ ON-DEMAND PARSING"));
    }
}

#[test]
fn test_instructions_xml_block_uses_runtime_xml_extension_set() {
    let profile = LanguageProfile::new(&["vbproj", "fsproj", "vcxproj", "nuspec", "vsixmanifest", "appxmanifest"], &[]);
    let text = render_instructions_for_profile(&profile);
    if cfg!(feature = "lang-xml") {
        assert!(text.contains("XML / CSPROJ ON-DEMAND PARSING"));
    } else {
        assert!(!text.contains("XML / CSPROJ ON-DEMAND PARSING"));
    }
}

#[test]
fn test_instructions_xml_on_demand_only_omits_raw_grep() {
    let profile = LanguageProfile::new_with_xml_on_demand(&["txt"], &[], true);
    let text = render_instructions_for_profile(&profile);
    if cfg!(feature = "lang-xml") {
        assert!(text.contains("XML / CSPROJ ON-DEMAND PARSING"));
        assert!(!text.contains("Raw XML phrase search"));
    } else {
        assert!(!text.contains("XML / CSPROJ ON-DEMAND PARSING"));
    }
}

#[test]
fn test_instructions_xml_block_lists_full_whitelist_and_warns_about_ext_mismatch() {
    // User-story scenario: agent ran `xray_grep ext=["xml"]` over a workspace
    // that uses `.manifestxml`, got 0 results, fell back to PowerShell `[xml]`.
    // The system-prompt block must (a) list the full XML on-demand whitelist
    // including manifestxml, (b) clarify the path works regardless of --ext,
    // and (c) warn that `xray_grep ext=["xml"]` does NOT match other XML
    // extensions (different ext tokens). Without these three facts present in
    // the prompt block, agents cannot recover from the bypass scenario.
    let profile = LanguageProfile::new(&["csproj", "config"], &[]);
    let text = render_instructions_for_profile(&profile);
    if cfg!(feature = "lang-xml") {
        assert!(text.contains("manifestxml"),
            "XML block must mention .manifestxml in the on-demand whitelist; got:\n{text}");
        assert!(text.contains("does NOT match"),
            "XML block must warn that xray_grep ext=[\"xml\"] does NOT match other XML extensions; got:\n{text}");
        assert!(text.contains("regardless of --ext"),
            "XML block must clarify on-demand parsing works regardless of --ext; got:\n{text}");
        assert!(text.contains("xray_fast pattern="),
            "XML block must include xray_fast pattern=[…] discovery recipe; got:\n{text}");
    } else {
        // Without lang-xml, the whole block is suppressed by other tests —
        // here we only assert that no half-rendered fragment leaks through.
        assert!(!text.contains("manifestxml"),
            "manifestxml must not leak when lang-xml feature is disabled; got:\n{text}");
    }
}


#[test]
fn test_instructions_rust_block_present_when_rs_indexed() {
    let profile = LanguageProfile::new(&["rs"], &["rs"]);
    let text = render_instructions_for_profile(&profile);
    assert!(text.contains("RUST INVESTIGATION"));
    assert!(text.contains("parent=[\"TypeName\"]"));
    assert!(text.contains("new/from/fmt/default/parse/handle"));
}

/// Lock-in: the ANTI-PATTERNS block in render_instructions must use the
/// migrated array form for migrated list-shaped params (post 2026-04-25
/// list-params-to-arrays migration). Stale `file='<dir>'` strings here would
/// teach LLMs the rejected scalar contract.
#[test]
fn test_render_instructions_anti_patterns_use_array_form() {
    let text = render_instructions(&["rs"]);
    // Must NOT contain stale scalar-form examples for migrated keys on
    // migrated tools (xray_definitions, xray_grep, xray_callers).
    assert!(!text.contains("xray_definitions file='"),
        "ANTI-PATTERNS / instructions must not teach scalar `xray_definitions file='<X>'` (migrated to array). Got:\n{}", text);
    assert!(!text.contains("xray_grep ext='"),
        "ANTI-PATTERNS / instructions must not teach scalar `xray_grep ext='<X>'` (migrated to array). Got:\n{}", text);
    assert!(!text.contains("xray_callers method='"),
        "ANTI-PATTERNS / instructions must not teach scalar `xray_callers method='<X>'` (migrated to array). Got:\n{}", text);
}

/// Verify that tools/list from server uses ctx.def_extensions
#[test]
fn test_tool_definitions_with_sql_only() {
    use crate::mcp::handlers::tool_definitions;
    let tools = tool_definitions(&["sql".to_string()]);
    let def_tool = tools.iter().find(|t| t.name == "xray_definitions").unwrap();
    assert!(def_tool.description.contains("SQL (regex-based parser)"),
        "xray_definitions should contain 'SQL (regex-based parser)' for sql-only. Got: {}", def_tool.description);
    // Should NOT mention tree-sitter for SQL-only
    assert!(!def_tool.description.contains("C#"),
        "Should NOT mention C# for sql-only");
}

/// Verify that tool_definitions with mixed tree-sitter + regex includes both.
/// Also verify ALL three definition-dependent tools are consistent.
#[test]
fn test_tool_definitions_cs_rs_sql() {
    use crate::mcp::handlers::tool_definitions;
    let tools = tool_definitions(&["cs".to_string(), "rs".to_string(), "sql".to_string()]);

    // xray_definitions
    let def_tool = tools.iter().find(|t| t.name == "xray_definitions").unwrap();
    assert!(def_tool.description.contains("C# and Rust"),
        "xray_definitions should contain both tree-sitter languages");
    assert!(def_tool.description.contains("SQL supported via regex parser"),
        "xray_definitions should mention SQL via regex parser");

    // xray_callers must mention the same languages
    let callers_tool = tools.iter().find(|t| t.name == "xray_callers").unwrap();
    assert!(callers_tool.description.contains("C# and Rust"),
        "xray_callers should contain same tree-sitter languages as xray_definitions");
    assert!(callers_tool.description.contains("SQL supported via regex parser"),
        "xray_callers should mention SQL via regex parser");

    // xray_reindex_definitions must also mention languages
    let reindex_tool = tools.iter().find(|t| t.name == "xray_reindex_definitions").unwrap();
    assert!(reindex_tool.description.contains("C# and Rust"),
        "xray_reindex_definitions should contain tree-sitter languages");
    assert!(reindex_tool.description.contains("SQL supported via regex parser"),
        "xray_reindex_definitions should mention SQL via regex parser");
}

// ─── Tests for Hint E prompt changes (B + C) ────────────────────────

// test_task_routing_has_non_code_files_entry: removed (2026-04-17) —
// obsolete after TASK ROUTING removal.

#[test]
fn test_instructions_non_code_routing_in_output() {
    // After TASK ROUTING removal, explicit "non-code files" phrasing is dropped.
    // The routing for non-code files is now implicit via:
    //   - INTENT -> TOOL MAPPING: "search text across codebase -> xray_grep"
    //   - ANTI-PATTERNS: "NEVER use xray_definitions for non-<ext> files (JSON, YAML, MD)"
    let text = render_instructions(&["cs"]);
    assert!(text.contains("xray_grep"),
        "Instructions should route content search to xray_grep (covers non-code files)");
    assert!(text.contains("JSON, YAML, MD"),
        "ANTI-PATTERNS should cite non-code file examples (JSON/YAML/MD) that require xray_grep");
}

#[test]
fn test_instructions_anti_pattern_unsupported_defs() {
    // The ANTI-PATTERN names representative non-indexed file types. The
    // previous version listed XML explicitly, but XML has since become
    // xray_definitions-addressable via on-demand parsing, so it was removed
    // from the list. The current examples are JSON/YAML/MD (genuinely
    // content-only for xray, routed to xray_grep).
    let text = render_instructions(&["cs", "rs"]);
    assert!(text.contains("NEVER use xray_definitions for non-"),
        "Instructions should have anti-pattern for unsupported definition extensions. Got:\n{}", text);
    assert!(text.contains("JSON, YAML, MD"),
        "Anti-pattern should cite concrete non-indexed file types (JSON/YAML/MD) routed to xray_grep");
    assert!(text.contains("xray_grep instead"),
        "Anti-pattern should suggest xray_grep as alternative");
}

#[test]
fn test_instructions_anti_pattern_absent_without_defs() {
    // When no def extensions, the anti-pattern about "NEVER use xray_definitions for non-X" should not appear
    let text = render_instructions(&[]);
    assert!(!text.contains("NEVER use xray_definitions for non-"),
        "Anti-pattern should NOT appear when def_extensions is empty");
}

/// Regression test: tips(), tool_priority(), and strategy anti_patterns should NOT contain
/// hardcoded language lists or extension-specific references like ".cs/.ts".
/// Language lists should only appear in dynamic tool descriptions (via format_supported_languages).
#[test]
fn test_tips_no_hardcoded_language_lists() {
    for tip in tips(&[]) {
        assert!(!tip.rule.contains("C#, TypeScript/TSX, and SQL"),
            "Tip rule should not hardcode 'C#, TypeScript/TSX, and SQL'. Found in: {}", tip.rule);
        assert!(!tip.why.contains("def-index supports C# and TypeScript/TSX"),
            "Tip why should not hardcode 'def-index supports C# and TypeScript/TSX'. Found in: {}", tip.why);
        // Tips should not hardcode specific extensions in prescriptive text
        assert!(!tip.why.contains(".cs/.ts"),
            "Tip why should not hardcode '.cs/.ts'. Found in: {}", tip.why);
        assert!(!tip.why.contains("non-C#/TS"),
            "Tip why should not hardcode 'non-C#/TS'. Found in: {}", tip.why);
    }
    for tp in tool_priority(&[]) {
        assert!(!tp.description.contains("C#, TypeScript/TSX, and SQL"),
            "ToolPriority should not hardcode 'C#, TypeScript/TSX, and SQL'. Found in: {}", tp.description);
        assert!(!tp.description.contains("C#, TypeScript/TSX, SQL"),
            "ToolPriority should not hardcode 'C#, TypeScript/TSX, SQL'. Found in: {}", &*tp.description);
    }
    // Strategy anti-patterns should not hardcode specific extensions
    for strat in strategies() {
        for ap in strat.anti_patterns {
            assert!(!ap.contains(".cs/.ts"),
                "Strategy '{}' anti-pattern should not hardcode '.cs/.ts'. Found in: {}", strat.name, ap);
        }
    }
}

/// Verify all 3 definition-dependent tools say "not available" consistently when empty.
#[test]
fn test_tool_definitions_all_three_say_not_available_when_empty() {
    use crate::mcp::handlers::tool_definitions;
    let tools = tool_definitions(&[]);
    for tool_name in ["xray_definitions", "xray_callers", "xray_reindex_definitions"] {
        let tool = tools.iter().find(|t| t.name == tool_name).unwrap();
        assert!(tool.description.contains("not available") || tool.description.contains("Not available"),
            "{} should say 'not available' when def_extensions is empty. Got: {}",
            tool_name, &tool.description[..80.min(tool.description.len())]);
    }
}

/// Verify render_instructions with SQL-only still has NEVER READ block.
#[test]
fn test_render_instructions_sql_only() {
    let text = render_instructions(&["sql"]);
    assert!(text.contains("NEVER READ .sql FILES DIRECTLY"),
        "SQL-only should have NEVER READ .sql block. Got:\n{}",
        &text[..300.min(text.len())]);
}

/// Verify render_instructions with multiple extensions lists all in NEVER READ.
#[test]
fn test_render_instructions_multiple_extensions() {
    let text = render_instructions(&["cs", "ts", "sql"]);
    assert!(text.contains(".cs"), "should mention .cs");
    assert!(text.contains(".ts"), "should mention .ts");
    assert!(text.contains(".sql"), "should mention .sql");
    assert!(text.contains("NEVER READ"), "should have NEVER READ");
}

/// INTENT -> TOOL MAPPING section must exist and list the most common intents
/// mapped to xray tools (positive triggers, intent-first).
#[test]
fn test_instructions_has_intent_mapping() {
    let text = render_instructions(&["rs"]);
    assert!(text.contains("INTENT -> TOOL MAPPING"),
        "instructions should have INTENT -> TOOL MAPPING section");
    // Core intent->tool pairs that cover the most common tool-selection failures
    assert!(text.contains("xray_grep showLines=true"),
        "INTENT -> TOOL MAPPING should map 'context around a match' to xray_grep showLines");
    assert!(text.contains("xray_definitions name=[\"X\"] includeBody=true"),
        "INTENT -> TOOL MAPPING should map 'read source code' to xray_definitions includeBody (post 2026-04-25 array migration)");
    assert!(text.contains("containsLine=N"),
        "INTENT -> TOOL MAPPING should map 'method at file:line N' to xray_definitions containsLine");
    assert!(text.contains("xray_edit with multiple edits"),
        "INTENT -> TOOL MAPPING should map 'replace in files' to xray_edit batch");
    assert!(text.contains("xray_fast pattern=[\"*\"] dir='<path>' dirsOnly=true"),
        "INTENT -> TOOL MAPPING should map 'list files/dirs' to xray_fast dirsOnly (post 2026-04-25 array migration)");
}

#[test]
fn test_instructions_has_preflight_check() {
    let text = render_instructions(&["rs"]);
    assert!(text.contains("MANDATORY PRE-FLIGHT CHECK"),
        "instructions should have MANDATORY PRE-FLIGHT CHECK section");
    assert!(text.contains("Q1 (") && text.contains("Q2 ("),
        "PRE-FLIGHT CHECK should include Q1 and Q2 labeled questions");
    assert!(text.contains("Just habit / familiarity"),
        "PRE-FLIGHT CHECK should explicitly call out habit/familiarity as UNJUSTIFIED");
    assert!(text.contains("UNJUSTIFIED"),
        "PRE-FLIGHT CHECK should use the word UNJUSTIFIED for habit-based calls");
}

#[test]
fn test_instructions_prioritize_evidence_over_call_counts() {
    let text = render_instructions(&["rs"]);
    assert!(text.contains("minimize unnecessary rounds, not evidence"));
    assert!(text.contains("Do not merge bodyTarget reads/continuations or different ranges/filters"));
    assert!(!text.contains("3-24x cheaper"));
    assert!(!text.contains("2 built-in calls in a row"));
}

/// Ordering guarantee: positive intent-mapping must appear BEFORE NEVER-rules
/// and ANTI-PATTERNS so that intent-first models see it first.
#[test]
fn test_instructions_section_order() {
    let text = render_instructions(&["rs"]);
    let intent_idx = text.find("INTENT -> TOOL MAPPING")
        .expect("INTENT -> TOOL MAPPING section missing");
    let preflight_idx = text.find("MANDATORY PRE-FLIGHT CHECK")
        .expect("MANDATORY PRE-FLIGHT CHECK section missing");
    let never_read_idx = text.find("NEVER READ")
        .expect("NEVER READ section missing");
    let anti_idx = text.find("ANTI-PATTERNS")
        .expect("ANTI-PATTERNS section missing");
    assert!(intent_idx < preflight_idx,
        "INTENT -> TOOL MAPPING must come before MANDATORY PRE-FLIGHT CHECK");
    assert!(preflight_idx < never_read_idx,
        "MANDATORY PRE-FLIGHT CHECK must come before NEVER READ (positive triggers first)");
    assert!(intent_idx < anti_idx,
        "INTENT -> TOOL MAPPING must come before ANTI-PATTERNS");
}

/// STRATEGY RECIPES in instructions should be trimmed to the top-3 most common
/// scenarios; the rest live in xray_help.
#[test]
fn test_instructions_strategy_recipes_trimmed() {
    // STRATEGY RECIPES was previously inlined in render_instructions with the
    // top-3 recipes expanded (Architecture Exploration / Call Chain / Stack
    // Trace). To stay under the system-prompt token budget, the section is
    // now a single reference line pointing at xray_help, and the full
    // 7-recipe catalog is delivered only on-demand via xray_help.
    let text = render_instructions(&["rs"]);
    // Header and on-demand reference must still be present.
    assert!(text.contains("STRATEGY RECIPES"),
        "instructions should keep a short STRATEGY RECIPES reference line");
    assert!(text.contains("minimize unnecessary rounds, not evidence"),
        "STRATEGY RECIPES should prioritize evidence over a fixed call quota");
    assert!(text.contains("xray_help for task-specific recipes"),
        "STRATEGY RECIPES should point at on-demand recipes");
    assert!(text.contains("steps are conditional"));
    // NONE of the individual recipe bracket-labels should be inlined anymore.
    assert!(!text.contains("[Architecture Exploration]"),
        "Architecture Exploration recipe body should NOT be inlined in instructions");
    assert!(!text.contains("[Call Chain Investigation]"),
        "Call Chain Investigation recipe body should NOT be inlined in instructions");
    assert!(!text.contains("[Stack Trace / Bug Investigation]"),
        "Stack Trace recipe body should NOT be inlined in instructions");
    assert!(!text.contains("[Code History Investigation]"),
        "Code History Investigation should remain xray_help-only");
    assert!(!text.contains("[Code Health Scan]"),
        "Code Health Scan should remain xray_help-only");
    assert!(!text.contains("[Code Review / Story Evaluation]"),
        "Code Review / Story Evaluation should remain xray_help-only");
    // strategies() itself must still return the full catalog for xray_help.
    let all = strategies();
    assert!(all.len() >= 7,
        "strategies() should still contain all 7 recipes (for xray_help), got {}", all.len());
}


#[test]
fn test_tool_definitions_reindex_defs_dynamic() {
    use crate::mcp::handlers::tool_definitions;
    // С расширениями — описание содержит языки
    let tools = tool_definitions(&["rs".to_string()]);
    let reindex = tools.iter().find(|t| t.name == "xray_reindex_definitions").unwrap();
    assert!(reindex.description.contains("Rust"),
        "xray_reindex_definitions should mention 'Rust'. Got: {}", reindex.description);
    assert!(!reindex.description.contains("tree-sitter"),
        "xray_reindex_definitions should NOT hardcode 'tree-sitter'");

    // Без расширений — "not available"
    let tools_empty = tool_definitions(&[]);
    let reindex_empty = tools_empty.iter().find(|t| t.name == "xray_reindex_definitions").unwrap();
    assert!(reindex_empty.description.contains("not available"),
        "xray_reindex_definitions should say 'not available' when empty");
}


// ============================================================================
// v3 policy symmetry tests (edit-policy-symmetry user story, 2026-04-17)
// Verify that XRAY_POLICY has symmetric severity for read/search/edit,
// uses tool-name-agnostic formulations, and contains the MISCONCEPTION ALERT
// + EXCEPTIONS block for the edit rule.
// ============================================================================

#[test]
fn test_instructions_has_terms_block() {
    // The TERMS block was condensed from 8 lines to 3 to stay under the
    // token budget. It now names both classes of tools and tells the LLM
    // to route by operation type rather than by tool name.
    let text = render_instructions(&["rs"]);
    assert!(text.contains("=== TERMS ==="),
        "instructions should have a TERMS definitions block at the top");
    assert!(text.contains("\"xray tools\""),
        "TERMS block should define 'xray tools'");
    assert!(text.contains("\"built-in tools\""),
        "TERMS block should define 'built-in tools'");
    assert!(text.contains("names vary per host"),
        "TERMS should note that built-in tool names vary across LLM hosts");
    assert!(text.contains("OPERATION TYPE"),
        "TERMS should instruct the LLM to map by OPERATION TYPE, not by name");
}

#[test]
fn test_instructions_terms_block_before_critical_override() {
    let text = render_instructions(&["rs"]);
    let terms_idx = text.find("=== TERMS ===")
        .expect("TERMS block missing");
    let critical_idx = text.find("CRITICALLY IMPORTANT")
        .expect("CRITICAL OVERRIDE section missing");
    assert!(terms_idx < critical_idx,
        "TERMS block must come BEFORE CRITICAL OVERRIDE so definitions are established first");
}

#[test]
fn test_instructions_edit_rule_is_tool_name_agnostic() {
    let text = render_instructions(&["rs"]);
    // The edit rule must say 'your built-in edit tools' (tool-name-agnostic)
    assert!(text.contains("your built-in edit tools"),
        "Edit rule should use tool-name-agnostic phrase 'your built-in edit tools'");
    // The edit rule must explicitly say xray_edit works on ALL text files
    assert!(text.contains("xray_edit works on ALL text files"),
        "Edit rule should say xray_edit works on ALL text files");
    assert!(text.contains("NOT only on indexed extensions"),
        "Edit rule should clarify xray_edit is NOT limited to indexed extensions");
    // Must explain bytes-not-AST distinction
    assert!(text.contains("operates on BYTES, not on AST") || text.contains("xray_edit operates on BYTES"),
        "Edit rule should explain xray_edit operates on BYTES, not on AST");
}

#[test]
fn test_instructions_edit_rule_has_misconception_alert() {
    let text = render_instructions(&["rs"]);
    assert!(text.contains("MISCONCEPTION ALERT"),
        "Edit rule should have MISCONCEPTION ALERT block");
    // MISCONCEPTION ALERT should address the specific misconception
    assert!(text.contains("this file is not indexed"),
        "MISCONCEPTION ALERT should quote the specific wrong thinking pattern");
    assert!(text.contains("WRONG"),
        "MISCONCEPTION ALERT should explicitly say WRONG");
    assert!(text.contains("has NO extension filter"),
        "MISCONCEPTION ALERT should explain xray_edit has NO extension filter");
}

#[test]
fn test_instructions_edit_rule_has_exceptions() {
    let text = render_instructions(&["rs"]);
    // Explicit EXCEPTIONS for edit rule
    assert!(text.contains("EXCEPTION — CREATING new files") || text.contains("EXCEPTION -- CREATING new files") || text.contains("CREATING new files"),
        "Edit rule should have EXCEPTION for creating new files");
    assert!(text.contains("FULL FILE REWRITE >200") || text.contains("FULL FILE REWRITE"),
        "Edit rule should have EXCEPTION for full file rewrites >200 lines");
    assert!(text.contains("BINARY files") || text.contains("byte-exact preservation"),
        "Edit rule should have EXCEPTION for binary/byte-exact files");
    assert!(text.contains("whole-file-write"),
        "EXCEPTIONS should mention built-in whole-file-write tool");
}

#[test]
fn test_instructions_preflight_has_q3_justification() {
    let text = render_instructions(&["rs"]);
    assert!(text.contains("Q3"),
        "PRE-FLIGHT CHECK should have Q3 (justification question)");
    assert!(text.contains("justification"),
        "Q3 should be about justification");
    assert!(text.contains("cite an applicable exception below or stay with Xray"));
    assert!(text.contains("stop and switch back to Xray"));
}

#[test]
fn test_instructions_preflight_q1_q2_q3_symmetric() {
    // PRE-FLIGHT Q2 was consolidated from three separate READ/SEARCH/EDIT
    // lines into a single line to reclaim token budget. The consolidated
    // line still names all three operation types with their xray mappings.
    let text = render_instructions(&["rs"]);
    let preflight_start = text.find("MANDATORY PRE-FLIGHT CHECK").unwrap();
    let read_start = text.find("NEVER READ").unwrap();
    let preflight = &text[preflight_start..read_start];
    assert!(preflight.contains("READ"),
        "PRE-FLIGHT Q2 should still mention READ scope");
    assert!(preflight.contains("SEARCH"),
        "PRE-FLIGHT Q2 should still mention SEARCH scope");
    assert!(preflight.contains("EDIT"),
        "PRE-FLIGHT Q2 should still mention EDIT scope");
    assert!(preflight.contains("xray_definitions"),
        "PRE-FLIGHT Q2 should map READ to xray_definitions");
    assert!(preflight.contains("xray_grep"),
        "PRE-FLIGHT Q2 should map SEARCH to xray_grep");
    assert!(preflight.contains("xray_edit"),
        "PRE-FLIGHT Q2 should map EDIT to xray_edit");
    assert!(preflight.contains("UNJUSTIFIED"),
        "PRE-FLIGHT should call out 'habit/familiarity' as UNJUSTIFIED");
}

#[test]
fn test_instructions_anti_pattern_extension_based_edit() {
    // The "NEVER choose a built-in edit tool based on file extension" bullet
    // was removed from ANTI-PATTERNS as a duplicate — the same guidance is
    // carried more forcefully by FILE EDITING DECISION TRIGGER (NEVER USE
    // your built-in edit tools for EDITING existing text files ... regardless
    // of file extension) and by the MISCONCEPTION ALERT immediately below it.
    let text = render_instructions(&["rs"]);
    assert!(text.contains("regardless of file extension"),
        "FILE EDITING DECISION TRIGGER should say xray_edit applies regardless of extension");
    assert!(text.contains("MISCONCEPTION ALERT"),
        "FILE EDITING DECISION TRIGGER should keep the MISCONCEPTION ALERT callout");
    assert!(text.contains("NO extension filter"),
        "MISCONCEPTION ALERT should state xray_edit has NO extension filter");
}

#[test]
fn test_instructions_cost_reality_has_multiblock_example() {
    // The multi-block patch/diff example ("8 SEARCH/REPLACE blocks", "8x fewer
    // round-trips", "atomic rollback", "xray_edit does NOT care about --ext
    // for editing") was slimmed out of render_instructions to stay under the
    // system-prompt token budget. The equivalent guidance is now delivered via:
    //   - FILE EDITING DECISION TRIGGER — asserts xray_edit works on ANY text file
    //     regardless of indexed extensions ("xray_edit has NO extension filter")
    //   - xray_help — carries the detailed measured example on-demand.
    let text = render_instructions(&["rs"]);
    assert!(text.contains("NO extension filter"),
        "FILE EDITING DECISION TRIGGER should explicitly say xray_edit has no extension filter");
    assert!(text.contains("xray_edit works on ALL text files"),
        "FILE EDITING DECISION TRIGGER should state xray_edit works on ALL text files");
    assert!(text.contains("dryRun preview"));
}

#[test]
fn test_edit_batch_recovery_guidance() {
    for extensions in [&[][..], &["rs"][..]] {
        let text = render_instructions(extensions);
        let ext: Vec<String> = extensions.iter().map(|s| s.to_string()).collect();
        let help = tool_help("xray_edit", &ext).unwrap();
        let priority = tool_priority(&ext).into_iter().find(|item| item.tool == "xray_edit").unwrap();
        assert!(priority.description.contains("best-effort multi-file"));
        assert!(!priority.description.contains("atomic"));
        let tools = crate::mcp::handlers::tool_definitions(&ext);
        let edit = tools.iter().find(|tool| tool.name == "xray_edit").unwrap();
        for guidance in [
            text.as_str(),
            help["parameters"]["paths"].as_str().unwrap(),
            edit.description.as_str(),
            edit.input_schema["properties"]["paths"]["description"].as_str().unwrap(),
        ] {
            assert!(!guidance.contains("all-or-nothing") && !guidance.contains("atomic, batch"));
            assert!(!guidance.contains("`pending` counts") && !guidance.contains("git restore"));
            assert!(!guidance.contains("Safe to retry after partial/unknown success"));
            assert!(guidance.contains("best effort") && guidance.contains("one file at a time"));
            assert!(guidance.contains("committed paths") && guidance.contains("retained backup"));
            assert!(guidance.contains("before retrying"));
        }
    }
}

#[test]
fn test_instructions_symmetric_severity_across_operations() {
    // All three operation rules (READ, EDIT, SEARCH) must use the word NEVER at the same severity
    let text = render_instructions(&["rs"]);
    // Read rule (only present with indexed exts)
    assert!(text.contains("NEVER READ"),
        "READ rule should use NEVER (hard prohibition)");
    // Edit rule
    assert!(text.contains("NEVER USE your built-in edit tools"),
        "EDIT rule should use NEVER USE your built-in edit tools");
    // Search rule
    assert!(text.contains("NEVER USE search_files"),
        "SEARCH rule should use NEVER USE search_files");
}

#[test]
fn test_instructions_no_hardcoded_builtin_names_in_edit_rule() {
    // The NEW edit rule (the one starting with 'NEVER USE your built-in edit tools')
    // should NOT rely on specific built-in tool names as the primary identifier.
    // Specific names may appear inside parentheses as examples, but the rule itself
    // must be tool-name-agnostic.
    let text = render_instructions(&["rs"]);
    // The headline MUST not single out one specific tool — it must address the category.
    assert!(
        text.contains("NEVER USE your built-in edit tools for EDITING"),
        "Edit rule headline must address the tool CATEGORY ('your built-in edit tools'), \
         not a specific named tool. This keeps the policy portable across LLM hosts."
    );
}

#[test]
fn test_instructions_edit_rule_works_without_def_extensions() {
    // v3 symmetry: even without any indexed definitions, the EDIT rule must still
    // appear at full strength — xray_edit works on ANY text file regardless of --ext.
    let text = render_instructions(&[]);
    assert!(text.contains("NEVER USE your built-in edit tools"),
        "Edit rule must be present even when def_extensions is empty");
    assert!(text.contains("xray_edit works on ALL text files"),
        "Edit rule must say xray_edit works on ALL text files, independent of def_extensions");
    assert!(text.contains("MISCONCEPTION ALERT"),
        "MISCONCEPTION ALERT must be present even without def_extensions");
}

#[test]
fn test_instructions_terms_block_always_present() {
    for exts in [&[][..], &["rs"], &["cs", "ts"]] {
        let text = render_instructions(exts);
        assert!(text.contains("=== TERMS ==="),
            "TERMS block must always be present (exts: {:?})", exts);
    }
}


/// Regression test for Bug #1 (self-review 2026-04-17):
/// The Invalid-reasons line in PRE-FLIGHT CHECK must NOT hardcode the `.rs`
/// extension (it should be extension-agnostic since the policy applies to ANY
/// configured --ext). Also the "Just habit / familiarity" phrase must appear
/// as a coherent statement, not a malformed suffix to a list.
#[test]
fn test_instructions_preflight_invalid_reasons_is_extension_agnostic() {
    // With a non-.rs extension set, the policy text must still not contain the
    // literal ".rs" substring inside the Invalid-reasons line.
    let text_cs = render_instructions(&["cs"]);
    assert!(
        !text_cs.contains("this is not a .rs file"),
        "Invalid-reasons line should NOT hardcode '.rs' — it must be extension-agnostic. \
         Got text containing 'this is not a .rs file'."
    );
    // The policy must express the misconception in a neutral way, referring to
    // "file extension is not indexed" rather than naming any specific extension.
    assert!(
        text_cs.contains("extension is not indexed") || text_cs.contains("not indexed"),
        "Invalid-reasons line should call out the extension-indexing misconception in neutral wording"
    );
}

/// Regression test for Bug #1 (self-review 2026-04-17):
/// "Just habit / familiarity" must appear as a coherent clause explicitly
/// marking habit as NEVER a valid reason — not as a malformed dangling suffix
/// to a comma-separated list.
#[test]
fn test_instructions_habit_clause_is_coherent() {
    let text = render_instructions(&["rs"]);
    // The fix inserts a clear sentence ending with "NEVER a valid reason" after
    // the list of invalid reasons. The old broken form had the phrase appended
    // to the list with a dangling arrow.
    assert!(
        text.contains("Just habit / familiarity is NEVER a valid reason"),
        "Policy should contain a coherent habit clause ending with 'NEVER a valid reason'"
    );
    // And the old broken fragment should NOT be present anywhere.
    assert!(
        !text.contains("Just habit / familiarity -> UNJUSTIFIED"),
        "Old broken fragment 'Just habit / familiarity -> UNJUSTIFIED' must not appear — it was a dangling list suffix"
    );
}

// ============================================================================
// Part 4 tests (meta-observation from 2026-04-17 session):
// Prompt improvements to prevent habit-driven selection of built-in search tools
// when xray_grep countOnly=true would be the correct choice for validation intents.
// ============================================================================

/// 4.1: New validation-intent entries in INTENT -> TOOL MAPPING.
#[test]
fn test_instructions_has_validation_intent_mappings() {
    let text = render_instructions(&["rs"]);
    assert!(text.contains("validate/fact-check whether a term exists"),
        "INTENT -> TOOL MAPPING should have validate/fact-check entry");
    assert!(text.contains("quick yes/no: does X appear"),
        "INTENT -> TOOL MAPPING should have quick yes/no entry");
    assert!(text.contains("confirm absence of pattern before editing"),
        "INTENT -> TOOL MAPPING should have confirm absence entry");
    // All three must route to xray_grep countOnly=true
    assert!(text.contains("countOnly=true"),
        "Validation intents should route to xray_grep countOnly=true");
}

#[test]
fn test_instructions_route_validation_once_without_builtin_search() {
    let text = render_instructions(&["rs"]);
    let validation = text.lines().find(|line| line.contains("validate/fact-check")).unwrap();
    assert!(validation.contains("xray_grep terms=[\"...\"] countOnly=true"));
    assert!(text.contains("NEVER USE search_files when xray_grep is available"));
}

#[test]
fn test_instructions_apply_preflight_to_quick_checks() {
    let text = render_instructions(&["rs"]);
    assert!(text.contains("use the mapping above, even for quick checks"));
    assert!(!text.contains("PRE-CALL SELF-AUDIT"));
}

/// 4.4: "Trivial task trap" tip is present in tips().
#[test]
fn test_tips_contains_trivial_task_trap() {
    let all_tips = tips(&[]);
    let has_trivial = all_tips.iter().any(|t|
        t.rule.contains("Trivial task") && t.rule.contains("trivial policy check")
    );
    assert!(has_trivial, "tips() should contain the 'Trivial task != trivial policy check' tip");
}

/// 4.4: Tip also surfaces in JSON output (xray_help).
#[test]
fn test_render_json_contains_trivial_task_trap() {
    let json = render_json(&[]);
    let practices = json["bestPractices"].as_array().unwrap();
    let has_trivial = practices.iter().any(|p| {
        p["rule"].as_str().unwrap_or("").contains("Trivial task")
    });
    assert!(has_trivial, "JSON output should contain the 'Trivial task' tip");
}


// ─── Deleted file support documentation tests (2026-04-17) ──────────
// These tests guard the policy/tips updates for the deleted-file feature
// added in user story todo_approved_2026-04-17_git-deleted-files-support.md.

#[test]
fn test_tips_includes_deleted_files_tip() {
    let tip_rules: Vec<String> = tips(&["rs".to_string()])
        .iter()
        .map(|t| t.rule.to_string())
        .collect();
    assert!(
        tip_rules.iter().any(|r| r.contains("Deleted files: xray_git_*")),
        "tips() must include the Deleted-Files tip after 2026-04-17 update. Got rules: {:?}",
        tip_rules
    );
}

#[test]
fn test_strategies_includes_deleted_file_archaeology() {
    let strategy_names: Vec<&'static str> = strategies().iter().map(|s| s.name).collect();
    assert!(
        strategy_names.contains(&"Deleted File Archaeology"),
        "strategies() must include the 'Deleted File Archaeology' recipe. Got: {:?}",
        strategy_names
    );
}

#[cfg(all(feature = "lang-csharp", feature = "lang-typescript"))]
#[test]
fn test_render_instructions_mentions_deleted_files_intent() {
    let text = render_instructions(crate::definitions::definition_extensions());
    assert!(
        text.contains("history of a file that was DELETED/removed"),
        "INTENT -> TOOL MAPPING must include the deleted-file intent line"
    );
    assert!(
        text.contains("show activity including deleted files"),
        "INTENT -> TOOL MAPPING must include the activity-with-deletions intent line"
    );
    assert!(
        text.contains("BOTH existing AND deleted files"),
        "the git blame/history/authors INTENT line must clarify deleted-file coverage"
    );
}

#[cfg(all(feature = "lang-csharp", feature = "lang-typescript"))]
#[test]
fn test_render_instructions_anti_pattern_against_raw_git() {
    let text = render_instructions(crate::definitions::definition_extensions());
    assert!(
        text.contains("--diff-filter=D"),
        "ANTI-PATTERNS must explicitly call out raw `git log --all --diff-filter=D` as a violation"
    );
    assert!(
        text.contains("auto --follow"),
        "INTENT/ERROR-RECOVERY must explain WHY raw git is wrong (auto --follow fallback exists). Slim wording in render_instructions: 'xray_git_* covers deleted files via auto --follow.'"
    );
}

#[cfg(all(feature = "lang-csharp", feature = "lang-typescript"))]
#[test]
fn test_render_instructions_error_recovery_mentions_git_specific_rule() {
    let text = render_instructions(crate::definitions::definition_extensions());
    assert!(
        text.contains("6. GIT:"),
        "ERROR RECOVERY pt 6 must include the git-specific fallback prohibition (slim wording)"
    );
    assert!(
        text.contains("ARE the answer"),
        "ERROR RECOVERY pt 6 must explain that 'never existed' / 'deleted' annotations ARE the answer"
    );
}

#[test]
fn test_parameter_examples_includes_deleted_file_docs() {
    let examples = parameter_examples(&["rs".to_string()]);
    let history = &examples["xray_git_history"];
    assert!(
        history.get("deletedFiles").is_some(),
        "xray_git_history parameter_examples must include 'deletedFiles' explanation"
    );
    let activity = &examples["xray_git_activity"];
    assert!(
        activity.get("includeDeleted").is_some(),
        "xray_git_activity parameter_examples must include 'includeDeleted' explanation"
    );
    let include_deleted_str = activity["includeDeleted"].as_str().unwrap_or("");
    assert!(
        include_deleted_str.contains("git ls-files"),
        "includeDeleted documentation must mention the single `git ls-files` performance invariant"
    );
}

// ─── tool_help per-tool reference (#6) ───────────────────────────────────

#[test]
fn test_tool_help_xray_edit_includes_canonical_examples() {
    let ext = vec!["rs".to_string()];
    let val = tool_help("xray_edit", &ext).expect("xray_edit should be known");
    let examples = val.get("canonicalExamples").expect("should have canonicalExamples");
    let mode_a = examples.get("modeA_lineRange").and_then(|v| v.as_str()).unwrap();
    let mode_b = examples.get("modeB_textMatch").and_then(|v| v.as_str()).unwrap();
    assert_eq!(mode_a, CANONICAL_MODE_A_EXAMPLE);
    assert_eq!(mode_b, CANONICAL_MODE_B_EXAMPLE);
    let parameters = val.get("parameters").expect("should have parameters");
    assert!(parameters.get("expectedMatchCount").is_some());
    assert!(parameters.get("allowGitInternals").is_some());
    let fidelity = parameters["_resultFidelity"].as_str().unwrap();
    assert!(fidelity.contains("not patch-applicable"));
    assert!(fidelity.contains("256 KB"));
}

#[test]
fn test_tool_help_xray_edit_includes_decision_card() {
    let ext = vec!["rs".to_string()];
    let val = tool_help("xray_edit", &ext).expect("xray_edit should be known");
    let card = val.get("decisionCard").expect("xray_edit help should have decisionCard");
    let rule = card["ruleOfThumb"].as_str().expect("ruleOfThumb should be a string");
    assert!(rule.contains("Existing text file -> xray_edit"), "{rule}");
    assert!(rule.contains("full rewrite >200 lines"), "{rule}");

    let use_xray = card["useXrayEditFor"].as_array().expect("useXrayEditFor should be an array");
    assert!(use_xray.iter().any(|item| item.as_str().unwrap_or("").contains("any existing text file")),
        "decision card should route existing text-file edits to xray_edit: {card:?}");

    let built_in = card["builtInOkFor"].as_array().expect("builtInOkFor should be an array");
    assert!(built_in.iter().any(|item| item.as_str().unwrap_or("").contains("brand-new large file")),
        "decision card should allow built-in whole-file write for large new files: {card:?}");
    assert!(built_in.iter().any(|item| item.as_str().unwrap_or("").contains("byte-exact preservation")),
        "decision card should mention byte-exact exceptions: {card:?}");
}

#[test]
fn test_tool_help_paged_tools_explain_pagination_loop() {
    let ext = vec!["rs".to_string()];
    for tool in ["xray_grep", "xray_definitions", "xray_callers"] {
        let help = tool_help(tool, &ext).unwrap();
        let workflow = &help["paginationWorkflow"];
        assert!(workflow["steps"].as_array().is_some_and(|steps| steps.len() == 3));
        assert!(workflow["rules"].as_array().unwrap().iter().any(|rule| {
            rule.as_str().is_some_and(|text| text.contains("Do not send offset"))
        }));
        if tool == "xray_callers" {
            assert!(workflow["callTreeNodes"]["reconstruct"]
                .as_str()
                .is_some_and(|text| text.contains("parentNodeId")));
        } else {
            assert!(workflow.get("callTreeNodes").is_none());
        }
    }

    let catalog = render_json(&ext);
    assert_eq!(catalog["paginationWorkflow"]["appliesTo"][0], "xray_definitions");
    assert!(catalog["paginationWorkflow"]["appliesTo"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool == "xray_grep"));
}


#[test]
fn test_tool_help_unknown_tool_returns_error_with_valid_names() {
    let ext = vec!["rs".to_string()];
    let err = tool_help("xray_nonexistent", &ext).unwrap_err();
    assert!(err.contains("Unknown tool"), "{err}");
    assert!(err.contains("xray_edit"), "should list known tools: {err}");
    assert!(err.contains("xray_grep"), "should list known tools: {err}");
}

#[test]
fn test_tool_help_no_tool_keeps_full_payload() {
    let ext = vec!["rs".to_string()];
    let full = render_json(&ext);
    // Full payload has bestPractices; per-tool payload does not
    assert!(full.get("bestPractices").is_some(), "full payload should have bestPractices");
}

#[test]
fn test_tool_help_per_tool_response_compact() {
    let ext = vec!["rs".to_string()];
    for name in KNOWN_TOOL_NAMES {
        let val = tool_help(name, &ext).unwrap_or_else(|e| panic!("{name}: {e}"));
        let bytes = serde_json::to_string(&val).unwrap().len();
        assert!(bytes < 8192, "tool_help('{name}') is {bytes} bytes, should be <8KB");
    }
}


#[test]
fn test_known_tool_names_covers_parameter_examples() {
    let ext = vec!["rs".to_string()];
    let examples = parameter_examples(&ext);
    let map = examples.as_object().expect("parameter_examples should be object");
    for key in map.keys() {
        assert!(
            KNOWN_TOOL_NAMES.contains(&key.as_str()),
            "parameter_examples has '{}' but KNOWN_TOOL_NAMES does not",
            key
        );
    }
}

#[test]
fn test_known_tool_names_all_have_parameter_examples() {
    let ext = vec!["rs".to_string()];
    let examples = parameter_examples(&ext);
    let map = examples.as_object().expect("parameter_examples should be object");
    for name in KNOWN_TOOL_NAMES {
        assert!(
            map.contains_key(*name),
            "KNOWN_TOOL_NAMES has '{}' but parameter_examples does not",
            name
        );
    }
}


/// AC-2 (user-story_xray-grep-lineRegex-perf-hints_2026-04-26): tips() must
/// include the lineRegex/trigram-bypass guidance so xray_help surfaces the
/// substring-vs-lineRegex tradeoff. The tip's body must mention BOTH the
/// underlying mechanism (no trigram prefilter) AND the substring alternative
/// (terms=[...]) — a tip that only describes the symptom isn't actionable.
///
/// Reviewer-hardening (round 3, 2026-04-26): the example MUST also pin the
/// honest gate semantics. Earlier wording said "perfHint when a slow lineRegex
/// scan is detected (>=2s on >=1k files)" without specifying that the file
/// count is the indexed-corpus upper bound, which contradicted the helper's
/// actual gate (`index.files.len() >= LINE_REGEX_LARGE_INDEX_FILES`). The
/// regression: a narrow filter on a large repo could trigger the hint while
/// the docs implied otherwise. Pin the word "indexed" so the wording cannot
/// silently drift back to the surviving-set framing.
#[test]
fn test_tips_includes_line_regex_perf_tip() {
    let all_tips = tips(&["rs".to_string()]);
    let line_regex_tip = all_tips.iter().find(|t|
        t.rule.contains("lineRegex") && t.rule.contains("trigram"));
    let tip = line_regex_tip.unwrap_or_else(|| panic!(
        "tips() must include a lineRegex/trigram perf tip. Rules: {:?}",
        all_tips.iter().map(|t| t.rule.to_string()).collect::<Vec<_>>()
    ));
    assert!(tip.why.contains("trigram"),
        "why= must explain the no-trigram-prefilter mechanism; got: {}", tip.why);
    assert!(tip.example.contains("terms="),
        "example= must show the substring alternative; got: {}", tip.example);
    assert!(tip.example.contains("perfHint"),
        "example= must reference the perfHint response field by its real name; got: {}", tip.example);
    // Honest-gate pin: the example must clarify the gate is on indexed-corpus
    // size, not post-filter "surviving" set, to stay consistent with the
    // helper's `index.files.len()`-based threshold check.
    assert!(tip.example.contains("indexed"),
        "example= must clarify the gate is on indexed-corpus size (not post-filter set); got: {}", tip.example);
    // Round-4 reviewer suggestion: drop the global "surviving files" lexical
    // ban -- the positive pins above already encode the real invariant
    // (`indexed`, `perfHint`, `terms=`), and a future accurate sentence like
    // "the gate is indexed-corpus size; surviving files may be fewer" would
    // legitimately use the word and should not fail.
}
