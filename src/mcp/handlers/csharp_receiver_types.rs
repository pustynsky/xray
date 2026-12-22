//! What is known about the type of a C# receiver: which `this` parameters of
//! extension methods it fits, and which types it inherits from.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::definitions::{
    canonical_csharp_type, split_csharp_type_arguments, split_csharp_type_list,
    CSharpExtensionParameter, DefinitionEntry, DefinitionIndex, DefinitionKind,
};

use super::callers::csharp_type_definition_is_generic;

/// How a receiver fits a `this` parameter, closest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum CSharpExtensionFit {
    SameType,
    TypeParameter,
    BaseType,
    Object,
    /// The index does not show whether the receiver converts to the parameter.
    Unproven,
    No,
}

impl CSharpExtensionFit {
    /// Whether C# certainly prefers this fit. A fit that is not proven loses
    /// only to the receiver's own type.
    pub(super) fn is_closer_than(self, other: Self) -> bool {
        self < other && (other != Self::Unproven || self == Self::SameType)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CSharpInheritance {
    Yes,
    No,
    /// The receiver type is not indexed.
    Unknown,
}

pub(super) struct CSharpReceiverTypes<'a> {
    def_idx: &'a DefinitionIndex,
    owner: String,
    arguments: Option<String>,
    self_receiver: bool,
    /// Base types and interfaces by short name: full name and type arguments.
    bases: HashMap<String, Vec<(String, Option<String>)>>,
    /// The receiver type is indexed, predefined or a known collection.
    receiver_is_known: bool,
    /// Every base type is known as well.
    complete: bool,
    /// The type has bases that its declaration does not list.
    has_implicit_bases: bool,
    /// Several unrelated types share the receiver's name or a base type's name.
    name_is_shared: bool,
}

impl<'a> CSharpReceiverTypes<'a> {
    pub(super) fn new(def_idx: &'a DefinitionIndex, receiver: &str, self_receiver: bool) -> Self {
        let (owner, arguments) = split_csharp_type_arguments(receiver);
        let arguments = arguments.map(str::to_string);
        let mut types = Self {
            def_idx,
            owner,
            arguments,
            self_receiver,
            bases: HashMap::new(),
            receiver_is_known: true,
            complete: true,
            has_implicit_bases: false,
            name_is_shared: false,
        };
        let mut pending = vec![receiver.to_string()];
        let mut seen: HashSet<String> = pending.iter().cloned().collect();
        let mut is_receiver = true;
        while let Some(current) = pending.pop() {
            let bases = types.direct_bases(&current, is_receiver);
            if is_receiver {
                types.receiver_is_known = bases.is_some();
            }
            is_receiver = false;
            let Some(bases) = bases else {
                types.complete = false;
                continue;
            };
            for base in bases {
                if !seen.insert(base.clone()) {
                    continue;
                }
                let (owner, arguments) = split_csharp_type_arguments(&base);
                let arguments = arguments.map(str::to_string);
                types.bases.entry(short_name(&owner).to_string()).or_default()
                    .push((owner, arguments));
                pending.push(base);
            }
        }
        types
    }

    /// Base types of one type, or `None` when the type is not known.
    fn direct_bases(&mut self, type_name: &str, is_receiver: bool) -> Option<Vec<String>> {
        let (owner, arguments) = split_csharp_type_arguments(type_name);
        if type_name == "System.String" {
            self.has_implicit_bases = true;
            return Some(vec!["IEnumerable<System.Char>".to_string()]);
        }
        if is_predefined_type(&owner) {
            self.has_implicit_bases = true;
            return Some(Vec::new());
        }
        if let Some(bases) = known_collection_bases(short_name(&owner), arguments) {
            self.has_implicit_bases = true;
            return Some(bases);
        }

        let accepts_missing_arguments = is_receiver && self.self_receiver;
        let definitions: Vec<_> = indexed_types(self.def_idx, short_name(&owner))
            .filter(|definition| {
                accepts_missing_arguments
                    || csharp_type_definition_is_generic(definition) == arguments.is_some()
            })
            .collect();
        if definitions.is_empty() {
            return None;
        }
        self.name_is_shared |= definitions.len() > 1
            && !definitions.iter()
                .all(|definition| definition.modifiers.iter().any(|modifier| modifier == "partial"));
        self.has_implicit_bases |= definitions.iter().any(|definition| {
            matches!(
                definition.kind,
                DefinitionKind::Struct | DefinitionKind::Record | DefinitionKind::Enum
            )
        });
        Some(definitions.iter()
            .filter(|definition| definition.kind != DefinitionKind::Enum)
            .flat_map(|definition| &definition.base_types)
            .map(|base| canonical_csharp_type(base))
            .collect())
    }

    pub(super) fn fit(
        &self,
        target: &str,
        parameter: CSharpExtensionParameter,
    ) -> CSharpExtensionFit {
        match parameter {
            CSharpExtensionParameter::TypeParameter => return CSharpExtensionFit::TypeParameter,
            CSharpExtensionParameter::ConstrainedTypeParameter => {
                return CSharpExtensionFit::Unproven;
            }
            CSharpExtensionParameter::Type
            | CSharpExtensionParameter::OpenType
            | CSharpExtensionParameter::PartlyOpenType => {}
        }
        let (target_owner, target_arguments) = split_csharp_type_arguments(target);
        if same_type_name(&self.owner, &target_owner) {
            // `this` in a generic type is recorded without type arguments.
            let arguments_are_missing = self.self_receiver && self.arguments.is_none();
            if self.arguments.is_some() == target_arguments.is_some() || arguments_are_missing {
                return match type_arguments_fit(
                    self.arguments.as_deref(),
                    target_arguments,
                    parameter,
                ) {
                    Some(true) => CSharpExtensionFit::SameType,
                    Some(false) => CSharpExtensionFit::No,
                    None => CSharpExtensionFit::Unproven,
                };
            }
        }
        let target_short = short_name(&target_owner);
        let mut target_is_indexed = indexed_types(self.def_idx, target_short).peekable();
        if target == "System.Object" || (target == "Object" && target_is_indexed.peek().is_none()) {
            return CSharpExtensionFit::Object;
        }

        let from_bases = self.bases.get(target_short).into_iter().flatten()
            .filter(|(base, arguments)| {
                same_type_name(base, &target_owner)
                    && arguments.is_some() == target_arguments.is_some()
            })
            .map(|(_, arguments)| {
                match type_arguments_fit(arguments.as_deref(), target_arguments, parameter) {
                    Some(true) if !self.name_is_shared => CSharpExtensionFit::BaseType,
                    Some(false) => CSharpExtensionFit::No,
                    _ => CSharpExtensionFit::Unproven,
                }
            })
            .min();
        if let Some(fit) = from_bases {
            return fit;
        }

        let may_be_implicit = self.has_implicit_bases
            && target_is_indexed.peek().is_none()
            && known_collection_bases(target_short, target_arguments).is_none()
            && is_common_implicit_base(target_short);
        if is_predefined_type(&target_owner) {
            CSharpExtensionFit::No
        } else if !self.complete || may_be_implicit {
            CSharpExtensionFit::Unproven
        } else {
            CSharpExtensionFit::No
        }
    }

    /// Whether the receiver inherits members of the type with this full name.
    pub(super) fn inheritance(&self, qualified_type: &str) -> CSharpInheritance {
        if self.bases.get(short_name(qualified_type)).into_iter().flatten()
            .any(|(base, _)| same_type_name(base, qualified_type))
        {
            CSharpInheritance::Yes
        } else if self.receiver_is_known {
            CSharpInheritance::No
        } else {
            CSharpInheritance::Unknown
        }
    }
}

/// `None` when the arguments differ but a conversion can still exist.
fn type_arguments_fit(
    source: Option<&str>,
    target: Option<&str>,
    parameter: CSharpExtensionParameter,
) -> Option<bool> {
    match (source, target) {
        _ if source == target => Some(true),
        _ if parameter == CSharpExtensionParameter::OpenType => Some(true),
        (Some(_), Some(target))
            if parameter == CSharpExtensionParameter::Type
                && is_predefined_type(target)
                && target != "System.Object" =>
        {
            Some(false)
        }
        _ => None,
    }
}

fn indexed_types<'a>(
    def_idx: &'a DefinitionIndex,
    short_name: &'a str,
) -> impl Iterator<Item = &'a DefinitionEntry> {
    def_idx.name_index.get(&short_name.to_lowercase())
        .into_iter()
        .flatten()
        .filter_map(|&index| def_idx.definitions.get(index as usize))
        .filter(move |definition| {
            definition.name == short_name
                && matches!(
                    definition.kind,
                    DefinitionKind::Class
                        | DefinitionKind::Struct
                        | DefinitionKind::Record
                        | DefinitionKind::Interface
                        | DefinitionKind::Enum
                )
                && def_idx.files.get(definition.file_id as usize)
                    .and_then(|file| Path::new(file).extension())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("cs"))
        })
}

fn short_name(type_name: &str) -> &str {
    type_name.rsplit('.').next().unwrap_or(type_name)
}

/// One of the names can be written without its namespace or outer type.
fn same_type_name(left: &str, right: &str) -> bool {
    let is_suffix = |long: &str, short: &str| {
        long.strip_suffix(short).is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('.'))
    };
    is_suffix(left, right) || is_suffix(right, left)
}

/// Types with a C# keyword, in the form `canonical_csharp_type` writes them.
pub(super) fn is_predefined_type(type_name: &str) -> bool {
    matches!(
        type_name,
        "System.Boolean" | "System.Byte" | "System.SByte" | "System.Int16" | "System.UInt16"
            | "System.Int32" | "System.UInt32" | "System.Int64" | "System.UInt64"
            | "System.IntPtr" | "System.UIntPtr" | "System.Char" | "System.Single"
            | "System.Double" | "System.Decimal" | "System.String" | "System.Object"
    )
}

/// External types that a type can convert to without naming them as a base.
fn is_common_implicit_base(short_name: &str) -> bool {
    let mut characters = short_name.chars();
    (characters.next() == Some('I') && characters.next().is_some_and(char::is_uppercase))
        || matches!(short_name, "ValueType" | "Enum" | "Array" | "Span" | "ReadOnlySpan")
}

/// Direct bases of common .NET collections, which are not in the index.
fn known_collection_bases(short_name: &str, arguments: Option<&str>) -> Option<Vec<String>> {
    let Some(arguments) = arguments else {
        return (short_name == "IEnumerable").then(Vec::new);
    };
    let bases: &[&str] = match (short_name, split_csharp_type_list(arguments).len()) {
        ("[]", _) => &["IList", "IReadOnlyList"],
        (
            "List" | "Collection" | "ReadOnlyCollection" | "ObservableCollection"
            | "ImmutableArray" | "ImmutableList",
            1,
        ) => &["IList", "IReadOnlyList"],
        ("HashSet" | "SortedSet", 1) => &["ISet", "IReadOnlyCollection"],
        ("LinkedList", 1) => &["ICollection", "IReadOnlyCollection"],
        ("Queue" | "Stack" | "ConcurrentBag" | "ConcurrentQueue" | "ConcurrentStack", 1) => {
            &["IReadOnlyCollection"]
        }
        ("IList" | "ISet", 1) => &["ICollection"],
        ("IReadOnlyList", 1) => &["IReadOnlyCollection"],
        ("IOrderedQueryable", 1) => &["IQueryable"],
        ("ICollection" | "IReadOnlyCollection" | "IQueryable" | "IOrderedEnumerable", 1) => {
            &["IEnumerable"]
        }
        ("IEnumerable", 1) => return Some(vec!["IEnumerable".to_string()]),
        (
            "Dictionary" | "SortedDictionary" | "SortedList" | "ConcurrentDictionary"
            | "ImmutableDictionary",
            2,
        ) => &["IDictionary", "IReadOnlyDictionary"],
        ("IDictionary", 2) => return Some(vec![format!("ICollection<KeyValuePair<{arguments}>>")]),
        ("IReadOnlyDictionary", 2) => {
            return Some(vec![format!("IReadOnlyCollection<KeyValuePair<{arguments}>>")]);
        }
        _ => return None,
    };
    Some(bases.iter().map(|base| format!("{base}<{arguments}>")).collect())
}
