use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{CallSiteKind, DefinitionIndex, DefinitionKind, TsJsxTarget};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ImportKind {
    Named,
    Default,
    Namespace,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ImportFact {
    pub module: String,
    pub local: String,
    pub name: String,
    pub kind: ImportKind,
    pub type_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) enum ExportTarget {
    Local { name: String, line: Option<u32> },
    Reexport { module: String, name: String },
    Star(String),
    Unsupported,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ExportFact {
    pub name: String,
    pub target: ExportTarget,
    pub type_only: bool,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(crate) struct ModuleFacts {
    pub imports: Vec<ImportFact>,
    pub exports: Vec<ExportFact>,
    /// File-local definition ordinal to zero-based positions of parameters marked `?`.
    pub optional_parameters: BTreeMap<usize, Vec<usize>>,
    /// File-local signature ordinals, with an implementation ordinal when linked.
    pub method_declarations: BTreeMap<usize, Option<usize>>,
    /// Non-leading bodyless signatures map to the first signature for graph queries only.
    pub declaration_group_members: BTreeMap<usize, usize>,
    pub overloads: BTreeMap<usize, TsOverloadGroup>,
    /// The argument evidence for each indexed call site, in call-site order.
    pub invocation_shapes: BTreeMap<usize, Vec<Option<TsInvocationShape>>>,
    pub symbols: BTreeMap<usize, TsSymbolFacts>,
    /// Statically observed Angular route and bootstrap references, in source order.
    pub angular_roots: Vec<AngularRootFact>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum AngularRootEvidence {
    RouteComponent,
    RouteLoadComponent,
    BootstrapApplication,
    NgModuleBootstrap,
}

impl AngularRootEvidence {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::RouteComponent => "route_component",
            Self::RouteLoadComponent => "route_load_component",
            Self::BootstrapApplication => "bootstrap_application",
            Self::NgModuleBootstrap => "ngmodule_bootstrap",
        }
    }

    pub(crate) fn node_kind(self) -> &'static str {
        match self {
            Self::RouteComponent | Self::RouteLoadComponent => "angular_route_root",
            Self::BootstrapApplication | Self::NgModuleBootstrap => "angular_bootstrap_root",
        }
    }

    pub(crate) fn unresolved_reason(self, dynamic: bool) -> &'static str {
        match (self, dynamic) {
            (Self::RouteComponent | Self::RouteLoadComponent, true) => "angular_dynamic_route_component",
            (Self::RouteComponent | Self::RouteLoadComponent, false) => "angular_route_component_unresolved",
            (Self::BootstrapApplication | Self::NgModuleBootstrap, true) => "angular_dynamic_bootstrap_component",
            (Self::BootstrapApplication | Self::NgModuleBootstrap, false) => "angular_bootstrap_component_unresolved",
        }
    }
}

/// A component reference as written in source; resolution happens per index generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum AngularRootTarget {
    /// A top-level class declared in the same file.
    Local { name: String },
    /// An index into the file's import facts.
    Import { binding: u32 },
    /// `import('module').then(m => m.name)`; `default` for a bare dynamic import.
    Lazy { module: String, name: String },
    /// Not statically provable: computed, shadowed, local or unknown.
    Dynamic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AngularRootFact {
    pub evidence: AngularRootEvidence,
    pub line: u32,
    pub target: AngularRootTarget,
}

/// A literal custom-element start tag in an indexed HTML file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HostElementFact {
    pub selector: String,
    pub line: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TsSymbolFacts {
    pub digest: [u8; 32],
    pub overload: Option<TsOverloadSignature>,
}

fn ts_symbol_public_id(module: &str, digest: &[u8; 32]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"ts:v1\0");
    hash.update((module.len() as u64).to_le_bytes());
    hash.update(module.as_bytes());
    hash.update(digest);
    format!("ts:v1:{:x}", hash.finalize())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TsOverloadGroup {
    pub owner: usize,
    pub signatures: Vec<TsOverloadSignature>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TsOverloadSignature {
    pub required: usize,
    pub required_without_type_arguments: usize,
    pub parameters: Vec<u8>,
    pub rest: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TsInvocationShape {
    pub constructor_owner_line: Option<u32>,
    pub static_receiver: Option<bool>,
    pub has_type_arguments: bool,
    /// Unknown arguments have a zero type mask; a spread leaves arity unknown.
    pub arguments: Option<Vec<u8>>,
}

impl TsOverloadSignature {
    fn applies(&self, call: &TsInvocationShape) -> bool {
        let Some(args) = &call.arguments else { return true };
        let required = if call.has_type_arguments { self.required } else { self.required_without_type_arguments };
        args.len() >= required
            && (self.rest.is_some() || args.len() <= self.parameters.len())
            && args.iter().enumerate().all(|(position, &arg)| {
                let parameter = self.parameters.get(position).copied().or(self.rest).unwrap_or(0);
                arg == 0 || parameter == 0 || arg & parameter != 0
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) enum ModuleInput {
    Source(ModuleFacts),
    Config(Result<CompilerOptions, ConfigError>),
    Host(Vec<HostElementFact>),
    /// Indexed host markup that exceeded the scanner size limit; its elements are unknown.
    HostUnavailable,
}

impl ModuleInput {
    pub(crate) fn is_host(&self) -> bool {
        matches!(self, Self::Host(_) | Self::HostUnavailable)
    }
}

pub(crate) mod cache {
    use std::io::Read;

    use bincode::Options;
    use lz4_flex::frame::{FrameDecoder, FrameEncoder};
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _, ser::Error as _};

    use super::ModuleInput;
    use crate::definitions::DefinitionInputFingerprint;

    pub(crate) type Input = (u32, ModuleInput, Option<DefinitionInputFingerprint>);

    fn options() -> impl Options {
        bincode::DefaultOptions::new().with_limit(2_000_000_000)
    }

    pub(crate) fn serialize<S: Serializer>(inputs: &[Input], serializer: S) -> Result<S::Ok, S::Error> {
        if inputs.is_empty() {
            return serializer.serialize_bytes(&[]);
        }
        let mut frame = FrameEncoder::new(Vec::new());
        options().serialize_into(&mut frame, inputs).map_err(S::Error::custom)?;
        let bytes = frame.finish().map_err(S::Error::custom)?;
        serializer.serialize_bytes(&bytes)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Input>, D::Error> {
        let bytes = Vec::<u8>::deserialize(deserializer)?;
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        let mut frame = FrameDecoder::new(bytes.as_slice());
        let inputs = options().deserialize_from(&mut frame).map_err(D::Error::custom)?;
        if frame.read(&mut [0]).map_err(D::Error::custom)? != 0 {
            return Err(D::Error::custom("trailing TypeScript cache data"));
        }
        Ok(inputs)
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct CompilerOptions {
    base_url: Option<String>,
    paths: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) enum ConfigError {
    Invalid,
    Unsupported,
}

pub(crate) fn is_typescript_config(path: &Path) -> bool {
    cfg!(feature = "lang-typescript")
        && path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
            name.eq_ignore_ascii_case("tsconfig.json") || name.eq_ignore_ascii_case("jsconfig.json")
        })
}

#[cfg(feature = "lang-typescript")]
pub(crate) fn host_input(source: &str) -> ModuleInput {
    if source.len() > super::MAX_PARSE_SOURCE_BYTES {
        return ModuleInput::HostUnavailable;
    }
    ModuleInput::Host(
        super::extract_custom_element_starts(source)
            .into_iter()
            .map(|(selector, line)| HostElementFact { selector, line })
            .collect(),
    )
}

pub(crate) fn is_config_input(path: &Path, extensions: &[String]) -> bool {
    is_typescript_config(path) && extensions.iter().any(|ext| {
        ext.eq_ignore_ascii_case("ts") || ext.eq_ignore_ascii_case("tsx")
    })
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ProjectConfig {
    extends: Option<serde_json::Value>,
    compiler_options: CompilerOptions,
}

pub(crate) fn config_input(source: &str) -> ModuleInput {
    let parsed = jsonc(source).and_then(|json| {
        serde_json::from_slice::<ProjectConfig>(&json).map_err(|_| ConfigError::Invalid)
    }).and_then(|config| {
        if config.extends.is_some() {
            return Err(ConfigError::Unsupported);
        }
        let options = config.compiler_options;
        if options.paths.iter().any(|(key, targets)| {
            key.matches('*').count() > 1 || targets.iter().any(|target| {
                target.matches('*').count() > 1 || (!key.contains('*') && target.contains('*'))
            })
        }) {
            return Err(ConfigError::Invalid);
        }
        Ok(options)
    });
    ModuleInput::Config(parsed)
}

fn jsonc(source: &str) -> Result<Vec<u8>, ConfigError> {
    let bytes = source.trim_start_matches('\u{feff}').as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut in_string = false;
    let mut comma = None;
    while let Some(&byte) = bytes.get(i) {
        i += 1;
        if in_string {
            out.push(byte);
            match byte {
                b'\\' => {
                    out.push(*bytes.get(i).ok_or(ConfigError::Invalid)?);
                    i += 1;
                }
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (byte, bytes.get(i)) {
            (b'/', Some(b'/')) => {
                i += 1;
                while bytes.get(i).is_some_and(|&b| b != b'\r' && b != b'\n') {
                    i += 1;
                }
                out.push(b' ');
            }
            (b'/', Some(b'*')) => {
                let end = bytes[i + 1..].windows(2).position(|w| w == b"*/")
                    .ok_or(ConfigError::Invalid)?;
                i += end + 3;
                out.push(b' ');
            }
            (b'}' | b']', _) => {
                if let Some(position) = comma.take() {
                    out[position] = b' ';
                }
                out.push(byte);
            }
            (b',', _) => {
                comma = out.iter().rfind(|byte| !byte.is_ascii_whitespace())
                    .filter(|&&byte| !matches!(byte, b'[' | b'{' | b':' | b','))
                    .map(|_| out.len());
                out.push(byte);
            }
            (b, _) if b.is_ascii_whitespace() => out.push(byte),
            _ => {
                comma = None;
                in_string = byte == b'"';
                out.push(byte);
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolutionReason {
    MissingModule,
    UnsupportedModule,
    OutsideWorkspace,
    InvalidConfig,
    UnsupportedConfig,
    MissingExport,
    UnsupportedExport,
    TypeOnly,
    Cycle,
    Ambiguous,
    Limit,
    UnresolvedJsx,
}

impl ResolutionReason {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::MissingModule => "typescript_module_not_found",
            Self::UnsupportedModule => "typescript_module_unsupported",
            Self::OutsideWorkspace => "typescript_module_outside_workspace",
            Self::InvalidConfig => "typescript_config_invalid",
            Self::UnsupportedConfig => "typescript_config_unsupported",
            Self::MissingExport => "typescript_export_not_found",
            Self::UnsupportedExport => "typescript_export_unsupported",
            Self::TypeOnly => "typescript_type_only_binding",
            Self::Cycle => "typescript_reexport_cycle",
            Self::Ambiguous => "typescript_export_ambiguous",
            Self::Limit => "typescript_resolution_limit",
            Self::UnresolvedJsx => "typescript_unresolved_jsx_binding",
        }
    }
}

#[derive(Debug)]
pub(crate) enum ImportResolution {
    Exact(u32),
    Partial {
        reason: ResolutionReason,
        candidates: Vec<String>,
        total_candidates: usize,
        receiver: Option<ReceiverEvidence>,
    },
}

#[derive(Debug, Default)]
pub(crate) struct ReceiverEvidence {
    pub classes: BTreeSet<u32>,
    pub may_be_instance: bool,
    pub incomplete: bool,
}

#[derive(Debug, Default)]
pub(crate) struct ImportGraph {
    pub by_site: HashMap<(u32, usize), Arc<ImportResolution>>,
    pub by_target: HashMap<u32, Vec<(u32, usize)>>,
    pub partial_by_name: HashMap<String, Vec<(u32, usize)>>,
    /// Component class definition to the `(file, fact)` route and bootstrap references.
    pub angular_roots_by_target: HashMap<u32, Vec<(u32, usize)>>,
    /// Route and bootstrap references without one exact class target, with their reason.
    pub angular_root_gaps: Vec<(u32, usize, &'static str)>,
    /// Lowercase selector to `(file, line)` literal host elements.
    pub hosts_by_selector: HashMap<String, Vec<(u32, u32)>>,
    /// Indexed host markup files whose elements could not be scanned.
    pub unavailable_hosts: Vec<u32>,
}

impl DefinitionIndex {
    fn ts_definition_facts(&self, file: u32, definition: u32) -> Option<(&ModuleFacts, usize)> {
        let ModuleInput::Source(facts) = self.typescript_inputs.get(&file)? else { return None };
        // File publication appends definitions in parser order; compaction preserves that order.
        let local = self.file_index.get(&file)?.binary_search(&definition).ok()?;
        Some((facts, local))
    }

    // The import resolver returns the indexed declaring file, not the spelling of
    // an import. Use its workspace-relative spelling, preserving case on every OS.
    pub(crate) fn ts_symbol_module(&self, file: u32) -> Option<String> {
        let source = Path::new(self.files.get(file as usize)?);
        let relative = source.strip_prefix(Path::new(&self.root)).ok()?.to_str()?;
        Some(if cfg!(windows) { relative.replace('\\', "/") } else { relative.to_owned() })
    }

    pub(crate) fn ts_symbol_id(&self, definition: u32) -> Option<String> {
        let file = self.definitions.get(definition as usize)?.file_id;
        let (facts, local) = self.ts_definition_facts(file, definition)?;
        let symbol = facts.symbols.get(&local)?;
        let module = self.ts_symbol_module(file)?;
        Some(ts_symbol_public_id(&module, &symbol.digest))
    }

    pub(crate) fn ts_definition_for_symbol(&self, value: &str) -> Option<u32> {
        for (&file, input) in &self.typescript_inputs {
            let ModuleInput::Source(facts) = input else { continue };
            let Some(module) = self.ts_symbol_module(file) else { continue };
            if let Some(entries) = self.file_index.get(&file) {
                for (&local, symbol) in &facts.symbols {
                    if ts_symbol_public_id(&module, &symbol.digest) == value {
                        return entries.get(local).copied();
                    }
                }
            }
        }
        None
    }

    pub(crate) fn ts_symbol_graph_root(&self, definition: u32) -> u32 {
        let file = self.definitions[definition as usize].file_id;
        let Some((facts, local)) = self.ts_definition_facts(file, definition) else { return definition };
        facts.method_declarations.get(&local).copied().flatten()
            .or_else(|| facts.declaration_group_members.get(&local).copied())
            .and_then(|local| self.file_index.get(&file)?.get(local).copied())
            .unwrap_or(definition)
    }

    pub(crate) fn ts_symbol_overload_matches(
        &self, selected: u32, representative: u32, caller: u32, ordinal: usize,
    ) -> Option<bool> {
        let file = self.definitions.get(selected as usize)?.file_id;
        let (facts, local) = self.ts_definition_facts(file, selected)?;
        let Some(signature) = facts.symbols.get(&local)?.overload.as_ref() else {
            return Some(true);
        };
        let shape = self.ts_invocation_shape(caller, ordinal)?;
        if !signature.applies(shape) { return Some(false); }
        let unique = self.ts_overload_group(representative).is_none_or(|group| {
            group.signatures.iter().filter(|candidate| candidate.applies(shape)).count() == 1
        });
        unique.then_some(true)
    }

    pub(crate) fn ts_optional_parameters(&self, file: u32, definition: u32) -> Option<&[usize]> {
        let (facts, local) = self.ts_definition_facts(file, definition)?;
        facts.optional_parameters.get(&local).map(Vec::as_slice)
    }

    pub(crate) fn ts_method_declaration(&self, file: u32, definition: u32) -> Option<Option<u32>> {
        let (facts, local) = self.ts_definition_facts(file, definition)?;
        Some(facts.method_declarations.get(&local)?.and_then(|implementation| {
            self.file_index.get(&file)?.get(implementation).copied()
        }))
    }

    pub(crate) fn ts_is_secondary_signature(&self, file: u32, definition: u32) -> bool {
        self.ts_definition_facts(file, definition).is_some_and(|(facts, local)| {
            matches!(facts.method_declarations.get(&local), Some(Some(_)))
                || facts.declaration_group_members.contains_key(&local)
        })
    }

    pub(crate) fn ts_invocation_shape(&self, caller: u32, ordinal: usize) -> Option<&TsInvocationShape> {
        let file = self.definitions.get(caller as usize)?.file_id;
        let (facts, local) = self.ts_definition_facts(file, caller)?;
        facts.invocation_shapes.get(&local)?.get(ordinal)?.as_ref()
    }

    pub(crate) fn ts_overload_group(&self, definition: u32) -> Option<&TsOverloadGroup> {
        let file = self.definitions.get(definition as usize)?.file_id;
        let (facts, local) = self.ts_definition_facts(file, definition)?;
        facts.overloads.get(&local)
    }

    pub(crate) fn ts_overload_owner(&self, file: u32, definition: u32) -> Option<&super::DefinitionEntry> {
        let owner = self.ts_overload_group(definition)?.owner;
        self.definitions.get(*self.file_index.get(&file)?.get(owner)? as usize)
    }

    pub(crate) fn ts_overload_applies(&self, definition: u32, shape: &TsInvocationShape) -> bool {
        self.ts_overload_group(definition)
            .is_none_or(|group| group.signatures.iter().any(|signature| signature.applies(shape)))
    }

    pub(crate) fn typescript_import_graph(&self) -> &ImportGraph {
        self.typescript_graph.get_or_init(|| Arc::new(ImportGraph::build(self)))
    }

    pub(crate) fn typescript_import_fact(&self, caller: u32, binding: u32) -> Option<&ImportFact> {
        let file = self.definitions.get(caller as usize)?.file_id;
        let ModuleInput::Source(facts) = self.typescript_inputs.get(&file)? else {
            return None;
        };
        facts.imports.get(binding as usize)
    }
}

impl ImportGraph {
    fn build(index: &DefinitionIndex) -> Self {
        let mut graph = Self::default();
        let mut resolver = Resolver {
            index,
            root: crate::path_identity_key(Path::new(&index.root)),
            config_by_directory: HashMap::new(),
            class_values: false,
        };
        for (&file, input) in &index.typescript_inputs {
            let ModuleInput::Source(facts) = input else { continue };
            if facts.imports.is_empty() && !Path::new(&index.files[file as usize])
                .extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("tsx"))
            {
                continue;
            }
            let Some(definitions) = index.file_index.get(&file) else { continue };
            let mut outcomes = HashMap::new();
            for &caller in definitions {
                let Some(calls) = index.method_calls.get(&caller) else { continue };
                for (ordinal, call) in calls.iter().enumerate() {
                    let (outcome, name) = if let Some((binding, member)) = call.call_kind.typescript_import() {
                        let Some(fact) = facts.imports.get(binding as usize) else {
                            tracing::warn!(file, binding, "Missing TypeScript import fact");
                            continue;
                        };
                        let name = match (fact.kind, member) {
                            (ImportKind::Namespace, true) => Some(call.method_name.as_str()),
                            (ImportKind::Namespace, false) | (_, true) => None,
                            (_, false) => Some(fact.name.as_str()),
                        };
                        let outcome = outcomes.entry((binding, name)).or_insert_with(|| {
                            Arc::new(resolver.resolve_import(file, fact, name))
                        });
                        (Arc::clone(outcome), name)
                    } else if let CallSiteKind::TypeScriptJsx { target, .. } = call.call_kind {
                        let target = match target {
                            TsJsxTarget::Local(local) => definitions.get(local as usize)
                                .map(|&definition| index.ts_symbol_graph_root(definition)),
                            _ => None,
                        };
                        let outcome = target.map_or_else(
                            || Failure::new(ResolutionReason::UnresolvedJsx, BTreeSet::new()).resolution(),
                            ImportResolution::Exact,
                        );
                        (Arc::new(outcome), None)
                    } else {
                        continue;
                    };
                    match outcome.as_ref() {
                        ImportResolution::Exact(target) => {
                            graph.by_target.entry(*target).or_default().push((caller, ordinal));
                        }
                        ImportResolution::Partial { .. } => {
                            let written = call.method_name.to_lowercase();
                            if let Some(name) = name.map(str::to_lowercase).filter(|name| *name != written) {
                                graph.partial_by_name.entry(name).or_default().push((caller, ordinal));
                            }
                            graph.partial_by_name.entry(written).or_default().push((caller, ordinal));
                        }
                    }
                    graph.by_site.insert((caller, ordinal), outcome);
                }
            }
        }
        for sites in graph.by_target.values_mut().chain(graph.partial_by_name.values_mut()) {
            sites.sort_unstable_by_key(|&(caller, ordinal)| {
                let def = &index.definitions[caller as usize];
                (&index.files[def.file_id as usize], def.line_start, ordinal, caller)
            });
        }
        resolver.class_values = true;
        graph.build_angular_roots(&mut resolver);
        graph
    }

    fn build_angular_roots(&mut self, resolver: &mut Resolver<'_>) {
        let index = resolver.index;
        for (&file, input) in &index.typescript_inputs {
            match input {
                ModuleInput::Source(facts) => {
                    for (position, root) in facts.angular_roots.iter().enumerate() {
                        let resolution = match &root.target {
                            AngularRootTarget::Local { name } => {
                                let mut classes = index.file_index.get(&file).into_iter().flatten()
                                    .copied().filter(|&id| {
                                        let def = &index.definitions[id as usize];
                                        def.kind == DefinitionKind::Class && def.parent.is_none() && def.name == *name
                                    });
                                match (classes.next(), classes.next()) {
                                    (Some(class), None) => Some(class),
                                    _ => None,
                                }
                            }
                            AngularRootTarget::Import { binding } => facts.imports.get(*binding as usize)
                                .filter(|fact| fact.kind != ImportKind::Namespace)
                                .and_then(|fact| match resolver.resolve_import(file, fact, Some(&fact.name)) {
                                    ImportResolution::Exact(class) => Some(class),
                                    ImportResolution::Partial { .. } => None,
                                }),
                            AngularRootTarget::Lazy { module, name } => {
                                let fact = ImportFact {
                                    module: module.clone(),
                                    local: String::new(),
                                    name: name.clone(),
                                    kind: if name == "default" { ImportKind::Default } else { ImportKind::Named },
                                    type_only: false,
                                };
                                match resolver.resolve_import(file, &fact, Some(name)) {
                                    ImportResolution::Exact(class) => Some(class),
                                    ImportResolution::Partial { .. } => None,
                                }
                            }
                            AngularRootTarget::Dynamic => None,
                        };
                        match resolution {
                            Some(class) => self.angular_roots_by_target.entry(class).or_default().push((file, position)),
                            None => self.angular_root_gaps.push((
                                file,
                                position,
                                root.evidence.unresolved_reason(root.target == AngularRootTarget::Dynamic),
                            )),
                        }
                    }
                }
                ModuleInput::Host(hosts) => {
                    for host in hosts {
                        self.hosts_by_selector.entry(host.selector.clone()).or_default().push((file, host.line));
                    }
                }
                ModuleInput::HostUnavailable => self.unavailable_hosts.push(file),
                ModuleInput::Config(_) => {}
            }
        }
        let files = &index.files;
        self.unavailable_hosts.sort_unstable_by_key(|&file| &files[file as usize]);
        for sites in self.angular_roots_by_target.values_mut() {
            sites.sort_unstable_by_key(|&(file, position)| (&files[file as usize], position));
        }
        for sites in self.hosts_by_selector.values_mut() {
            sites.sort_unstable_by_key(|&(file, line)| (&files[file as usize], line));
        }
        self.angular_root_gaps.sort_unstable_by_key(|&(file, position, _)| (&files[file as usize], position));
    }
}

struct Resolver<'a> {
    index: &'a DefinitionIndex,
    root: PathBuf,
    config_by_directory: HashMap<PathBuf, Option<u32>>,
    /// Exact targets are top-level classes instead of callable values.
    class_values: bool,
}

struct Failure {
    reason: ResolutionReason,
    candidates: BTreeSet<String>,
}

impl Failure {
    fn new(reason: ResolutionReason, candidates: BTreeSet<String>) -> Self {
        Self { reason, candidates }
    }

    fn resolution(self) -> ImportResolution {
        self.receiver_resolution(None)
    }

    fn receiver_resolution(self, receiver: Option<ReceiverEvidence>) -> ImportResolution {
        let total_candidates = self.candidates.len();
        ImportResolution::Partial {
            reason: self.reason,
            candidates: self.candidates.into_iter().take(16).collect(),
            total_candidates,
            receiver,
        }
    }
}

#[derive(Default)]
struct ExportSearch {
    values: BTreeSet<(u32, String)>,
    targets: BTreeSet<u32>,
    type_only: BTreeSet<String>,
    partial: Option<Failure>,
    cycle: bool,
}

impl ExportSearch {
    fn merge(&mut self, other: Self) {
        self.values.extend(other.values);
        self.targets.extend(other.targets);
        self.type_only.extend(other.type_only);
        self.cycle |= other.cycle;
        if let Some(other) = other.partial {
            if let Some(existing) = &mut self.partial {
                existing.candidates.extend(other.candidates);
            } else {
                self.partial = Some(other);
            }
        }
    }
}

impl Resolver<'_> {
    fn resolve_import(&mut self, file: u32, fact: &ImportFact, name: Option<&str>) -> ImportResolution {
        use ResolutionReason::*;
        if fact.type_only {
            return Failure::new(TypeOnly, BTreeSet::new()).resolution();
        }
        let file = match self.module(file, &fact.module) {
            Ok(file) => file,
            Err(error) => return error.resolution(),
        };
        let source = BTreeSet::from([self.relative(Path::new(&self.index.files[file as usize]))]);
        if name.is_none() && fact.kind == ImportKind::Namespace {
            return Failure::new(UnsupportedExport, source).resolution();
        }
        let mut remaining = 2048;
        let result = self.search_export(file, name.unwrap_or(&fact.name), &mut HashSet::new(), &mut remaining);
        let target_paths = || result.values.iter().map(|(file, _)| {
            self.relative(Path::new(&self.index.files[*file as usize]))
        });
        if name.is_none() {
            let mut candidates = if result.values.is_empty() { source } else { target_paths().collect() };
            let mut receiver = ReceiverEvidence {
                incomplete: result.values.is_empty() || result.partial.is_some(),
                ..Default::default()
            };
            for (file, name) in result.values {
                let class = self.index.file_index.get(&file).into_iter().flatten()
                    .copied().find(|&id| {
                        let def = &self.index.definitions[id as usize];
                        def.kind == DefinitionKind::Class && def.parent.is_none() && def.name == name
                    });
                if let Some(class) = class {
                    receiver.classes.insert(class);
                } else {
                    receiver.may_be_instance = true;
                }
            }
            let reason = if let Some(failure) = result.partial {
                candidates.extend(failure.candidates);
                failure.reason
            } else if receiver.incomplete && !result.type_only.is_empty() {
                candidates = result.type_only;
                TypeOnly
            } else {
                UnsupportedExport
            };
            return Failure::new(reason, candidates).receiver_resolution(Some(receiver));
        }
        if result.values.len() > 1 || result.targets.len() > 1 {
            return Failure::new(Ambiguous, target_paths().collect()).resolution();
        }
        if let Some(mut failure) = result.partial {
            failure.candidates.extend(target_paths());
            return failure.resolution();
        }
        if let Some(&target) = result.targets.first() {
            return ImportResolution::Exact(target);
        }
        if !result.values.is_empty() {
            return Failure::new(UnsupportedExport, target_paths().collect()).resolution();
        }
        if !result.type_only.is_empty() {
            return Failure::new(TypeOnly, result.type_only).resolution();
        }
        Failure::new(if result.cycle { Cycle } else { MissingExport }, source).resolution()
    }

    fn search_export(
        &mut self,
        file: u32,
        name: &str,
        active: &mut HashSet<(u32, String)>,
        remaining: &mut usize,
    ) -> ExportSearch {
        let key = (file, name.to_owned());
        if active.contains(&key) {
            return ExportSearch { cycle: true, ..Default::default() };
        }
        if *remaining == 0 || active.len() >= 128 {
            return ExportSearch {
                partial: Some(Failure::new(ResolutionReason::Limit, BTreeSet::new())),
                ..Default::default()
            };
        }
        *remaining -= 1;
        active.insert(key.clone());
        let result = self.search_module_exports(file, name, active, remaining);
        active.remove(&key);
        result
    }

    fn search_module_exports(
        &mut self,
        file: u32,
        name: &str,
        active: &mut HashSet<(u32, String)>,
        remaining: &mut usize,
    ) -> ExportSearch {
        let Some(ModuleInput::Source(facts)) = self.index.typescript_inputs.get(&file) else {
            return ExportSearch::default();
        };
        let mut result = ExportSearch::default();
        let mut explicit = false;
        for export in facts.exports.iter().filter(|export| {
            export.name == name && !matches!(export.target, ExportTarget::Star(_))
        }) {
            explicit = true;
            if export.type_only {
                result.type_only.insert(self.relative(Path::new(&self.index.files[file as usize])));
                continue;
            }
            match &export.target {
                ExportTarget::Local { name: local, line } => {
                    if let Some(import) = facts.imports.iter().find(|import| import.local == *local) {
                        if import.type_only {
                            result.type_only.insert(self.relative(Path::new(&self.index.files[file as usize])));
                        } else if import.kind == ImportKind::Namespace {
                            result.values.insert((file, local.clone()));
                        } else {
                            result.merge(self.search_reexport(file, &import.module, &import.name, active, remaining));
                        }
                    } else {
                        result.values.insert((file, local.clone()));
                        let class_values = self.class_values;
                        if class_values || line.is_some() {
                            let definitions = self.index.file_index.get(&file).into_iter().flatten();
                            result.targets.extend(definitions.filter(|&&definition| {
                                let def = &self.index.definitions[definition as usize];
                                def.name == *local && def.parent.is_none() && if class_values {
                                    def.kind == DefinitionKind::Class
                                } else {
                                    Some(def.line_start) == *line && def.is_typescript_function_value()
                                }
                            }).map(|&definition| self.index.ts_symbol_graph_root(definition)));
                        }
                    }
                }
                ExportTarget::Reexport { module, name } => {
                    result.merge(self.search_reexport(file, module, name, active, remaining));
                }
                ExportTarget::Unsupported => {
                    result.values.insert((file, export.name.clone()));
                }
                ExportTarget::Star(_) => unreachable!(),
            }
        }
        if !explicit && name != "default" {
            for export in &facts.exports {
                if let ExportTarget::Star(module) = &export.target
                    && !export.type_only
                {
                    result.merge(self.search_reexport(file, module, name, active, remaining));
                }
            }
        }
        result
    }

    fn search_reexport(
        &mut self,
        file: u32,
        module: &str,
        name: &str,
        active: &mut HashSet<(u32, String)>,
        remaining: &mut usize,
    ) -> ExportSearch {
        match self.module(file, module) {
            Ok(target) => self.search_export(target, name, active, remaining),
            Err(partial) => ExportSearch { partial: Some(partial), ..Default::default() },
        }
    }

    fn module(&mut self, file: u32, module: &str) -> Result<u32, Failure> {
        use ResolutionReason::*;
        let directory = Path::new(&self.index.files[file as usize]).parent()
            .expect("definition inputs have a parent");
        let mut candidates = BTreeSet::new();
        if module.starts_with("./") || module.starts_with("../") || matches!(module, "." | "..") {
            return self.probe(directory, module, true, &mut candidates)?
                .ok_or_else(|| Failure::new(MissingModule, candidates));
        }
        if module.is_empty() || module.contains([':', '\\']) || Path::new(module).is_absolute() {
            return Err(Failure::new(UnsupportedModule, candidates));
        }
        if let Some(config) = self.nearest_config(directory) {
            let config_path = Path::new(&self.index.files[config as usize]);
            let Some(ModuleInput::Config(options)) = self.index.typescript_inputs.get(&config) else {
                return Err(Failure::new(InvalidConfig, BTreeSet::from([self.relative(config_path)])));
            };
            let options = options.as_ref().map_err(|error| {
                Failure::new(match error {
                    ConfigError::Invalid => InvalidConfig,
                    ConfigError::Unsupported => UnsupportedConfig,
                }, BTreeSet::from([self.relative(config_path)]))
            })?;
            let base = config_path.parent().expect("config inputs have a parent");
            let base = options.base_url.as_ref().map_or_else(|| base.to_owned(), |url| base.join(url));
            let matched = options.paths.get(module).map(|paths| (paths, None)).or_else(|| {
                options.paths.iter().filter_map(|(pattern, targets)| {
                    let (prefix, suffix) = pattern.split_once('*')?;
                    let capture = module.strip_prefix(prefix)?.strip_suffix(suffix)?;
                    Some((prefix.len(), suffix.len(), targets, capture))
                }).max_by_key(|(prefix, suffix, _, _)| (*prefix, *suffix))
                    .map(|(_, _, targets, capture)| (targets, Some(capture)))
            });
            if let Some((targets, capture)) = matched {
                for target in targets {
                    let target = capture.map_or_else(|| target.clone(), |capture| target.replace('*', capture));
                    if let Some(file) = self.probe(&base, &target, false, &mut candidates)? {
                        return Ok(file);
                    }
                }
                return Err(Failure::new(MissingModule, candidates));
            }
            if options.base_url.is_some() {
                return self.probe(&base, module, false, &mut candidates)?
                    .ok_or_else(|| Failure::new(MissingModule, candidates));
            }
        }
        Err(Failure::new(UnsupportedModule, candidates))
    }

    fn nearest_config(&mut self, directory: &Path) -> Option<u32> {
        let key = crate::path_identity_key(directory);
        if let Some(&config) = self.config_by_directory.get(&key) {
            return config;
        }
        let mut unknown = Vec::new();
        let mut config = None;
        for parent in key.ancestors().take_while(|path| path.starts_with(&self.root)) {
            if let Some(&cached) = self.config_by_directory.get(parent) {
                config = cached;
                break;
            }
            unknown.push(parent.to_owned());
            config = ["tsconfig.json", "jsconfig.json"].into_iter().find_map(|name| {
                let file = self.index.path_to_id.get(&crate::path_identity_key(&parent.join(name)))?;
                matches!(self.index.typescript_inputs.get(file), Some(ModuleInput::Config(_))).then_some(*file)
            });
            if config.is_some() { break; }
        }
        self.config_by_directory.extend(unknown.into_iter().map(|directory| (directory, config)));
        config
    }

    fn probe(
        &self, base: &Path, target: &str, relative_specifier: bool, candidates: &mut BTreeSet<String>,
    ) -> Result<Option<u32>, Failure> {
        let out_of_scope = |candidates: &mut BTreeSet<String>| {
            Failure::new(ResolutionReason::OutsideWorkspace, std::mem::take(candidates))
        };
        let directory_only = target.ends_with(['/', '\\']) || relative_specifier
            && matches!(target.rsplit(['/', '\\']).next(), Some("." | ".."));
        let mut normalized = PathBuf::new();
        for component in base.join(target).components() {
            match component {
                Component::ParentDir if !normalized.pop() => return Err(out_of_scope(candidates)),
                Component::ParentDir | Component::CurDir => {}
                other => normalized.push(other),
            }
        }
        let mut paths = Vec::new();
        let ext = normalized.extension().and_then(|ext| ext.to_str());
        match (directory_only, ext) {
            (true, _) => paths.extend(["index.ts", "index.tsx"].map(|name| normalized.join(name))),
            (_, Some("ts" | "tsx")) => paths.push(normalized),
            (_, Some("js" | "jsx")) => {
                paths.push(normalized.with_extension("ts"));
                paths.push(normalized.with_extension("tsx"));
            }
            _ => {
                for ext in ["ts", "tsx"] {
                    let mut suffixed = normalized.as_os_str().to_os_string();
                    suffixed.push(format!(".{ext}"));
                    paths.push(PathBuf::from(suffixed));
                }
                paths.extend(["index.ts", "index.tsx"].map(|name| normalized.join(name)));
            }
        }
        for candidate in paths {
            let key = crate::path_identity_key(&candidate);
            if !key.starts_with(&self.root) {
                return Err(out_of_scope(candidates));
            }
            candidates.insert(self.relative(&candidate));
            if let Some(file) = self.index.path_to_id.get(&key)
                && matches!(self.index.typescript_inputs.get(file), Some(ModuleInput::Source(_)))
            {
                return Ok(Some(*file));
            }
        }
        Ok(None)
    }

    fn relative(&self, path: &Path) -> String {
        let path = crate::path_identity_key(path);
        path.strip_prefix(&self.root).unwrap_or(&path).to_string_lossy().replace('\\', "/")
    }
}
