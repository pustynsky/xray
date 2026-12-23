//! Required-fragment extraction for `xray_grep` `lineRegex` mode (AC-4).
//!
//! Answers one question: *"which words must a file contain for this regex to
//! be able to match in it?"* The answer is a [`FragmentQuery`], an AND/OR tree
//! of word fragments that `compute_literal_prefilter` in `grep.rs` evaluates
//! against the trigram index before any file is read.
//!
//! The whole regex is analysed, not only its beginning: `//\s*(TODO|FIXME)`
//! needs `todo` OR `fixme`, and `foo[a-z]+bar` needs `foo` AND `bar`. The
//! approach follows Russ Cox, "Regular Expression Matching with a Trigram
//! Index": each node reports either every string it can match, or the strings
//! it can start and end with plus what must appear in between.
//!
//! Every simplification may only make the query weaker. A query that is too
//! strong would silently drop matches, so anything uncertain (large character
//! classes, `x*`, size limits, a pattern that does not parse) becomes
//! [`FragmentQuery::Any`], and the caller scans every file. The per-line regex
//! still decides on each candidate file.
//!
//! Strings are kept in the form the index stores: word characters are
//! lowercased, and each run of other characters is one separator, because the
//! tokenizer splits there and no indexed token spans it.

use std::collections::BTreeSet;

use regex_syntax::hir::{Class, Hir, HirKind, Repetition};
use regex_syntax::ParserBuilder;

/// Minimum fragment length, in characters, that yields a trigram. Shorter
/// fragments cannot be looked up, so they add no constraint.
pub(super) const MIN_LITERAL_LEN: usize = 3;

/// Largest set of alternative strings tracked for one part of the pattern.
const MAX_STRINGS: usize = 64;
/// Largest string, in bytes, built by joining neighbouring parts.
const MAX_STRING_BYTES: usize = 256;
/// Character classes with more members than this are treated as "anything".
const MAX_CLASS_CHARS: usize = 64;
/// Copies of a repeated part (`x{n}`) that are spelled out.
const MAX_REPEAT_COPIES: u32 = 8;
/// Queries with more distinct fragments than this are not worth looking up.
const MAX_FRAGMENTS: usize = 256;

/// Stands for one or more characters that split tokens.
const SEPARATOR: &str = " ";

/// Condition on the word fragments of a file. Every file with a regex match
/// satisfies it. The reverse does not hold.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum FragmentQuery {
    /// No constraint: any file may match.
    Any,
    /// Some token of the file contains this lowercased fragment.
    Fragment(String),
    /// All conditions hold.
    And(Vec<FragmentQuery>),
    /// At least one condition holds.
    Or(Vec<FragmentQuery>),
}

impl FragmentQuery {
    pub(super) fn and(parts: impl IntoIterator<Item = FragmentQuery>) -> Self {
        let mut unique = BTreeSet::new();
        for part in parts {
            match part {
                Self::Any => {}
                Self::And(inner) => unique.extend(inner),
                other => {
                    unique.insert(other);
                }
            }
        }
        let mut parts: Vec<_> = unique.into_iter().collect();
        // `apptype` already implies `app`.
        drop_redundant(&mut parts, |text, other| other.contains(text));
        match parts.len() {
            0 => Self::Any,
            1 => parts.remove(0),
            _ => Self::And(parts),
        }
    }

    /// `Any` when there are no parts: a pattern that never matches is left to
    /// the full scan rather than special-cased.
    pub(super) fn or(parts: impl IntoIterator<Item = FragmentQuery>) -> Self {
        let mut unique = BTreeSet::new();
        for part in parts {
            match part {
                Self::Any => return Self::Any,
                Self::Or(inner) => unique.extend(inner),
                other => {
                    unique.insert(other);
                }
            }
        }
        let mut parts: Vec<_> = unique.into_iter().collect();
        // Every file with `foobar` is already found through `bar`.
        drop_redundant(&mut parts, |text, other| text.contains(other));
        match parts.len() {
            0 => Self::Any,
            1 => parts.remove(0),
            _ => Self::Or(parts),
        }
    }

    /// Condition implied by a part that matches exactly one of `strings`.
    fn one_of(strings: &BTreeSet<String>) -> Self {
        Self::or(strings.iter().map(|text| {
            Self::and(text.split(SEPARATOR)
                .filter(|word| word.chars().count() >= MIN_LITERAL_LEN)
                .map(|word| Self::Fragment(word.to_string())))
        }))
    }

    /// Adds every fragment in the query to `out`.
    pub(super) fn collect_fragments(&self, out: &mut BTreeSet<String>) {
        match self {
            Self::Any => {}
            Self::Fragment(text) => {
                out.insert(text.clone());
            }
            Self::And(parts) | Self::Or(parts) => {
                for part in parts {
                    part.collect_fragments(out);
                }
            }
        }
    }
}

/// Removes each fragment for which `is_redundant(fragment, other)` holds for
/// some other fragment in the list. Quadratic, so long lists stay as they are.
fn drop_redundant(parts: &mut Vec<FragmentQuery>, is_redundant: fn(&str, &str) -> bool) {
    if parts.len() > MAX_STRINGS {
        return;
    }
    let fragments: Vec<String> = parts.iter().filter_map(|part| match part {
        FragmentQuery::Fragment(text) => Some(text.clone()),
        _ => None,
    }).collect();
    parts.retain(|part| match part {
        FragmentQuery::Fragment(text) => !fragments.iter()
            .any(|other| other != text && is_redundant(text, other)),
        _ => true,
    });
}

/// Returns the condition a file must satisfy to contain a match of `pattern`,
/// or [`FragmentQuery::Any`] when no useful condition can be proven.
pub(super) fn required_fragments(pattern: &str) -> FragmentQuery {
    // Defaults mirror the `regex` crate. `multi_line` and `crlf`, which the
    // caller also sets, only change anchors and `.`; neither adds a constraint.
    let Ok(hir) = ParserBuilder::new().build().parse(pattern) else {
        return FragmentQuery::Any;
    };
    let query = analyze(&hir).into_query();
    let mut fragments = BTreeSet::new();
    query.collect_fragments(&mut fragments);
    if fragments.len() > MAX_FRAGMENTS {
        return FragmentQuery::Any;
    }
    query
}

/// What is known about the text matched by one regex node.
enum Matched {
    /// The complete set of strings the node can match.
    Exact(BTreeSet<String>),
    /// The node's text starts with one of `prefixes`, ends with one of
    /// `suffixes` (they may overlap), and implies `required`.
    Open {
        prefixes: BTreeSet<String>,
        suffixes: BTreeSet<String>,
        required: FragmentQuery,
    },
}

impl Matched {
    fn anything() -> Self {
        Self::Open {
            prefixes: only(""),
            suffixes: only(""),
            required: FragmentQuery::Any,
        }
    }

    fn into_query(self) -> FragmentQuery {
        match self {
            Self::Exact(strings) => FragmentQuery::one_of(&strings),
            Self::Open { required, .. } => required,
        }
    }
}

fn only(text: &str) -> BTreeSet<String> {
    BTreeSet::from([text.to_string()])
}

fn analyze(hir: &Hir) -> Matched {
    match hir.kind() {
        // Assertions consume no text. Ignoring them only weakens the query.
        HirKind::Empty | HirKind::Look(_) => Matched::Exact(only("")),
        HirKind::Literal(literal) => match std::str::from_utf8(&literal.0) {
            Ok(text) => {
                let mut sequence = Sequence::new();
                for c in text.chars() {
                    sequence.push_exact(BTreeSet::from_iter(indexed_forms(c)));
                }
                sequence.finish()
            }
            Err(_) => Matched::anything(),
        },
        HirKind::Class(class) => analyze_class(class),
        HirKind::Capture(capture) => analyze(&capture.sub),
        HirKind::Concat(parts) => {
            let mut sequence = Sequence::new();
            for part in parts {
                sequence.push(analyze(part));
            }
            sequence.finish()
        }
        HirKind::Alternation(branches) => {
            analyze_alternation(branches.iter().map(analyze).collect())
        }
        HirKind::Repetition(repetition) => analyze_repetition(repetition),
    }
}

/// Text that `c` can become in an indexed token.
fn indexed_forms(c: char) -> Vec<String> {
    if !c.is_alphanumeric() && c != '_' {
        vec![SEPARATOR.to_string()]
    } else if c == '\u{03A3}' {
        // Lowercasing a whole token turns a final capital sigma into the
        // word-final form, and one character cannot tell which applies.
        vec!["\u{03C3}".to_string(), "\u{03C2}".to_string()]
    } else {
        vec![c.to_lowercase().collect()]
    }
}

fn analyze_class(class: &Class) -> Matched {
    let ranges: Vec<(char, char)> = match class {
        Class::Unicode(class) => class.iter().map(|r| (r.start(), r.end())).collect(),
        Class::Bytes(class) if class.is_ascii() => {
            class.iter().map(|r| (char::from(r.start()), char::from(r.end()))).collect()
        }
        Class::Bytes(_) => return Matched::anything(),
    };
    let mut strings = BTreeSet::new();
    let members = ranges.into_iter().flat_map(|(start, end)| start..=end);
    for (seen, c) in members.enumerate() {
        if seen == MAX_CLASS_CHARS {
            return Matched::anything();
        }
        strings.extend(indexed_forms(c));
    }
    // `[a-z]` as 26 strings only uses up the budget for useful neighbours.
    if strings.is_empty() || strings.len() > MAX_STRINGS / 4 {
        return Matched::anything();
    }
    Matched::Exact(strings)
}

fn analyze_alternation(branches: Vec<Matched>) -> Matched {
    let mut exact = true;
    let mut all_prefixes = BTreeSet::new();
    let mut all_suffixes = BTreeSet::new();
    let mut conditions = Vec::with_capacity(branches.len());
    for branch in branches {
        match &branch {
            Matched::Exact(strings) => {
                all_prefixes.extend(strings.iter().cloned());
                all_suffixes.extend(strings.iter().cloned());
            }
            Matched::Open { prefixes, suffixes, .. } => {
                exact = false;
                all_prefixes.extend(prefixes.iter().cloned());
                all_suffixes.extend(suffixes.iter().cloned());
            }
        }
        conditions.push(branch.into_query());
    }
    if exact && all_prefixes.len() <= MAX_STRINGS {
        return Matched::Exact(all_prefixes);
    }
    let bounded = |strings: BTreeSet<String>| {
        if strings.len() <= MAX_STRINGS { strings } else { only("") }
    };
    Matched::Open {
        prefixes: bounded(all_prefixes),
        suffixes: bounded(all_suffixes),
        required: FragmentQuery::or(conditions),
    }
}

fn analyze_repetition(repetition: &Repetition) -> Matched {
    let sub = analyze(&repetition.sub);
    let mut strings = match sub {
        Matched::Exact(strings) => strings,
        Matched::Open { .. } if repetition.min == 0 => return Matched::anything(),
        // The first copy sets the prefix and the last one the suffix.
        open => return open,
    };
    // Any number of separators is still one separator.
    let separators_only = strings.iter().all(|text| text.is_empty() || text == SEPARATOR);
    if repetition.min == 0 {
        if !separators_only && repetition.max != Some(1) {
            return Matched::anything();
        }
        strings.insert(String::new());
        return if strings.len() <= MAX_STRINGS {
            Matched::Exact(strings)
        } else {
            Matched::anything()
        };
    }
    if separators_only {
        return Matched::Exact(strings);
    }
    let mut copies = 1;
    let mut joined = strings.clone();
    while copies < repetition.min.min(MAX_REPEAT_COPIES) {
        let Some(longer) = join(&joined, &strings) else { break };
        joined = longer;
        copies += 1;
    }
    if repetition.max == Some(copies) {
        return Matched::Exact(joined);
    }
    Matched::Open {
        required: FragmentQuery::one_of(&joined),
        prefixes: joined.clone(),
        suffixes: joined,
    }
}

/// All concatenations of a string from `left` and one from `right`, or `None`
/// when the result would exceed the size limits.
fn join(left: &BTreeSet<String>, right: &BTreeSet<String>) -> Option<BTreeSet<String>> {
    let mut joined = BTreeSet::new();
    for start in left {
        for end in right {
            if !start.is_empty() && !end.is_empty() && start.len() + end.len() > MAX_STRING_BYTES {
                return None;
            }
            let end = if start.ends_with(SEPARATOR) {
                end.strip_prefix(SEPARATOR).unwrap_or(end)
            } else {
                end
            };
            joined.insert(format!("{start}{end}"));
            if joined.len() > MAX_STRINGS {
                return None;
            }
        }
    }
    Some(joined)
}

/// Joins the parts of a concatenation from left to right. `tail` holds the
/// strings the text so far can end with, back to the last point where the
/// known text was interrupted.
struct Sequence {
    prefixes: Option<BTreeSet<String>>,
    tail: BTreeSet<String>,
    required: Vec<FragmentQuery>,
}

impl Sequence {
    fn new() -> Self {
        Self { prefixes: None, tail: only(""), required: Vec::new() }
    }

    fn push(&mut self, part: Matched) {
        match part {
            Matched::Exact(strings) => self.push_exact(strings),
            Matched::Open { prefixes, suffixes, required } => {
                if let Some(joined) = join(&self.tail, &prefixes) {
                    self.tail = joined;
                }
                self.interrupt(suffixes);
                self.required.push(required);
            }
        }
    }

    fn push_exact(&mut self, strings: BTreeSet<String>) {
        match join(&self.tail, &strings) {
            Some(joined) => self.tail = joined,
            None => self.interrupt(strings),
        }
    }

    /// Records what `tail` implies and continues from `next`.
    fn interrupt(&mut self, next: BTreeSet<String>) {
        let finished = std::mem::replace(&mut self.tail, next);
        self.required.push(FragmentQuery::one_of(&finished));
        self.prefixes.get_or_insert(finished);
    }

    fn finish(mut self) -> Matched {
        let Some(prefixes) = self.prefixes else {
            return Matched::Exact(self.tail);
        };
        self.required.push(FragmentQuery::one_of(&self.tail));
        Matched::Open {
            prefixes,
            suffixes: self.tail,
            required: FragmentQuery::and(self.required),
        }
    }
}

/// Returns `true` when `pattern` contains a top-level `|` alternation
/// (also matches when the alternation is wrapped in a single capture group
/// or anchored with `^`/`$`).
///
/// Currently unused at call sites: the alternation-split advisory that
/// originally consumed this helper was reverted (see CHANGELOG entry
/// "Reverted — `xray_grep` `lineRegex` alternation-split advisory") after
/// distributivity proofs showed splitting does not change the prefilter
/// candidate set in our pipeline. The detector is retained because it is
/// a correct, low-cost building block likely to be useful for a future
/// per-line-regex complexity advisory or any other "is this regex an
/// OR'd composite?" classifier.
///
/// Conservative on parse failure: returns `false`.
#[allow(dead_code)]
pub(super) fn regex_has_top_level_alternation(pattern: &str) -> bool {
    let Ok(hir) = ParserBuilder::new().build().parse(pattern) else {
        return false;
    };
    hir_is_top_level_alternation(&hir)
}

/// Recursive helper: peels off `^`/`$` anchors and single-capture groups
/// (e.g. `(A|B)` and `^(A|B)$`) before checking for `Alternation` at the
/// root. We deliberately do NOT recurse into concatenations beyond peeling
/// pure-anchor prefixes/suffixes — deeply nested alternations like
/// `foo(A|B)bar` are not the target of the advisory (the user's intent is
/// already "match X around something" and splitting wouldn't preserve
/// semantics cleanly).
#[allow(dead_code)]
fn hir_is_top_level_alternation(hir: &Hir) -> bool {
    match hir.kind() {
        HirKind::Alternation(_) => true,
        // `(A|B)` parses as a Capture wrapping an Alternation.
        HirKind::Capture(c) => hir_is_top_level_alternation(c.sub.as_ref()),
        // `^(A|B)$` parses as a Concat of [Look(Start), inner, Look(End)].
        // Peel pure-anchor edges; if the only non-anchor child is itself
        // a top-level alternation, count it.
        HirKind::Concat(parts) => {
            let mut non_anchors = parts
                .iter()
                .filter(|h| !matches!(h.kind(), HirKind::Look(_)));
            let Some(first) = non_anchors.next() else {
                return false;
            };
            if non_anchors.next().is_some() {
                // More than one non-anchor child — e.g. `foo(A|B)`.
                // Out of scope for the advisory.
                return false;
            }
            hir_is_top_level_alternation(first)
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "grep_literal_extract_tests.rs"]
mod tests;
