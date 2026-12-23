//! Unit tests for `required_fragments` (AC-4 literal extraction).
//!
//! `compute_literal_prefilter` skips every file that does not satisfy the
//! query, so **each expected query is also a correctness assertion**: every
//! possible match of the regex must satisfy it. If a test breaks, check that
//! the new query still covers all matches before changing the expectation.

use std::collections::BTreeSet;

use proptest::prelude::*;

use super::grep_literal_extract::{required_fragments, FragmentQuery, MAX_FRAGMENTS, MAX_STRING_BYTES};

fn word(text: &str) -> FragmentQuery {
    FragmentQuery::Fragment(text.to_string())
}

fn all(parts: &[FragmentQuery]) -> FragmentQuery {
    FragmentQuery::and(parts.iter().cloned())
}

fn any(words: &[&str]) -> FragmentQuery {
    FragmentQuery::or(words.iter().map(|text| word(text)))
}

/// Evaluates a query against text the way the index does.
fn satisfies(text: &str, query: &FragmentQuery) -> bool {
    fn check(tokens: &[String], query: &FragmentQuery) -> bool {
        match query {
            FragmentQuery::Any => true,
            FragmentQuery::Fragment(text) => tokens.iter().any(|token| token.contains(text.as_str())),
            FragmentQuery::And(parts) => parts.iter().all(|part| check(tokens, part)),
            FragmentQuery::Or(parts) => parts.iter().any(|part| check(tokens, part)),
        }
    }
    check(&crate::tokenize(text, crate::DEFAULT_MIN_TOKEN_LEN), query)
}

#[test]
fn extracts_required_words() {
    for (pattern, expected) in [
        (r"App\s*=\s*\d+", word("app")),
        // `fn` is too short to look up, so only `pub` constrains the file.
        (r"^pub fn", word("pub")),
        (r"^foo$", word("foo")),
        (r"(foo|bar)", any(&["bar", "foo"])),
        (r"(foo|foo|foo)", word("foo")),
        (r"(?i)Application", any(&["application"])),
        (r"[Aa]pplication", word("application")),
        ("Привет", word("привет")),
        // Length is counted in characters, as trigrams are.
        ("ЯБВ", word("ябв")),
    ] {
        assert_eq!(required_fragments(pattern), expected, "{pattern}");
    }
}

#[test]
fn extracts_words_after_the_start_of_the_pattern() {
    for (pattern, expected) in [
        (r"//\s*(TODO|HACK|FIXME)\b", any(&["todo", "hack", "fixme"])),
        // `(?i)k` also matches the Kelvin sign, which lowercases to `k`.
        (r"(?i)//\s*(TODO|HACK|FIXME)\b", any(&["todo", "hack", "fixme"])),
        (r"foo[a-z]+bar", all(&[word("foo"), word("bar")])),
        (r"^\s*public\s+class\b", all(&[word("public"), word("class")])),
        (r"\w+Service\(", word("service")),
        (r"\bfoo\W+bar", all(&[word("foo"), word("bar")])),
        // Neighbouring parts join into one longer fragment.
        (r"pre(foo|bar)post", any(&["prefoopost", "prebarpost"])),
        (r"Get(User)?Name", any(&["getname", "getusername"])),
        (r"(ab){2}c", word("ababc")),
        // Each branch keeps all of its own words.
        (r"Org.*TypeId|App.*Name", FragmentQuery::or([
            all(&[word("org"), word("typeid")]),
            all(&[word("app"), word("name")]),
        ])),
    ] {
        assert_eq!(required_fragments(pattern), expected, "{pattern}");
    }
}

#[test]
fn falls_back_to_full_scan_without_required_words() {
    for pattern in [
        "", "^$", ".*", r"\w+", r"\w+_\d+", r"[a-z]+\d+", "^=", "ЯБ",
        // One branch without a word leaves the whole pattern unconstrained.
        "(foo|=)", r"(foo|\d+)", "foo|",
        // Optional parts may be absent.
        "(foo)?", "(foo)*", r"(foo\d*)?", "(foo){0,3}",
        // A word split across tokens is not one fragment.
        "a-b-c", r"ab\s+cd",
        // Unparsable patterns.
        "[unbalanced", "(?=foo)",
    ] {
        assert_eq!(required_fragments(pattern), FragmentQuery::Any, "{pattern}");
    }
}

#[test]
fn optional_and_repeated_parts_do_not_overconstrain() {
    for (pattern, expected) in [
        (r"(?:foo)?bar", word("bar")),
        (r"(?:foo)*bar", word("bar")),
        (r"(?:foo)+bar", word("foobar")),
        (r"(?:foo\d*)+bar", all(&[word("foo"), word("bar")])),
        // `xa{2,}y` also matches `xaaay`, so `xaay` must not be required.
        (r"xa{2,}y", all(&[word("xaa"), word("aay")])),
    ] {
        assert_eq!(required_fragments(pattern), expected, "{pattern}");
    }
}

#[test]
fn capital_sigma_covers_both_lowercase_forms() {
    // Token lowercasing picks the word-final form by context.
    let query = required_fragments("ΟΔΟΣ");
    assert!(satisfies("ΟΔΟΣ", &query), "{query:?}");
    assert!(satisfies("ΟΔΟΣΑ", &query), "{query:?}");
}

#[test]
fn large_alternations_keep_every_branch_or_fall_back() {
    let words = |count: usize| (0..count).map(|i| format!("word{i:04}")).collect::<Vec<_>>();
    let fitting = words(MAX_FRAGMENTS);
    let expected: Vec<&str> = fitting.iter().map(String::as_str).collect();
    assert_eq!(required_fragments(&fitting.join("|")), any(&expected));
    assert_eq!(required_fragments(&words(MAX_FRAGMENTS + 1).join("|")), FragmentQuery::Any);
}

#[test]
fn large_patterns_stay_bounded() {
    // Each of these would explode without the size limits.
    for pattern in [
        "(?i)(sk){40}".to_string(),
        "(((abc){50}){50}){4}".to_string(),
        "[ab][cd]".repeat(100),
        format!("({})", vec!["(aaa|bbb)x*"; 60].join("")),
        "a".repeat(5_000),
    ] {
        let mut fragments = BTreeSet::new();
        required_fragments(&pattern).collect_fragments(&mut fragments);
        assert!(!fragments.is_empty() && fragments.len() <= MAX_FRAGMENTS,
            "{} fragments", fragments.len());
        assert!(fragments.iter().all(|text| text.len() <= MAX_STRING_BYTES));
    }
}

/// Regexes built from the constructs the extractor treats specially.
fn regex_strategy() -> impl Strategy<Value = String> {
    let leaf = prop::sample::select(vec![
        "foo", "Bar", "a", "_", "todo", "Σ", "ſ", "İ", "é", "e\u{301}", " ", "//", "-", "=",
        r"\s", r"\d", r"\w", ".", "[ab]", "[a-z]", "[^a]", "[-x]", r"\b", "^", "$", "",
        "(?i:task)", "(?i:Σ)", r"\W",
    ]).prop_map(str::to_string);
    leaf.prop_recursive(5, 40, 5, |inner| prop_oneof![
        4 => prop::collection::vec(inner.clone(), 1..5).prop_map(|parts| parts.concat()),
        2 => prop::collection::vec(inner.clone(), 1..4)
            .prop_map(|parts| format!("({})", parts.join("|"))),
        2 => (inner, prop::sample::select(vec!["?", "*", "+", "{2}", "{1,3}", "{2,}", "{0,2}"]))
            .prop_map(|(part, count)| format!("(?:{part}){count}")),
    ])
}

/// A pattern together with text that it can generate, so that most cases match.
fn pattern_and_match() -> impl Strategy<Value = (String, String)> {
    regex_strategy().prop_flat_map(|pattern| {
        let hir = regex_syntax::ParserBuilder::new().build().parse(&pattern).unwrap();
        // The generator does not support assertions; drop them for the text only.
        let text = proptest::string::string_regex(&without_assertions(&hir).to_string())
            .map(|strategy| strategy.boxed())
            .unwrap_or_else(|_| Just(String::new()).boxed());
        (Just(pattern), text)
    })
}

fn without_assertions(hir: &regex_syntax::hir::Hir) -> regex_syntax::hir::Hir {
    use regex_syntax::hir::{Hir, HirKind, Repetition};
    match hir.kind() {
        HirKind::Look(_) => Hir::empty(),
        HirKind::Capture(capture) => without_assertions(&capture.sub),
        HirKind::Concat(parts) => Hir::concat(parts.iter().map(without_assertions).collect()),
        HirKind::Alternation(parts) => {
            Hir::alternation(parts.iter().map(without_assertions).collect())
        }
        HirKind::Repetition(repetition) => Hir::repetition(Repetition {
            sub: Box::new(without_assertions(&repetition.sub)),
            ..repetition.clone()
        }),
        _ => hir.clone(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    /// The contract behind the prefilter: no matching text is ever rejected.
    #[test]
    fn matching_text_always_satisfies_the_query(
        (pattern, matched) in pattern_and_match(),
        before in "[a-zΣ_ /-]{0,3}",
        after in "[a-zΣ_ /-]{0,3}",
    ) {
        let regex = regex::RegexBuilder::new(&pattern)
            .multi_line(true).crlf(true).build().unwrap();
        let query = required_fragments(&pattern);
        for text in [format!("{before}{matched}{after}"), matched] {
            prop_assert!(!regex.is_match(&text) || satisfies(&text, &query),
                "{pattern:?} matches {text:?}, but the query is {query:?}");
        }
    }
}

#[cfg(test)]
mod top_level_alternation_tests {
    use super::super::grep_literal_extract::regex_has_top_level_alternation;

    #[test]
    fn pure_alternation_is_detected() {
        assert!(regex_has_top_level_alternation("foo|bar"));
    }

    #[test]
    fn alternation_in_capture_group_is_detected() {
        assert!(regex_has_top_level_alternation("(foo|bar)"));
    }

    #[test]
    fn alternation_with_anchors_is_detected() {
        assert!(regex_has_top_level_alternation("^(foo|bar)$"));
        assert!(regex_has_top_level_alternation("^foo|bar$"));
    }

    #[test]
    fn nested_alternation_inside_capture_is_detected() {
        // `A|(B|C)` — the OUTER level is already alternation, so this is
        // exactly the shape the advisory targets.
        assert!(regex_has_top_level_alternation("foo|(bar|baz)"));
    }

    #[test]
    fn no_alternation_is_not_detected() {
        assert!(!regex_has_top_level_alternation("foo"));
        assert!(!regex_has_top_level_alternation("foo.*bar"));
        assert!(!regex_has_top_level_alternation("^pub fn"));
        assert!(!regex_has_top_level_alternation(r"\d+"));
    }

    #[test]
    fn character_class_is_not_alternation() {
        // `[ab]` is a single Class node, NOT an Alternation. The advisory
        // would be misleading here (you can't "split" a char class into
        // separate terms[] meaningfully).
        assert!(!regex_has_top_level_alternation("[abc]+"));
        assert!(!regex_has_top_level_alternation("[a-z]"));
    }

    #[test]
    fn alternation_with_non_literal_branch_still_detected() {
        // `\d|x` IS top-level alternation. The advisory still applies even
        // though one branch is a char class — splitting into
        // `terms=["\\d", "x"]` is still semantically valid and gives the
        // extractor a chance to handle each branch on its own merits.
        assert!(regex_has_top_level_alternation(r"\d|x"));
    }

    #[test]
    fn alternation_inside_concat_is_not_top_level() {
        // `foo(A|B)bar` — the concat has THREE non-anchor children
        // (`foo`, `(A|B)`, `bar`). The user's intent is "foo, then A or B,
        // then bar" — not separable into independent terms[]. Out of scope.
        assert!(!regex_has_top_level_alternation("foo(bar|baz)quux"));
    }

    #[test]
    fn invalid_regex_returns_false() {
        // Conservative: never advise on a pattern we couldn't parse.
        assert!(!regex_has_top_level_alternation("[unclosed"));
        assert!(!regex_has_top_level_alternation("(?P<"));
    }

    #[test]
    fn empty_pattern_returns_false() {
        assert!(!regex_has_top_level_alternation(""));
    }

    #[test]
    fn user_story_canonical_example_is_detected() {
        // The exact regex from the live measurement that motivated the
        // advisory: `OrgApp.*TypeId|App.*TypeId\s*=\s*\d`.
        assert!(regex_has_top_level_alternation(
            r"OrgApp.*TypeId|App.*TypeId\s*=\s*\d"
        ));
    }
}

