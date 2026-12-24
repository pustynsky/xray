use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(60);

fn command() -> Command {
    command_for(Path::new(env!("CARGO_BIN_EXE_xray")))
}

#[allow(clippy::disallowed_methods, reason = "Process-level cache tests need the public executable and native creation flags")]
fn command_for(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    command.env("XRAY_CHECK_UPDATES", "0");
    command.env_remove("GIT_OPTIONAL_LOCKS");
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    command
}

struct Fixture {
    _temporary: tempfile::TempDir,
    root: PathBuf,
    content: PathBuf,
    definitions: PathBuf,
    debug: PathBuf,
    owned: Vec<PathBuf>,
}

impl Fixture {
    fn empty(prefix: &str, extensions: &str) -> Self {
        let temporary = tempfile::Builder::new().prefix(prefix)
            .tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = fs::canonicalize(temporary.path()).unwrap();
        let cache_dir = dirs::data_local_dir().unwrap().join("xray");
        fs::create_dir_all(&cache_dir).unwrap();
        let root_text = root.to_string_lossy();
        let prefix = code_xray::extract_semantic_prefix(&root);
        let base_hash = code_xray::stable_hash(&[root_text.as_bytes()]) as u32;
        let content_hash = code_xray::stable_hash(&[root_text.as_bytes(), extensions.as_bytes()]) as u32;
        let definition_hash = code_xray::stable_hash(&[root_text.as_bytes(), extensions.as_bytes(), b"definitions"]) as u32;
        let path = |hash, suffix| cache_dir.join(format!("{prefix}_{hash:08x}.{suffix}"));
        let content = path(content_hash, "word-search");
        let definitions = path(definition_hash, "code-structure");
        let debug = path(base_hash, "debug.log");
        let mut owned = vec![
            content.clone(), definitions.clone(), debug.clone(),
            path(base_hash, "file-list"), path(base_hash, "git-history"),
        ];
        for index in [content.clone(), definitions.clone(), path(base_hash, "file-list")] {
            let mut meta = index.into_os_string();
            meta.push(".meta");
            owned.push(meta.into());
        }
        for file in &owned {
            assert!(!file.exists(), "fixture must not overwrite {}", file.display());
        }
        Self { _temporary: temporary, root, content, definitions, debug, owned }
    }

    /// Owns a definition cache whose extension key differs from the content key.
    #[cfg(feature = "lang-typescript")]
    fn own_definitions(&mut self, extensions: &str) {
        let cache_dir = self.content.parent().unwrap().to_path_buf();
        let hash = code_xray::stable_hash(&[self.root.to_string_lossy().as_bytes(), extensions.as_bytes(), b"definitions"]) as u32;
        let prefix = code_xray::extract_semantic_prefix(&self.root);
        self.definitions = cache_dir.join(format!("{prefix}_{hash:08x}.code-structure"));
        let mut meta = self.definitions.clone().into_os_string();
        meta.push(".meta");
        for file in [self.definitions.clone(), meta.into()] {
            assert!(!file.exists(), "fixture must not overwrite {}", file.display());
            self.owned.push(file);
        }
    }

    fn new() -> Self {
        let fixture = Self::empty("cache467-smoke-", "rs");
        fs::write(fixture.root.join("alpha.rs"), "pub fn cache467alpha() {}\n").unwrap();
        fs::write(fixture.root.join("beta.rs"), "pub fn cache467beta() {}\n").unwrap();
        for subcommand in ["content-index", "def-index"] {
            let output = command().arg(subcommand).arg("--dir").arg(&fixture.root).args(["--ext", "rs"])
                .output().unwrap();
            assert!(output.status.success(), "{subcommand}: {}", String::from_utf8_lossy(&output.stderr));
        }
        for file in [&fixture.content, &fixture.definitions] {
            assert_eq!(&fs::read(file).unwrap()[..4], b"XRYS");
        }
        fixture
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for path in &self.owned {
            if path.exists() {
                fs::remove_file(path).expect("remove owned cache smoke artifact");
            }
        }
    }
}

struct Server {
    child: Child,
    input: Option<ChildStdin>,
    replies: Receiver<Result<Value, String>>,
    next_id: u64,
}

impl Server {
    fn start(root: &Path, watch: bool) -> Self {
        Self::start_with(root, watch, "rs", command())
    }

    fn start_with(root: &Path, watch: bool, extensions: &str, mut server_command: Command) -> Self {
        let stderr = fs::File::create(root.join("stderr.log")).unwrap();
        server_command.args(["serve", "--standalone", "--dir"]).arg(root)
            .args(["--ext", extensions, "--definitions", "--debug-log"])
            .env("XRAY_GUIDANCE_PREFIX", "0").current_dir(root)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(stderr);
        if watch {
            server_command.args(["--watch", "--no-periodic-rescan"]);
        }
        let mut child = server_command.spawn().unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (sender, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let reply = line.map_err(|error| error.to_string())
                    .and_then(|line| serde_json::from_str(&line).map_err(|error| error.to_string()));
                if sender.send(reply).is_err() { break; }
            }
        });
        let mut server = Self { child, input: Some(input), replies, next_id: 1 };
        server.request("initialize", json!({"protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": {"name": "cache-snapshot-smoke", "version": "1"}}));
        writeln!(server.input.as_mut().unwrap(), "{}", json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).unwrap();
        server
    }
}

#[cfg(feature = "lang-typescript")]
mod typescript {
    use super::*;

    fn put(fixture: &Fixture, relative: &str, source: &str) {
        let path = fixture.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }

    fn callers(server: &mut Server, direction: &str, method: &str) -> Value {
        server.call("xray_callers", json!({"method": [method], "direction": direction, "depth": 1}))
    }

    fn assert_edge(output: &Value, method: &str, file: &str) {
        let tree = output["callTree"].as_array().unwrap_or_else(|| panic!("{output}"));
        assert_eq!(tree.len(), 1, "{output}");
        assert_eq!(tree[0]["method"], method, "{output}");
        assert_eq!(tree[0]["file"], file, "{output}");
    }

    fn assert_import_failure(output: &Value, reason: &str, candidates: &[&str]) {
        assert_eq!(output["callTree"], json!([]), "{output}");
        assert_eq!(output["resultStatus"]["status"], "partial", "{output}");
        assert_eq!(output["resultStatus"]["safeForExactSemantics"], false, "{output}");
        assert_eq!(output["resultStatus"]["safeForExhaustiveClaims"], false, "{output}");
        let diagnostic = &output["typescriptModuleDiagnostics"]["items"][0];
        assert_eq!(diagnostic["resolution"]["reason"], reason, "{output}");
        assert_eq!(diagnostic["resolution"]["candidates"], json!(candidates), "{output}");
    }

    fn jsx_test_id(server: &mut Server, name: &str, file: &str) -> String {
        let result = server.call("xray_definitions", json!({
            "name": [name], "file": [file], "exactNameOnly": true,
        }));
        let definitions = result["definitions"].as_array().unwrap_or_else(|| panic!("{result}"));
        assert_eq!(definitions.len(), 1, "{result}");
        definitions[0]["symbolId"].as_str()
            .unwrap_or_else(|| panic!("missing exact TS root: {result}")).to_string()
    }

    fn exact_ts_callers(server: &mut Server, id: &str, direction: &str) -> Value {
        server.call("xray_callers", json!({
            "targets": [{"symbolId": id}], "direction": direction, "depth": 1,
        }))
    }

    #[test]
    fn typescript_modules_resolve_the_public_callers_matrix() {
        let fixture = Fixture::empty("ts403-matrix-", "ts,tsx");
        for (file, source) in [
            ("a.ts", "export function create() {}\nexport function unique() {}\nexport default function actual() {}\n"),
            ("b.ts", "export function create() {}\nexport function make() {}\n"),
            ("ui.tsx", "export function screen() {}\n"),
            ("directory/index.ts", "export function fromIndex() {}\n"),
            ("pick.ts", "export function preferred() {}\n"),
            ("pick/index.ts", "export function preferred() {}\n"),
            ("barrel.ts", "export { create as fromA, unique } from './a';\n"),
            ("bridge.ts", "export * from './barrel';\nexport { unique } from './a';\n"),
            ("diamond.ts", "export * from './barrel';\nexport * from './bridge';\n"),
            ("conflict.ts", "export * from './a';\nexport * from './b';\n"),
            ("cycle-a.ts", "export * from './cycle-b';\n"),
            ("cycle-b.ts", "export * from './cycle-a';\nexport * from './barrel';\n"),
            ("pure-a.ts", "export * from './pure-b';\n"),
            ("pure-b.ts", "export * from './pure-a';\n"),
            ("type-barrel.ts", "export type { create } from './a';\n"),
            ("star-default.ts", "export * from './a';\n"),
            ("arrow.ts", "const fn = () => {};\nexport { fn as exposed };\n"),
            ("anonymous.ts", "export default () => {};\n"),
            ("tsconfig.json", "{ // configuration is data\n\"compilerOptions\":{\"baseUrl\":\".\", \"paths\":{\"@lib/*\":[\"absent/*\",\"*\"], \"@lib/alias\":[\"b\"]},},}\n"),
            ("nested/jsconfig.json", "{\"compilerOptions\":{\"baseUrl\":\".\",\"paths\":{\"@lib/*\":[\"*\"]}}}\n"),
            ("nested/a.ts", "export function create() {}\n"),
            ("nested/caller.ts", "import { create } from '@lib/a';\nexport function nearestCase() { create(); }\n"),
            ("invalid/tsconfig.json", "{\"compilerOptions\":{\"paths\":[]}}\n"),
            ("invalid/caller.ts", "import { create } from '@lib/a';\nexport function invalidCase() { create(); }\n"),
            ("consumer.ts", concat!(
                "import { create as make, unique as differently } from './a';\n",
                "import chosen from './a';\nimport * as ns from './a';\n",
                "import { screen } from './ui.js';\nimport { fromIndex } from './directory';\n",
                "import { preferred } from './pick';\nimport { fromA } from './barrel';\n",
                "import { unique as viaDiamond } from './diamond';\n",
                "import { create as mapped } from '@lib/a';\n",
                "import { create as exactMapped } from '@lib/alias';\n",
                "import { create as baseOnly } from 'a';\n",
                "import type { create as wholeType } from './a';\n",
                "import { type create as inlineType } from './a';\n",
                "import { create as reexportedType } from './type-barrel';\n",
                "import { create as conflicted } from './conflict';\n",
                "import { fromA as cyclic } from './cycle-a';\n",
                "import { create as noExit } from './pure-a';\n",
                "import { create as unknown } from 'runtime:external';\n",
                "import defaultFromStar from './star-default';\n",
                "import { exposed } from './arrow';\nimport anon from './anonymous';\n",
                "export function aliasCase() { make(); }\nexport function upCase() { differently(); }\n",
                "export function defaultCase() { chosen(); }\nexport function namespaceCase() { ns.create(); }\n",
                "export function extensionCase() { screen(); }\nexport function indexCase() { fromIndex(); }\n",
                "export function fileBeforeIndexCase() { preferred(); }\nexport function barrelCase() { fromA(); }\n",
                "export function diamondCase() { viaDiamond(); }\nexport function mappedCase() { mapped(); }\n",
                "export function exactMappingCase() { exactMapped(); }\nexport function baseCase() { baseOnly(); }\n",
                "export function wholeTypeCase() { wholeType(); }\nexport function inlineTypeCase() { inlineType(); }\n",
                "export function typeBarrelCase() { reexportedType(); }\n",
                "export function conflictCase() { conflicted(); }\nexport function cycleExitCase() { cyclic(); }\n",
                "export function cycleCase() { noExit(); }\nexport function unsupportedCase() { unknown(); }\n",
                "export function defaultStarCase() { defaultFromStar(); }\nexport function arrowCase() { exposed(); }\n",
                "export function anonymousCase() { anon(); }\n",
                "export function shadowCase() { const make = () => {}; make(); }\n",
            )),
        ] {
            put(&fixture, file, source);
        }
        let mut server = Server::start_with(&fixture.root, false, "ts,tsx", command());
        server.wait_ready();
        for (method, target, file) in [
            ("aliasCase", "create", "a.ts"),
            ("defaultCase", "actual", "a.ts"),
            ("namespaceCase", "create", "a.ts"),
            ("extensionCase", "screen", "ui.tsx"),
            ("indexCase", "fromIndex", "directory/index.ts"),
            ("fileBeforeIndexCase", "preferred", "pick.ts"),
            ("barrelCase", "create", "a.ts"),
            ("diamondCase", "unique", "a.ts"),
            ("mappedCase", "create", "a.ts"),
            ("exactMappingCase", "create", "b.ts"),
            ("nearestCase", "create", "nested/a.ts"),
            ("baseCase", "create", "a.ts"),
            ("cycleExitCase", "create", "a.ts"),
            ("arrowCase", "fn", "arrow.ts"),
            ("anonymousCase", "default", "anonymous.ts"),
            ("shadowCase", "make", "consumer.ts"),
        ] {
            let output = callers(&mut server, "down", method);
            assert_edge(&output, target, file);
            assert!(output.get("typescriptModuleDiagnostics").is_none(), "{output}");
        }
        let output = callers(&mut server, "up", "unique");
        let mut names: Vec<_> = output["callTree"].as_array().unwrap().iter()
            .map(|node| node["method"].as_str().unwrap()).collect();
        names.sort_unstable();
        assert_eq!(names, ["diamondCase", "upCase"], "{output}");
        for (method, reason, candidates) in [
            ("wholeTypeCase", "typescript_type_only_binding", &[][..]),
            ("inlineTypeCase", "typescript_type_only_binding", &[][..]),
            ("typeBarrelCase", "typescript_type_only_binding", &["type-barrel.ts"][..]),
            ("conflictCase", "typescript_export_ambiguous", &["a.ts", "b.ts"][..]),
            ("cycleCase", "typescript_reexport_cycle", &["pure-a.ts"][..]),
            ("unsupportedCase", "typescript_module_unsupported", &[][..]),
            ("defaultStarCase", "typescript_export_not_found", &["star-default.ts"][..]),
            ("invalidCase", "typescript_config_invalid", &["invalid/tsconfig.json"][..]),
        ] {
            let output = callers(&mut server, "down", method);
            assert_import_failure(&output, reason, candidates);
        }
        let batch = server.call("xray_callers", json!({
            "method": ["aliasCase", "conflictCase"], "direction": "down", "depth": 1,
        }));
        assert_eq!(batch["resultStatus"]["status"], "partial", "{batch}");
        let results = batch["results"].as_array().unwrap();
        assert_eq!(results.len(), 2, "{batch}");
        let ambiguous = results.iter().find(|row| row["method"] == "conflictCase").unwrap();
        assert_eq!(ambiguous["typescriptModuleDiagnostics"]["items"][0]["resolution"]["status"], "ambiguous");
    }

    #[test]
    fn typescript_modules_respect_directory_intent_and_mapping_precedence() {
        let fixture = Fixture::empty("ts403-precedence-", "ts");
        for (file, source) in [
            ("project.ts", "export function fromSibling() {}\nexport { fromSibling as fromFolder };\n"),
            ("project/index.ts", "export function fromFolder() {}\n"),
            ("project/dot.ts", "import { fromFolder } from '.';\nexport function dot() { fromFolder(); }\n"),
            ("project/sub/parent.ts", "import { fromFolder } from '..';\nexport function parent() { fromFolder(); }\n"),
            ("tsconfig.json", r#"{"compilerOptions":{"baseUrl":".","paths":{"mapped":["./missing"],"blocked":["../shared","./mapped"],"mappedDot":["./project/."]}}}"#),
            ("mapped.ts", "export function decoy() {}\n"),
            ("consumer.ts", concat!(
                "import { fromFolder } from './project/';\n",
                "import { decoy as mapped } from 'mapped';\nimport { decoy as blocked } from 'blocked';\n",
                "import { fromFolder as mappedDot } from 'mappedDot';\n",
                "export function slash() { fromFolder(); }\n",
                "export function exhausted() { mapped(); }\nexport function external() { blocked(); }\n",
                "export function configuredDot() { mappedDot(); }\n",
            )),
        ] {
            put(&fixture, file, source);
        }
        let mut server = Server::start_with(&fixture.root, false, "ts", command());
        server.wait_ready();
        let down = ["dot", "parent", "slash"].map(|name| callers(&mut server, "down", name));
        let exhausted = callers(&mut server, "down", "exhausted");
        let external = callers(&mut server, "down", "external");
        assert!(down.iter().all(|result| result["callTree"][0]["file"] == "project/index.ts")
            && exhausted["callTree"] == json!([]) && external["callTree"] == json!([]),
            "directory results: {down:?}\nexhausted mapping: {exhausted}\nout-of-scope mapping: {external}");
        for output in down {
            assert_edge(&output, "fromFolder", "project/index.ts");
        }
        let up = callers(&mut server, "up", "fromFolder");
        let mut callers_found: Vec<_> = up["callTree"].as_array().unwrap().iter()
            .map(|node| node["method"].as_str().unwrap()).collect();
        callers_found.sort_unstable();
        assert_eq!(callers_found, ["dot", "parent", "slash"], "{up}");
        assert_import_failure(&exhausted, "typescript_module_not_found",
            &["missing.ts", "missing.tsx", "missing/index.ts", "missing/index.tsx"]);
        assert_import_failure(&external, "typescript_module_outside_workspace", &[]);
        assert_edge(&callers(&mut server, "down", "configuredDot"), "fromSibling", "project.ts");
    }

    #[test]
    fn typescript_modules_report_uncertain_static_callers_to_the_imported_class() {
        let fixture = Fixture::empty("ts403-static-", "ts");
        put(&fixture, "service.ts", concat!(
            "export default class Service { static create() {} }\n",
            "export { Service };\n",
        ));
        put(&fixture, "barrel.ts", concat!(
            "export { Service as Public } from './service';\n",
            "export type { Service as TypeOnly } from './service';\n",
        ));
        put(&fixture, "callers.ts", concat!(
            "import DefaultService, { Service, Service as Renamed } from './service';\n",
            "import { Public, TypeOnly } from './barrel';\n",
            "export function run() { Service.create(); Renamed.create(); DefaultService.create(); Public.create(); TypeOnly.create(); }\n",
        ));
        let mut server = Server::start_with(&fixture.root, false, "ts", command());
        server.wait_ready();
        let output = server.call("xray_callers", json!({
            "method": ["create"], "class": "Service", "direction": "up", "depth": 1,
        }));
        assert_eq!(output["resultStatus"]["status"], "partial", "{output}");
        assert_eq!(output["resultStatus"]["safeForExhaustiveClaims"], false, "{output}");
        assert_eq!(output["typescriptModuleDiagnostics"]["total"], 4, "{output}");
        let diagnostics = output["typescriptModuleDiagnostics"]["items"].as_array().unwrap();
        assert!(diagnostics.iter().all(|site| site["file"] == "callers.ts"
            && site["resolution"]["reason"] == "typescript_export_unsupported"), "{output}");
    }

    #[test]
    fn typescript_jsx_exact_roots_resolve_static_component_usage() {
        let fixture = Fixture::empty("ts407-jsx-", "ts,tsx");
        put(&fixture, "a.tsx", concat!(
            "export function Card() { return <span/>; }\n",
            "export function Named() { return <b/>; }\n",
            "export default function Actual() { return <i/>; }\n",
        ));
        put(&fixture, "b.tsx", "export function Card() { return <span/>; }\n");
        let paired = "export function Parent() { Alias(); return <><Alias></Alias><Alias/></>; }";
        put(&fixture, "parent.tsx", &[concat!(
            "import DefaultCard, { Card as Alias, Named } from './a';\n",
            "import * as UI from './a';\n",
            "import type { Card as TypeOnly } from './b';\n",
            "const Lazy = lazy(() => import('./a'));\n",
            "const Local = () => <strong/>;\n",
            "export function Variants() { return <><Named/><DefaultCard/><UI.Card/><Local/></>; }\n",
            "export function Runtime(Alias: any, Items: any) { return <><Alias/><Lazy/><Items.Card/><TypeOnly/><Named/></>; }\n",
        ), paired, "\n"].concat());
        let mut server = Server::start_with(&fixture.root, false, "ts,tsx", command());
        server.wait_ready();
        let card = jsx_test_id(&mut server, "Card", "a.tsx");
        let parent = jsx_test_id(&mut server, "Parent", "parent.tsx");
        let up = exact_ts_callers(&mut server, &card, "up");
        let nodes = up["callTree"].as_array().unwrap();
        assert_eq!(nodes.len(), 2, "{up}");
        let parent_node = nodes.iter().find(|node| node["symbolId"] == parent)
            .unwrap_or_else(|| panic!("{up}"));
        let sites = paired.match_indices("<Alias").map(|(column, _)| json!({
            "kind": "typescriptJsx", "file": "parent.tsx", "line": 8, "column": column + 1,
        })).collect::<Vec<_>>();
        assert_eq!(parent_node["jsxCallSites"], json!(sites));
        let down = exact_ts_callers(&mut server, &parent, "down");
        assert_edge(&down, "Card", "a.tsx");
        assert_eq!(down["callTree"][0]["symbolId"], card, "{down}");
        assert_eq!(down["callTree"][0]["jsxCallSites"], json!(sites), "{down}");
        let other = jsx_test_id(&mut server, "Card", "b.tsx");
        let other = exact_ts_callers(&mut server, &other, "up");
        assert_eq!(other["callTree"], json!([]), "{other}");

        let variants = jsx_test_id(&mut server, "Variants", "parent.tsx");
        let result = exact_ts_callers(&mut server, &variants, "down");
        let nodes = result["callTree"].as_array().unwrap();
        assert_eq!(nodes.len(), 4, "{result}");
        for (name, file) in [("Named", "a.tsx"), ("Actual", "a.tsx"), ("Card", "a.tsx"), ("Local", "parent.tsx")] {
            let id = jsx_test_id(&mut server, name, file);
            assert!(nodes.iter().any(|node| node["symbolId"] == id && node["method"] == name
                && node["jsxCallSites"].as_array().is_some_and(|sites| sites.len() == 1)), "{result}");
            let ancestors = exact_ts_callers(&mut server, &id, "up");
            assert!(ancestors["callTree"].as_array().unwrap().iter()
                .any(|node| node["symbolId"] == variants), "{ancestors}");
        }
        assert!(result["summary"].get("unresolvedCallReasons").is_none(), "{result}");
        let runtime = jsx_test_id(&mut server, "Runtime", "parent.tsx");
        let result = exact_ts_callers(&mut server, &runtime, "down");
        assert_edge(&result, "Named", "a.tsx");
        assert_eq!(result["resultStatus"]["safeForExhaustiveClaims"], false, "{result}");
        assert_eq!(result["summary"]["unresolvedCallReasons"]["typescript_unresolved_jsx_binding"], 3, "{result}");
        assert_eq!(result["summary"]["unresolvedCallReasons"]["typescript_type_only_binding"], 1, "{result}");
        assert_eq!(result["typescriptModuleDiagnostics"]["items"][0]["kind"], "typescriptJsx", "{result}");
        let intrinsic = exact_ts_callers(&mut server, &card, "down");
        assert_eq!(intrinsic["callTree"], json!([]), "{intrinsic}");
        assert!(intrinsic["summary"].get("unresolvedCallReasons").is_none(), "{intrinsic}");
    }

    #[test]
    fn typescript_jsx_reloads_exported_callable_variables() {
        let fixture = Fixture::empty("ts407-exported-callables-", "ts,tsx");
        put(&fixture, "page.tsx", concat!(
            "export const Card = () => <span/>;\n",
            "export const Header = function Heading() { return <h1/>; };\n",
            "export const Page = () => <><Card/><Header/></>;\n",
        ));
        let mut server = Server::start_with(&fixture.root, false, "ts,tsx", command());
        server.wait_ready();
        let page = jsx_test_id(&mut server, "Page", "page.tsx");
        let mut before = Vec::new();
        for component in ["Card", "Header"] {
            let id = jsx_test_id(&mut server, component, "page.tsx");
            let up = exact_ts_callers(&mut server, &id, "up");
            assert_edge(&up, "Page", "page.tsx");
            before.push((id, up["callTree"].clone()));
        }
        let down = exact_ts_callers(&mut server, &page, "down");
        let nodes = down["callTree"].as_array().unwrap();
        assert_eq!(nodes.len(), 2, "{down}");
        for (node, ((id, _), name)) in nodes.iter().zip(before.iter().zip(["Card", "Header"])) {
            assert_eq!(node["method"], name, "{down}");
            assert_eq!(node["symbolId"], *id, "{down}");
            assert_eq!(node["jsxCallSites"][0]["kind"], "typescriptJsx", "{down}");
        }
        server.shutdown();
        fs::write(&fixture.debug, "").unwrap();

        let mut server = Server::start_with(&fixture.root, false, "ts,tsx", command());
        server.wait_ready();
        assert_jsx_definition_cache_hit(&fixture);
        assert_eq!(exact_ts_callers(&mut server, &page, "down")["callTree"], down["callTree"]);
        for (id, up) in before {
            assert_eq!(exact_ts_callers(&mut server, &id, "up")["callTree"], up);
        }
    }

    fn assert_jsx_definition_cache_hit(fixture: &Fixture) {
        let log = fs::read_to_string(&fixture.debug).unwrap();
        assert!(log.lines().any(|line| line.contains("| indexLoad |")
            && line.contains("indexLabel=definition-index")), "{log}");
        assert!(!log.contains("| definitionsBuildQueued |"), "{log}");
    }

    #[test]
    fn typescript_jsx_does_not_resolve_a_function_expression_name_to_an_outer_binding() {
        let fixture = Fixture::empty("ts407-function-name-", "ts,tsx");
        put(&fixture, "card.tsx", "export function Card() { return <span/>; }\n");
        put(&fixture, "page.tsx", concat!(
            "import { Card } from './card';\n",
            "export const Inner = function Card() { return <Card/>; };\n",
            "export function WithGenerator() { const g = function* Card() { yield <Card/>; }; }\n",
            "export const Outer = () => <Card/>;\n",
        ));
        let mut server = Server::start_with(&fixture.root, false, "ts,tsx", command());
        server.wait_ready();
        for name in ["Inner", "WithGenerator"] {
            let id = jsx_test_id(&mut server, name, "page.tsx");
            let down = exact_ts_callers(&mut server, &id, "down");
            assert_eq!(down["callTree"], json!([]), "{down}");
            assert_eq!(down["summary"]["unresolvedCallReasons"]["typescript_unresolved_jsx_binding"], 1, "{down}");
        }
        let card = jsx_test_id(&mut server, "Card", "card.tsx");
        let up = exact_ts_callers(&mut server, &card, "up");
        assert_edge(&up, "Outer", "page.tsx");
    }

    #[test]
    fn typescript_jsx_reloads_and_tracks_import_updates_renames_and_deletes() {
        let fixture = Fixture::empty("ts407-lifecycle-", "ts,tsx");
        let component = "export function Card() { return <span/>; }\n";
        let parent = |module| format!("import {{ Card as Alias }} from './{module}';\nexport function Render() {{ return <Alias/>; }}\n");
        put(&fixture, "a.tsx", component);
        put(&fixture, "b.tsx", component);
        put(&fixture, "render.tsx", &parent("a"));
        fs::write(&fixture.definitions, bincode::serialize(&(
            code_xray::clean_path(&fixture.root.to_string_lossy()), 24u32,
        )).unwrap()).unwrap();

        let mut server = Server::start_with(&fixture.root, false, "ts,tsx", command());
        server.wait_ready();
        let id = jsx_test_id(&mut server, "Render", "render.tsx");
        let a = jsx_test_id(&mut server, "Card", "a.tsx");
        let b = jsx_test_id(&mut server, "Card", "b.tsx");
        let original = exact_ts_callers(&mut server, &id, "down");
        assert_edge(&original, "Card", "a.tsx");
        let original_up = exact_ts_callers(&mut server, &a, "up");
        assert_edge(&original_up, "Render", "render.tsx");
        server.shutdown();
        let cache = fs::read(&fixture.definitions).unwrap();
        assert_eq!(&cache[..4], b"XRYS");
        fs::write(&fixture.debug, "").unwrap();

        let mut server = Server::start_with(&fixture.root, true, "ts,tsx", command());
        server.wait_ready();
        assert_eq!(exact_ts_callers(&mut server, &id, "down")["callTree"], original["callTree"]);
        assert_eq!(exact_ts_callers(&mut server, &a, "up")["callTree"], original_up["callTree"]);
        assert_jsx_definition_cache_hit(&fixture);

        put(&fixture, "render.tsx", &parent("b"));
        check_until(&mut server, "Render", |out| out["callTree"][0]["symbolId"] == b);
        assert_eq!(exact_ts_callers(&mut server, &a, "up")["callTree"], json!([]));
        assert_edge(&exact_ts_callers(&mut server, &b, "up"), "Render", "render.tsx");
        let missing = |out: &Value| out["typescriptModuleDiagnostics"]["items"][0]["resolution"]["reason"]
            == "typescript_module_not_found" && out["callTree"] == json!([]);
        fs::rename(fixture.root.join("b.tsx"), fixture.root.join("Moved.tsx")).unwrap();
        check_until(&mut server, "Render", missing);
        put(&fixture, "render.tsx", &parent("Moved"));
        let moved = check_until(&mut server, "Render", |out| out["callTree"][0]["file"] == "Moved.tsx");
        assert_ne!(moved["callTree"][0]["symbolId"], b, "{moved}");
        let moved_id = jsx_test_id(&mut server, "Card", "Moved.tsx");
        assert_edge(&exact_ts_callers(&mut server, &moved_id, "up"), "Render", "render.tsx");
        let stale = |server: &mut Server, id: &str| {
            let result = server.request("tools/call", json!({
                "name": "xray_callers", "arguments": {"targets": [{"symbolId": id}], "direction": "up"},
            }));
            assert_eq!(result["isError"], true, "{result}");
            let payload: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(payload["code"], "stale_symbol_id", "{payload}");
        };
        stale(&mut server, &b);
        fs::rename(fixture.root.join("Moved.tsx"), fixture.root.join("moved.tsx")).unwrap();
        put(&fixture, "render.tsx", &parent("moved"));
        let case_renamed = check_until(&mut server, "Render", |out| out["callTree"][0]["file"] == "moved.tsx");
        let current = jsx_test_id(&mut server, "Card", "moved.tsx");
        assert_ne!(moved_id, current, "{case_renamed}");
        stale(&mut server, &moved_id);
        assert_edge(&exact_ts_callers(&mut server, &current, "up"), "Render", "render.tsx");
        {
            let clean = Fixture::empty("ts407-clean-rename-", "ts,tsx");
            put(&clean, "moved.tsx", component);
            put(&clean, "render.tsx", &parent("moved"));
            let mut rebuilt = Server::start_with(&clean.root, false, "ts,tsx", command());
            rebuilt.wait_ready();
            assert_eq!(jsx_test_id(&mut rebuilt, "Card", "moved.tsx"), current);
            assert_eq!(exact_ts_callers(&mut rebuilt, &id, "down")["callTree"], case_renamed["callTree"]);
            rebuilt.shutdown();
        }
        server.shutdown();
        fs::write(&fixture.debug, "").unwrap();
        let mut server = Server::start_with(&fixture.root, true, "ts,tsx", command());
        server.wait_ready();
        assert_jsx_definition_cache_hit(&fixture);
        assert_eq!(jsx_test_id(&mut server, "Card", "moved.tsx"), current);
        assert_eq!(exact_ts_callers(&mut server, &id, "down")["callTree"], case_renamed["callTree"]);
        assert_edge(&exact_ts_callers(&mut server, &current, "up"), "Render", "render.tsx");

        fs::remove_file(fixture.root.join("moved.tsx")).unwrap();
        let removed = check_until(&mut server, "Render", missing);
        assert_eq!(exact_ts_callers(&mut server, &a, "up")["callTree"], json!([]));
        stale(&mut server, &current);
        server.shutdown();
        fs::remove_file(&fixture.definitions).unwrap();
        let mut fresh = Server::start_with(&fixture.root, false, "ts,tsx", command());
        fresh.wait_ready();
        let rebuilt = exact_ts_callers(&mut fresh, &id, "down");
        assert_eq!(rebuilt["callTree"], removed["callTree"]);
        assert_eq!(rebuilt["typescriptModuleDiagnostics"], removed["typescriptModuleDiagnostics"]);
        assert_eq!(rebuilt["summary"]["unresolvedCallReasons"], removed["summary"]["unresolvedCallReasons"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn typescript_jsx_preserves_case_distinct_module_identities() {
        let fixture = Fixture::empty("ts407-case-", "ts,tsx");
        for (file, parent) in [("Card", "Upper"), ("card", "Lower")] {
            put(&fixture, &format!("{file}.tsx"), "export function Card() { return <i/>; }\n");
            put(&fixture, &format!("{parent}.tsx"), &format!(
                "import {{ Card }} from './{file}';\nexport function {parent}() {{ return <Card/>; }}\n"));
        }
        let mut server = Server::start_with(&fixture.root, false, "ts,tsx", command());
        server.wait_ready();
        let result = server.call("xray_definitions", json!({"name": ["Card"], "exactNameOnly": true}));
        let definitions = result["definitions"].as_array().unwrap();
        assert_eq!(definitions.len(), 2, "{result}");
        let id = |file: &str| definitions.iter().find(|def| def["file"].as_str()
            .is_some_and(|path| path.rsplit('/').next() == Some(file))).unwrap()["symbolId"].as_str().unwrap();
        assert_ne!(id("Card.tsx"), id("card.tsx"));
        for (file, parent) in [("Card.tsx", "Upper"), ("card.tsx", "Lower")] {
            assert_edge(&exact_ts_callers(&mut server, id(file), "up"), parent, &format!("{parent}.tsx"));
        }
    }

    #[test]
    fn typescript_symbol_ids_select_module_and_overload_after_reload() {
        let fixture = Fixture::empty("ts404-symbols-", "ts,tsx");
        put(&fixture, "a.ts", concat!(
            "function leafA() {}\n",
            "export class Target {\n",
            "  run(x: string): void;\n",
            "  run(x: number): void;\n",
            "  run(x: unknown) { leafA(); }\n",
            "}\n",
            "export function textCall(t: Target) { t.run('ok'); }\n",
            "export function numberCall(t: Target) { t.run(1); }\n",
            "export function unknownCall(t: Target, x: any) { t.run(x); }\n",
            "export function mixedCall(t: Target, x: any) { t.run('ok'); t.run(x); }\n",
        ));
        put(&fixture, "b.ts", concat!(
            "export class Target { run(x: unknown) {} }\n",
            "export function otherCall(t: Target) { t.run(1); }\n",
        ));
        put(&fixture, "api.d.ts", concat!(
            "export declare class Api {\n",
            "  run(x: string): void;\n",
            "  run(x: number): void;\n",
            "}\n",
        ));
        let definitions = |server: &mut Server| {
            server.call("xray_definitions", json!({"name": ["run"], "exactNameOnly": true}))
        };
        let id_at = |output: &Value, file: &str, line: u64| {
            let prefix = format!("{line}-");
            let entry = output["definitions"].as_array().unwrap().iter()
                .find(|entry| entry["file"].as_str().is_some_and(|path| path.ends_with(file))
                    && entry["lines"].as_str().is_some_and(|lines| lines.starts_with(&prefix)))
                .unwrap_or_else(|| panic!("missing {file}:{line}: {output}"));
            let id = entry["symbolId"].as_str().unwrap_or_else(|| panic!("missing ID: {entry}"));
            let hash = id.strip_prefix("ts:v1:").unwrap_or_else(|| panic!("{entry}"));
            assert_eq!(hash.len(), 64, "{entry}");
            assert!(hash.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
            id.to_owned()
        };
        let mut server = Server::start_with(&fixture.root, false, "ts,tsx", command());
        server.wait_ready();
        let initial = definitions(&mut server);
        let text = id_at(&initial, "a.ts", 3);
        let number = id_at(&initial, "a.ts", 4);
        let implementation = id_at(&initial, "a.ts", 5);
        let other = id_at(&initial, "b.ts", 1);
        let declared = id_at(&initial, "api.d.ts", 3);
        assert_eq!([&text, &number, &implementation, &other, &declared].into_iter()
            .collect::<std::collections::BTreeSet<_>>().len(), 5);
        let located = server.call("xray_definitions", json!({"file": ["a.ts"], "containsLine": 3}));
        assert_eq!(located["containingDefinitions"][0]["symbolId"], text, "{located}");
        let ambiguous = server.call("xray_callers", json!({"method": ["run"], "class": "Target"}));
        let candidates = ambiguous["rootResolution"]["candidates"].as_array().unwrap();
        let other_candidate = &candidates.iter().find(|candidate| candidate["file"] == "b.ts")
            .unwrap_or_else(|| panic!("{ambiguous}"))["symbolId"];
        assert_eq!(*other_candidate, other);

        let exact = |server: &mut Server, id: &str, direction| {
            let result = server.call("xray_callers", json!({
                "targets": [{"symbolId": id}], "direction": direction, "depth": 1, "includeBody": true,
            }));
            assert_eq!(result["rootResolution"]["status"], "exact", "{result}");
            assert_eq!(result["rootResolution"]["symbolId"], id, "{result}");
            result
        };
        let up = exact(&mut server, &text, "up");
        assert_eq!(up["summary"]["unresolvedCallReasons"]["typescript_unverified_overload"], 2, "{up}");
        let callers = |output: &Value| {
            output["callTree"].as_array().unwrap().iter()
                .map(|node| node["method"].as_str().unwrap().to_owned())
                .collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(callers(&up), ["textCall".to_string(), "mixedCall".to_string()].into(), "{up}");
        assert_eq!(up["resultStatus"]["status"], "partial", "{up}");
        assert_edge(&exact(&mut server, &number, "up"), "numberCall", "a.ts");
        assert_edge(&exact(&mut server, other_candidate.as_str().unwrap(), "up"), "otherCall", "b.ts");
        let linked = exact(&mut server, &text, "down");
        assert_edge(&linked, "leafA", "a.ts");
        assert_eq!(linked["rootMethod"]["line"], 5, "{linked}");
        assert!(linked["rootMethod"]["body"].as_array().unwrap().iter()
            .any(|line| line.as_str().is_some_and(|line| line.contains("leafA();"))), "{linked}");
        let bodyless = exact(&mut server, &declared, "down");
        assert_eq!(bodyless["callTree"], json!([]), "{bodyless}");
        assert!(bodyless["rootMethod"]["body"].is_null(), "{bodyless}");
        for (id, code, extra) in [
            ("ts:v1:BAD".to_string(), "invalid_symbol_id", json!({})),
            (format!("ts:v2:{}", "0".repeat(64)), "unsupported_symbol_id_version", json!({})),
            (format!("ts:v1:{}", "0".repeat(64)), "stale_symbol_id", json!({})),
            (text.clone(), "symbol_id_out_of_scope", json!({"excludeFile": ["a.ts"]})),
        ] {
            let mut args = extra;
            args["targets"] = json!([{"symbolId": id}]);
            let result = server.request("tools/call", json!({"name": "xray_callers", "arguments": args}));
            assert_eq!(result["isError"], true, "{result}");
            let payload: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(payload["code"], code, "{payload}");
        }
        drop(server);

        let mut restarted = Server::start_with(&fixture.root, false, "ts,tsx", command());
        restarted.wait_ready();
        let loaded = definitions(&mut restarted);
        assert_eq!(id_at(&loaded, "a.ts", 3), text);
        assert_eq!(id_at(&loaded, "a.ts", 4), number);
        assert_eq!(callers(&exact(&mut restarted, &text, "up")), callers(&up));
    }

    #[test]
    fn typescript_symbol_ids_apply_to_imported_function_overloads() {
        let fixture = Fixture::empty("ts404-imports-", "ts");
        put(&fixture, "origin.ts", concat!(
            "export function pick(x: string): void;\n",
            "export function pick(x: number): void;\n",
            "export function pick(x: unknown) {}\n",
        ));
        put(&fixture, "barrel.ts", "export { pick as routed } from './origin';\n");
        put(&fixture, "tsconfig.json", r#"{"compilerOptions":{"paths":{"@route":["./barrel"]}}}"#);
        put(&fixture, "consumer.ts", concat!(
            "import { routed as alias } from '@route';\n",
            "import { pick as direct, pick } from './origin';\n",
            "export function textAlias() { alias('text'); }\n",
            "export function textDirect() { direct('text'); }\n",
            "export function numberAlias() { alias(1); }\n",
            "export function unknownType(x: unknown) { pick(x); }\n",
        ));
        let old_cache = bincode::serialize(&(
            code_xray::clean_path(&fixture.root.to_string_lossy()), 23u32,
        )).unwrap();
        fs::write(&fixture.definitions, &old_cache).unwrap();

        let mut server = Server::start_with(&fixture.root, false, "ts", command());
        server.wait_ready();
        let definitions = server.call("xray_definitions", json!({"name": ["pick"], "exactNameOnly": true}));
        let declarations = definitions["definitions"].as_array().unwrap();
        assert_eq!(declarations.len(), 3, "{definitions}");
        let id_at = |line: &str| {
            declarations.iter().find(|entry| entry["lines"] == line)
                .and_then(|entry| entry["symbolId"].as_str())
                .unwrap_or_else(|| panic!("missing ID on {line}: {definitions}"))
        };
        let text = server.call("xray_callers", json!({"targets": [{"symbolId": id_at("1-1")}], "depth": 1}));
        let methods = text["callTree"].as_array().unwrap().iter()
            .map(|entry| entry["method"].as_str().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(methods, ["textAlias", "textDirect"].into_iter().collect(), "{text}");
        assert_eq!(text["summary"]["unresolvedCallReasons"]["typescript_unverified_overload"], 1, "{text}");
        assert_eq!(text["rootResolution"]["file"], "origin.ts", "{text}");
        let number = server.call("xray_callers", json!({"targets": [{"symbolId": id_at("2-2")}], "depth": 1}));
        assert_edge(&number, "numberAlias", "consumer.ts");
        assert_eq!(&fs::read(&fixture.definitions).unwrap()[..4], b"XRYS");
    }

    #[test]
    fn typescript_symbol_ids_preserve_overloads_through_interface_dispatch() {
        let fixture = Fixture::empty("ts404-dispatch-", "ts");
        put(&fixture, "dispatch.ts", concat!(
            "interface Port {\n",
            "  send(value: string): void;\n",
            "  send(value: number): void;\n",
            "}\n",
            "class Service implements Port {\n",
            "  send(value: string): void;\n",
            "  send(value: number): void;\n",
            "  send(value: unknown) {}\n",
            "}\n",
            "function portText(p: Port) { p.send('ok'); }\n",
            "function portNumber(p: Port) { p.send(1); }\n",
            "function serviceText(s: Service) { s.send('ok'); }\n",
            "function serviceNumber(s: Service) { s.send(1); }\n",
            "function entry(p: Port) { portText(p); }\n",
            "class Base { refresh() {} }\n",
            "class Derived extends Base { refresh() {} }\n",
            "function baseCall(b: Base) { b.refresh(); }\n",
            "function baseEntry(b: Base) { baseCall(b); }\n",
            "class Widget { constructor() {} }\n",
            "function createWidget() { return new Widget(); }\n",
        ));
        let mut server = Server::start_with(&fixture.root, false, "ts", command());
        server.wait_ready();
        let exact = |server: &mut Server, line| {
            let definition = server.call("xray_definitions", json!({
                "file": ["dispatch.ts"], "containsLine": line,
            }));
            let id = definition["containingDefinitions"].as_array().unwrap().iter()
                .find_map(|entry| entry["symbolId"].as_str())
                .unwrap_or_else(|| panic!("{definition}"));
            let result = server.call("xray_callers", json!({
                "targets": [{"symbolId": id}], "depth": 2,
            }));
            assert_eq!(result["rootResolution"]["symbolId"], id, "{result}");
            result
        };
        let port = exact(&mut server, 2);
        let service = exact(&mut server, 6);
        for result in [&port, &service] {
            let roots = result["callTree"].as_array().unwrap();
            assert!(!roots.iter().any(|root| root["nodeKind"] == "caller"
                && (root["method"] == "portNumber" || root["method"] == "serviceNumber")),
                "sibling overload was reported as a confirmed caller: {result}");
        }
        assert_edge(&service, "serviceText", "dispatch.ts");
        let direct = port["callTree"].as_array().unwrap().iter()
            .find(|root| root["method"] == "portText").unwrap_or_else(|| panic!("{port}"));
        assert_eq!(direct["nodeKind"], "caller", "{port}");
        assert!(direct["callers"].as_array().is_some_and(|nodes| nodes.iter()
            .any(|node| node["method"] == "entry")), "{port}");
        assert_eq!(port["summary"]["unresolvedCallReasons"]["typescript_unverified_dispatch"], 1, "{port}");
        let base = exact(&mut server, 15);
        assert_edge(&base, "baseCall", "dispatch.ts");
        assert!(base["callTree"][0]["callers"].as_array().is_some_and(|nodes| nodes.iter()
            .any(|node| node["method"] == "baseEntry")), "{base}");
        assert_edge(&exact(&mut server, 19), "createWidget", "dispatch.ts");
    }

    #[cfg(feature = "lang-csharp")]
    #[test]
    fn typescript_modules_do_not_downgrade_unrelated_upward_queries() {
        let fixture = Fixture::empty("ts403-scopes-", "cs,ts");
        put(&fixture, "orders.cs", "class Orders {\npublic void Get() {}\npublic void Load() {\nthis.Get();\n}\n}\n");
        put(&fixture, "service.ts", concat!(
            "import * as net from 'package';\nexport function request() { net.get(); net.fetch(); }\n",
            "export class Service {\nfetch() {}\nload() { this.fetch(); }\n}\n",
        ));
        put(&fixture, "ts-orders.ts", "export class Orders { static Get() {} }\n");
        put(&fixture, "ts-orders-caller.ts", concat!(
            "import { Orders } from './ts-orders';\n",
            "export function readOrders() { Orders.Get(); }\n",
        ));
        let mut server = Server::start_with(&fixture.root, false, "cs,ts", command());
        server.wait_ready();
        let definitions = server.call("xray_definitions", json!({
            "name": ["Get"], "exactNameOnly": true, "file": ["orders.cs"],
        }));
        let symbol_id = definitions["definitions"][0]["symbolId"].as_str().expect("C# callable symbolId");
        let results = [
            (json!({"method": ["Get"], "class": "Orders", "ext": ["cs"]}), "Load", "orders.cs"),
            (json!({"targets": [{"symbolId": symbol_id}]}), "Load", "orders.cs"),
            (json!({"method": ["fetch"], "class": "Service"}), "load", "service.ts"),
        ].map(|(mut args, caller, file)| {
            args["direction"] = json!("up");
            args["depth"] = json!(1);
            (server.call("xray_callers", args), caller, file)
        });
        for (output, caller, file) in results {
            assert_edge(&output, caller, file);
            assert_eq!(output["resultStatus"]["status"], "complete", "{output}");
            assert!(output.get("typescriptModuleDiagnostics").is_none(), "{output}");
        }
        let mixed = server.call("xray_callers", json!({
            "method": ["Get"], "class": "Orders", "direction": "up", "depth": 1,
        }));
        assert_edge(&mixed, "Load", "orders.cs");
        assert_eq!(mixed["resultStatus"]["status"], "partial", "{mixed}");
        assert_eq!(mixed["typescriptModuleDiagnostics"]["total"], 1, "{mixed}");
        assert_eq!(mixed["typescriptModuleDiagnostics"]["items"][0]["file"], "ts-orders-caller.ts", "{mixed}");
    }

    #[test]
    fn typescript_modules_preserve_partial_class_queries_for_unverified_receivers() {
        let fixture = Fixture::empty("ts403-receivers-", "ts");
        for (file, source) in [
            ("logger.ts", "export class Logger { info() {} }\nexport const logger = new Logger();\n"),
            ("app.ts", "import { logger } from './logger';\nexport function run() { logger.info(); }\n"),
            ("service.ts", "export class Service { static create() {} }\n"),
            ("other.ts", "export class Other { static create() {} }\n"),
            ("decoy.ts", "import { Other as Service } from './other';\nexport function decoy() { Service.create(); }\n"),
            ("configured/tsconfig.json", r#"{"extends":"unresolved","compilerOptions":{"paths":{"@app/*":["../*"]}}}"#),
            ("configured/app.ts", "import { Service as S } from '@app/service';\nexport function configure() { S.create(); }\n"),
            ("configured/opaque.ts", concat!(
                "import { Unrelated as Service } from '@app/unknown';\n",
                "export function opaque() { Service.create(); }\n",
            )),
            ("objects.ts", "export const object = { create() {} };\n"),
            ("object_caller.ts", "import { object } from './objects';\nexport function callObject() { object.create(); }\n"),
        ] {
            put(&fixture, file, source);
        }
        let mut server = Server::start_with(&fixture.root, false, "ts", command());
        server.wait_ready();
        let logger = server.call("xray_callers", json!({
            "method": ["info"], "class": "Logger", "direction": "up", "depth": 1,
        }));
        let service = server.call("xray_callers", json!({
            "method": ["create"], "class": "Service", "direction": "up", "depth": 1,
        }));
        assert!(logger["resultStatus"]["status"] == "partial" && service["resultStatus"]["status"] == "partial",
            "unverified instance: {logger}\nunresolved config: {service}");
        for (result, file, reason) in [
            (logger, "app.ts", "typescript_export_unsupported"),
            (service, "configured/app.ts", "typescript_config_unsupported"),
        ] {
            assert_eq!(result["callTree"], json!([]), "{result}");
            assert_eq!(result["resultStatus"]["safeForExhaustiveClaims"], false, "{result}");
            assert_eq!(result["typescriptModuleDiagnostics"]["total"], 1, "{result}");
            assert_eq!(result["typescriptModuleDiagnostics"]["items"][0]["file"], file, "{result}");
            assert_eq!(result["typescriptModuleDiagnostics"]["items"][0]["resolution"]["reason"], reason, "{result}");
        }
    }

    #[test]
    fn typescript_modules_preserve_partial_class_queries_for_inherited_members() {
        let fixture = Fixture::empty("ts403-inherited-", "ts");
        for (file, source) in [
            ("base.ts", "export class Base { static create() {} run() {} }\n"),
            ("derived.ts", concat!(
                "import { Base } from './base';\n",
                "export class Derived extends Base {}\n",
                "export const derived = new Derived();\n",
            )),
            ("other.ts", concat!(
                "import { Base } from './base';\n",
                "export class Other extends Base {}\n",
            )),
            ("unused.ts", "import { Base } from './base';\nexport class Unused extends Base {}\n"),
            ("calls.ts", concat!(
                "import { Derived, derived } from './derived';\n",
                "export function calls() { Derived.create(); derived.run(); }\n",
            )),
            ("barrel.ts", "export { Derived as Public, derived as instance } from './derived';\n"),
            ("via_barrel.ts", concat!(
                "import { Public as Renamed, instance } from './barrel';\n",
                "export function viaBarrel() { Renamed.create(); instance.run(); }\n",
            )),
            ("decoy.ts", "import { Other as Derived } from './other';\nexport function decoy() { Derived.create(); }\n"),
        ] {
            put(&fixture, file, source);
        }
        let mut server = Server::start_with(&fixture.root, false, "ts", command());
        server.wait_ready();
        let query = |server: &mut Server, class, method| server.call("xray_callers", json!({
            "method": [method], "class": class, "direction": "up", "depth": 1,
        }));
        let static_call = query(&mut server, "Derived", "create");
        let instance_call = query(&mut server, "Derived", "run");
        let owner_static = query(&mut server, "Base", "create");
        let owner_instance = query(&mut server, "Base", "run");
        let unrelated = query(&mut server, "Unused", "create");
        assert!(static_call["resultStatus"]["status"] == "partial"
            && instance_call["resultStatus"]["status"] == "partial",
            "inherited static: {static_call}\ninherited instance: {instance_call}");
        for (result, expected) in [
            (static_call, &["calls.ts", "via_barrel.ts"][..]),
            (instance_call, &["calls.ts", "via_barrel.ts"][..]),
            (owner_static, &["calls.ts", "decoy.ts", "via_barrel.ts"][..]),
            (owner_instance, &["calls.ts", "via_barrel.ts"][..]),
        ] {
            assert_eq!(result["callTree"], json!([]), "{result}");
            assert_eq!(result["resultStatus"]["status"], "partial", "{result}");
            assert_eq!(result["resultStatus"]["safeForExhaustiveClaims"], false, "{result}");
            assert_eq!(result["typescriptModuleDiagnostics"]["total"], expected.len(), "{result}");
            let mut files: Vec<_> = result["typescriptModuleDiagnostics"]["items"].as_array().unwrap().iter()
                .map(|site| {
                    assert_eq!(site["resolution"]["reason"], "typescript_export_unsupported", "{result}");
                    site["file"].as_str().unwrap()
                }).collect();
            files.sort_unstable();
            assert_eq!(files, expected, "{result}");
        }
        assert_eq!(unrelated["resultStatus"]["safeForExhaustiveClaims"], true, "{unrelated}");
        assert!(unrelated.get("typescriptModuleDiagnostics").is_none(), "{unrelated}");
    }

    #[test]
    fn typescript_modules_keep_class_identity_in_extension_scoped_upward_queries() {
        let fixture = Fixture::empty("ts403-class-identity-", "ts,tsx");
        for file in ["main.ts", "sibling.tsx"] {
            put(&fixture, file, "export class Service { static create() {} }\n");
        }
        put(&fixture, "caller.ts", concat!(
            "import { Service as Target } from './main';\n",
            "export function caller() { Target.create(); }\n",
        ));
        put(&fixture, "decoy.ts", concat!(
            "import { Service as Target } from './sibling';\n",
            "export function decoy() { Target.create(); }\n",
        ));
        let mut server = Server::start_with(&fixture.root, false, "ts,tsx", command());
        server.wait_ready();
        let result = server.call("xray_callers", json!({
            "method": ["create"], "class": "Service", "ext": ["ts"],
            "direction": "up", "depth": 1,
        }));
        assert_eq!(result["callTree"], json!([]), "{result}");
        assert_eq!(result["resultStatus"]["status"], "partial", "{result}");
        assert_eq!(result["resultStatus"]["safeForExhaustiveClaims"], false, "{result}");
        assert_eq!(result["typescriptModuleDiagnostics"]["total"], 1, "{result}");
        assert_eq!(result["typescriptModuleDiagnostics"]["items"][0]["file"], "caller.ts", "{result}");
    }

    fn check_until(server: &mut Server, method: &str, accept: impl Fn(&Value) -> bool) -> Value {
        let started = Instant::now();
        loop {
            let result = callers(server, "down", method);
            if accept(&result) { return result; }
            assert!(started.elapsed() < Duration::from_secs(30), "watch did not converge: {result}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn typescript_modules_resolve_the_value_namespace_before_testing_callability() {
        let fixture = Fixture::empty("ts403-values-", "ts");
        for (file, source) in [
            ("callable.ts", "export function create() {}\n"),
            ("constant.ts", "export const { create } = { create: 0 };\n"),
            ("barrel.ts", "export * from './callable';\nexport * from './constant';\n"),
            ("merged.ts", "export interface run {}\nexport function run() {}\n"),
            ("caller.ts", concat!(
                "import { create as make } from './barrel';\nimport { run } from './merged';\n",
                "export function conflict() { make(); }\nexport function merged() { run(); }\n",
            )),
        ] {
            put(&fixture, file, source);
        }
        let mut server = Server::start_with(&fixture.root, false, "ts", command());
        server.wait_ready();
        let conflict = callers(&mut server, "down", "conflict");
        let merged = callers(&mut server, "down", "merged");
        assert!(conflict["callTree"] == json!([]) && merged["callTree"][0]["method"] == "run",
            "conflicting value exports: {conflict}\nmerged type and value: {merged}");
        assert_import_failure(&conflict, "typescript_export_ambiguous", &["callable.ts", "constant.ts"]);
        assert_edge(&merged, "run", "merged.ts");
        assert_eq!(merged["callTree"][0]["line"], 2);
        assert!(merged.get("typescriptModuleDiagnostics").is_none(), "{merged}");
        assert_edge(&callers(&mut server, "up", "run"), "merged", "caller.ts");
    }

    #[test]
    fn typescript_modules_rebuild_old_cache_and_keep_watch_edges_fresh() {
        let fixture = Fixture::empty("ts403-watch-", "ts");
        put(&fixture, "tsconfig.json", r#"{"compilerOptions":{"paths":{"@wire":["./barrel"]}}}"#);
        put(&fixture, "barrel.ts", "export { wire as connect } from './one';\n");
        put(&fixture, "other.ts", "export { alternative as connect } from './two';\n");
        put(&fixture, "one.ts", "export function wire() {}\n");
        put(&fixture, "two.ts", "export function alternative() {}\n");
        put(&fixture, "consumer.ts", "import { connect as alias } from '@wire';\nexport function execute() { alias(); }\n");
        fs::write(&fixture.definitions, bincode::serialize(&(
            code_xray::clean_path(&fixture.root.to_string_lossy()), 20u32,
        )).unwrap()).unwrap();

        {
            let mut server = Server::start_with(&fixture.root, false, "ts", command());
            server.wait_ready();
            assert_edge(&callers(&mut server, "down", "execute"), "wire", "one.ts");
            assert_edge(&callers(&mut server, "up", "wire"), "execute", "consumer.ts");
        }
        let cached = fs::read(&fixture.definitions).unwrap();
        assert_eq!(&cached[..4], b"XRYS", "v20 cache was not replaced");
        fs::write(&fixture.debug, "").unwrap();
        {
            let mut restarted = Server::start_with(&fixture.root, false, "ts", command());
            restarted.wait_ready();
            assert_edge(&callers(&mut restarted, "down", "execute"), "wire", "one.ts");
            assert_edge(&callers(&mut restarted, "up", "wire"), "execute", "consumer.ts");
        }
        assert_eq!(fs::read(&fixture.definitions).unwrap(), cached);
        let log = fs::read_to_string(&fixture.debug).unwrap();
        assert!(log.lines().any(|line| line.contains("| indexLoad |")
            && line.contains("indexLabel=definition-index")), "{log}");

        let mut server = Server::start_with(&fixture.root, true, "ts", command());
        server.wait_ready();
        assert_edge(&callers(&mut server, "down", "execute"), "wire", "one.ts");
        fs::rename(fixture.root.join("one.ts"), fixture.root.join("moved.ts")).unwrap();
        let missing_module = |output: &Value| {
            output["typescriptModuleDiagnostics"]["items"][0]["resolution"]["reason"]
                == "typescript_module_not_found"
        };
        let renamed = check_until(&mut server, "execute", missing_module);
        assert_import_failure(&renamed, "typescript_module_not_found",
            &["one.ts", "one.tsx", "one/index.ts", "one/index.tsx"]);
        assert_eq!(callers(&mut server, "up", "wire")["callTree"], json!([]));

        put(&fixture, "barrel.ts", "export { wire as connect } from './moved';\n");
        let moved = check_until(&mut server, "execute", |output| output["callTree"][0]["file"] == "moved.ts");
        assert_edge(&moved, "wire", "moved.ts");
        put(&fixture, "tsconfig.json", r#"{"compilerOptions":{"paths":{"@wire":["./other"]}}}"#);
        let retargeted = check_until(&mut server, "execute", |output| output["callTree"][0]["file"] == "two.ts");
        assert_edge(&retargeted, "alternative", "two.ts");
        assert_eq!(callers(&mut server, "up", "wire")["callTree"], json!([]));
        assert_edge(&callers(&mut server, "up", "alternative"), "execute", "consumer.ts");

        fs::remove_file(fixture.root.join("two.ts")).unwrap();
        let removed = check_until(&mut server, "execute", missing_module);
        assert_import_failure(&removed, "typescript_module_not_found",
            &["two.ts", "two.tsx", "two/index.ts", "two/index.tsx"]);
        drop(server);

        // Make recovery exercise a stale cache regardless of watcher checkpoint timing.
        fs::write(&fixture.definitions, &cached).unwrap();
        fs::write(&fixture.debug, "").unwrap();
        {
            let mut restarted = Server::start_with(&fixture.root, true, "ts", command());
            restarted.wait_ready();
            let after_restart = check_until(&mut restarted, "execute", |output| {
                output["callTree"] == removed["callTree"]
                    && output["typescriptModuleDiagnostics"] == removed["typescriptModuleDiagnostics"]
            });
            assert_eq!(after_restart["callTree"], removed["callTree"]);
            assert_eq!(after_restart["typescriptModuleDiagnostics"], removed["typescriptModuleDiagnostics"]);
            let log = fs::read_to_string(&fixture.debug).unwrap();
            assert!(log.lines().any(|line| line.contains("| definitionsReady |")
                && line.contains("cacheHitDefinitions=true")), "{log}");
        }
        fs::remove_file(&fixture.definitions).unwrap();
        let mut clean = Server::start_with(&fixture.root, false, "ts", command());
        clean.wait_ready();
        let fresh = callers(&mut clean, "down", "execute");
        assert_eq!(fresh["callTree"], removed["callTree"]);
        assert_eq!(fresh["typescriptModuleDiagnostics"], removed["typescriptModuleDiagnostics"]);
    }

    fn angular_roots_until(server: &mut Server, selector: &str, accept: impl Fn(&Value) -> bool) -> Value {
        let started = Instant::now();
        loop {
            let result = callers(server, "up", selector);
            if accept(&result) { return result; }
            assert!(started.elapsed() < Duration::from_secs(30), "watch did not converge: {result}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn angular_root_kinds(output: &Value) -> Vec<String> {
        output["callTree"].as_array().unwrap_or_else(|| panic!("{output}")).iter().map(|node| format!(
            "{} {}:{}", node["evidenceKind"].as_str().unwrap_or("-"),
            node["source"]["path"].as_str().unwrap_or("-"), node["source"]["line"],
        )).collect()
    }

    #[test]
    fn angular_roots_follow_watch_config_and_reload_like_a_clean_build() {
        // Content cache keys sort extensions; definition keys keep parser-first order.
        let mut fixture = Fixture::empty("ts424-roots-", "htm,html,ts");
        fixture.own_definitions("ts,html,htm");
        let component = |name: &str, selector: &str| format!(
            "import {{ Component }} from '@angular/core';\n@Component({{ selector: '{selector}', template: '' }})\nexport class {name} {{}}\n");
        put(&fixture, "tsconfig.json", r#"{"compilerOptions":{"paths":{"@page":["./one.component"]}}}"#);
        put(&fixture, "one.component.ts", &component("PageComponent", "app-one"));
        put(&fixture, "two.component.ts", &component("PageComponent", "app-two"));
        put(&fixture, "app.routes.ts", concat!(
            "import { Routes } from '@angular/router';\nimport { PageComponent } from '@page';\n",
            "export const routes: Routes = [{ path: '', component: PageComponent }];\n"));
        put(&fixture, "index.html", "<body>\n<app-one></app-one>\n</body>\n");

        let mut server = Server::start_with(&fixture.root, true, "ts,html,htm", command());
        server.wait_ready();
        let one = callers(&mut server, "up", "app-one");
        assert_eq!(angular_root_kinds(&one), ["route_component app.routes.ts:3", "host_markup index.html:2"], "{one}");
        assert_eq!(one["callTree"][0]["target"], json!({"modulePath": "one.component.ts", "class": "PageComponent"}));
        assert_eq!(one["summary"]["angularHostMarkupIndexed"], json!(null), "{one}");
        assert_eq!(callers(&mut server, "up", "app-two")["callTree"], json!([]));

        let deadline = Instant::now() + WAIT;
        loop {
            // A startup watcher pass can supersede the first rebuild; the error asks for a retry.
            let reply = server.request_until("tools/call",
                json!({"name": "xray_reindex_definitions", "arguments": {}}), deadline);
            if reply["isError"] != json!(true) { break; }
            let text = reply["content"][0]["text"].as_str().unwrap_or_default();
            assert!(text.contains("changed during rebuild") && Instant::now() < deadline, "{reply}");
            std::thread::sleep(Duration::from_millis(50));
        }
        server.wait_ready();
        assert_eq!(callers(&mut server, "up", "app-one")["callTree"], one["callTree"]);

        put(&fixture, "shell.htm", "<app-one></app-one>\n");
        let with_htm = angular_roots_until(&mut server, "app-one", |output| {
            angular_root_kinds(output).contains(&"host_markup shell.htm:1".to_string())
        });
        assert_eq!(angular_root_kinds(&with_htm).len(), 3, "{with_htm}");
        fs::rename(fixture.root.join("shell.htm"), fixture.root.join("moved.htm")).unwrap();
        let moved = angular_roots_until(&mut server, "app-one", |output| {
            let kinds = angular_root_kinds(output);
            kinds.contains(&"host_markup moved.htm:1".to_string()) && kinds.len() == 3
        });
        assert!(!angular_root_kinds(&moved).contains(&"host_markup shell.htm:1".to_string()), "{moved}");
        fs::remove_file(fixture.root.join("moved.htm")).unwrap();
        let removed = angular_roots_until(&mut server, "app-one", |output| {
            output["callTree"].as_array().is_some_and(|tree| tree.len() == 2)
        });
        assert_eq!(removed["callTree"], one["callTree"]);

        put(&fixture, "tsconfig.json", r#"{"compilerOptions":{"paths":{"@page":["./two.component"]}}}"#);
        let two = angular_roots_until(&mut server, "app-two", |output| {
            output["callTree"].as_array().is_some_and(|tree| !tree.is_empty())
        });
        assert_eq!(angular_root_kinds(&two), ["route_component app.routes.ts:3"], "{two}");
        assert_eq!(angular_root_kinds(&callers(&mut server, "up", "app-one")), ["host_markup index.html:2"]);

        put(&fixture, "index.html", "<body>\n\n<app-two></app-two>\n</body>\n");
        let two = angular_roots_until(&mut server, "app-two", |output| {
            output["callTree"].as_array().is_some_and(|tree| tree.len() == 2)
        });
        assert_eq!(angular_root_kinds(&two), ["route_component app.routes.ts:3", "host_markup index.html:3"], "{two}");
        fs::remove_file(fixture.root.join("app.routes.ts")).unwrap();
        let two = angular_roots_until(&mut server, "app-two", |output| {
            output["callTree"].as_array().is_some_and(|tree| tree.len() == 1)
        });
        assert_eq!(angular_root_kinds(&two), ["host_markup index.html:3"], "{two}");
        assert_eq!(callers(&mut server, "up", "app-one")["callTree"], json!([]));
        drop(server);

        fs::write(&fixture.debug, "").unwrap();
        {
            let mut restarted = Server::start_with(&fixture.root, true, "ts,html,htm", command());
            restarted.wait_ready();
            // Hot load publishes the persisted checkpoint before the non-blocking
            // startup reconciliation applies later edits; compare the reconciled result.
            angular_roots_until(&mut restarted, "app-two", |result| result["callTree"] == two["callTree"]);
            let log = fs::read_to_string(&fixture.debug).unwrap();
            assert!(log.lines().any(|line| line.contains("| definitionsReady |")
                && line.contains("cacheHitDefinitions=true")), "{log}");
            assert_eq!(callers(&mut restarted, "up", "app-two")["callTree"], two["callTree"]);
            assert_eq!(callers(&mut restarted, "up", "app-one")["callTree"], json!([]));
        }
        if fixture.definitions.exists() {
            fs::remove_file(&fixture.definitions).unwrap();
        }
        let mut clean = Server::start_with(&fixture.root, false, "ts,html,htm", command());
        clean.wait_ready();
        assert_eq!(callers(&mut clean, "up", "app-two")["callTree"], two["callTree"]);
        assert_eq!(callers(&mut clean, "up", "app-one")["callTree"], json!([]));
    }

    #[test]
    fn angular_roots_without_html_extension_keep_route_roots_complete() {
        let fixture = Fixture::empty("ts424-ts-only-", "ts");
        put(&fixture, "page.component.ts", concat!(
            "import { Component } from '@angular/core';\n",
            "@Component({ selector: 'app-page', template: '' })\nexport class PageComponent {}\n"));
        put(&fixture, "app.routes.ts", concat!(
            "import { Routes } from '@angular/router';\nimport { PageComponent } from './page.component';\n",
            "export const routes: Routes = [{ path: '', component: PageComponent }];\n"));
        put(&fixture, "index.html", "<body>\n<app-page></app-page>\n</body>\n");

        let mut server = Server::start_with(&fixture.root, false, "ts", command());
        server.wait_ready();
        let page = callers(&mut server, "up", "app-page");
        assert_eq!(angular_root_kinds(&page), ["route_component app.routes.ts:3"], "{page}");
        assert_eq!(page["summary"]["angularHostMarkupIndexed"], json!(false), "{page}");
        assert_ne!(page["resultStatus"]["status"], "partial", "{page}");
    }

    fn benchmark_query(server: &mut Server, i: usize, candidate: bool) -> f64 {
        let project = (i / 4 * 37 % 2500) / 25;
        let group = i / 4 * 37 % 25;
        let id = format!("{project}_{group}");
        let (direction, query, expected, file) = match i % 4 {
            0 => ("down", format!("imported_{id}"), format!("unique_{id}"), format!("p{project}/module{group}.ts")),
            1 => ("up", format!("unique_{id}"), format!("imported_{id}"), format!("p{project}/caller{group}.ts")),
            2 => ("down", format!("local_{id}"), format!("helper_{id}"), format!("caller{group}.ts")),
            _ => ("up", format!("helper_{id}"), format!("local_{id}"), format!("caller{group}.ts")),
        };
        let start = Instant::now();
        let result = callers(server, direction, &query);
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        if candidate || i % 4 >= 2 {
            assert_edge(&result, &expected, &file);
        } else {
            assert_eq!(result["callTree"], json!([]), "{result}");
        }
        elapsed
    }

    mod jsx_benchmark {
        use super::*;

        fn jsx_benchmark_trial(binary: &Path, candidate: bool, trial: usize) -> [f64; 7] {
            let fixture = Fixture::empty("ts407-benchmark-", "ts,tsx");
            for package in 0..20 {
                put(&fixture, &format!("pkg{package:02}/tsconfig.json"),
                    r#"{"compilerOptions":{"paths":{"@ui/*":["./*"]}}}"#);
                for group in 0..50 {
                    let dir = format!("pkg{package:02}");
                    let key = package * 50 + group;
                    put(&fixture, &format!("{dir}/card{group}.tsx"), &format!(
                        "export function Card() {{ return <div><small/></div>; }}\nexport function Leaf{key}() {{}}\n"));
                    put(&fixture, &format!("{dir}/barrel{group}.ts"), &format!(
                        "export {{ Card as Screen, Leaf{key} }} from './card{group}';\n"));
                    let dependency = if package % 2 == 0 { format!("@ui/barrel{group}") }
                        else { format!("../pkg{:02}/barrel{group}", package - 1) };
                    let target = (package / 2 * 2) * 50 + group;
                    put(&fixture, &format!("{dir}/view{group}.tsx"), &format!(
                        "import {{ Screen, Leaf{target} }} from '{dependency}';\n\
                         const Local = () => <strong/>;\n\
                         export function Render{key}(Runtime: any) {{ return <>{}<Local/><Runtime/></>; }}\n\
                         export function Ordinary{key}() {{ Leaf{target}(); }}\n",
                        "<Screen/>".repeat(14),
                    ));
                }
            }
            let start = |watch| Server::start_with(&fixture.root, watch, "ts,tsx", command_for(binary));
            let millis = |start: Instant| start.elapsed().as_secs_f64() * 1000.0;
            let peak = |server: &mut Server| {
                let info = server.call("xray_info", json!({}));
                info["memoryEstimate"]["process"]["peakWorkingSetMB"].as_f64()
                    .unwrap_or_else(|| panic!("Windows peak RSS missing: {info}"))
            };
            let started = Instant::now();
            let mut server = start(false);
            server.wait_ready();
            let index_ms = millis(started);
            let mut roots = Vec::new();
            for i in 0..32 {
                let package = i * 7 % 20;
                let group = i * 13 % 50;
                let key = package * 50 + group;
                let target_package = package / 2 * 2;
                let target = target_package * 50 + group;
                let caller = format!("pkg{package:02}/view{group}.tsx");
                let callee = format!("pkg{target_package:02}/card{group}.tsx");
                roots.push([
                    jsx_test_id(&mut server, &format!("Ordinary{key}"), &caller),
                    jsx_test_id(&mut server, &format!("Leaf{target}"), &callee),
                    jsx_test_id(&mut server, &format!("Render{key}"), &caller),
                    jsx_test_id(&mut server, "Card", &callee),
                ]);
            }
            let query = |server: &mut Server, id: &str, kind: usize| {
                let output = exact_ts_callers(server, id, if kind.is_multiple_of(2) { "down" } else { "up" });
                assert_eq!(output["rootResolution"]["symbolId"], id, "{output}");
                let tree = output["callTree"].as_array().unwrap();
                let count = if kind < 2 || candidate { if kind == 0 { 1 } else { 2 } } else { 0 };
                assert_eq!(tree.len(), count, "{output}");
                if candidate && kind >= 2 {
                    let screen = if kind == 2 { tree.iter().find(|node| node["method"] == "Card").unwrap() }
                        else { &tree[0] };
                    assert_eq!(screen["jsxCallSites"].as_array().unwrap().len(), 14, "{output}");
                }
                output
            };
            let started = Instant::now();
            query(&mut server, &roots[0][0], 0);
            let cold_graph_ms = millis(started);
            for roots in &roots {
                for (kind, id) in roots.iter().enumerate() { query(&mut server, id, kind); }
            }
            let mut samples: [Vec<f64>; 4] = std::array::from_fn(|_| Vec::with_capacity(500));
            for i in 0..500 {
                for (kind, times) in samples.iter_mut().enumerate() {
                    let started = Instant::now();
                    query(&mut server, &roots[i * 17 % roots.len()][kind], kind);
                    times.push(millis(started));
                }
            }
            let build_peak = peak(&mut server);
            let bytes = fs::metadata(&fixture.definitions).unwrap().len();
            server.shutdown();
            fs::write(&fixture.debug, "").unwrap();

            let started = Instant::now();
            let mut server = start(false);
            server.wait_ready();
            let reload_ms = millis(started);
            assert_jsx_definition_cache_hit(&fixture);
            query(&mut server, &roots[0][0], 0);
            let mut edits = Vec::with_capacity(100);
            for i in 0..100 {
                let started = Instant::now();
                let edit = server.call("xray_edit", json!({
                    "path": "pkg00/view0.tsx",
                    "operations": [{"startLine": 1, "endLine": 0, "content": "// benchmark edit"}],
                }));
                assert_eq!(edit["defIndexUpdated"], true, "{edit}");
                if candidate {
                    let jsx = query(&mut server, &roots[0][2], 2);
                    assert!(jsx["callTree"].as_array().unwrap().iter()
                        .all(|node| node["jsxCallSites"][0]["line"] == 4 + i), "{jsx}");
                } else {
                    let ordinary = query(&mut server, &roots[0][0], 0);
                    assert_eq!(ordinary["callTree"][0]["callSiteLine"], 5 + i, "{ordinary}");
                }
                edits.push(millis(started));
            }
            let peak_mb = build_peak.max(peak(&mut server));
            server.shutdown();
            let p95 = |values: &mut [f64]| {
                values.sort_unstable_by(f64::total_cmp);
                values[(values.len() * 95).div_ceil(100) - 1]
            };
            let [ordinary_down, ordinary_up, jsx_down, jsx_up] = samples.each_mut().map(|values| p95(values));
            let edit_p95 = p95(&mut edits);
            let label = if candidate { "candidate" } else { "baseline" };
            println!("{label} trial={trial} build={index_ms:.2}ms reload={reload_ms:.2}ms peak={peak_mb:.1}MiB \
                ordinary p95 down/up={ordinary_down:.3}/{ordinary_up:.3}ms JSX p95 down/up={jsx_down:.3}/{jsx_up:.3}ms \
                edit p95={edit_p95:.3}ms cold graph={cold_graph_ms:.3}ms index={bytes} bytes");
            [index_ms, reload_ms, peak_mb, ordinary_down, ordinary_up, edit_p95, cold_graph_ms]
        }

        #[test]
        #[ignore = "requires matched Windows release binaries; see docs/benchmarks.md"]
        fn typescript_jsx_monorepo_benchmark() {
            let binary = |name| fs::canonicalize(std::env::var_os(name).expect(name)).unwrap();
            let baseline = binary("XRAY_407_BASELINE");
            let candidate = binary("XRAY_407_CANDIDATE");
            assert_ne!(baseline, candidate);
            let mut results: [[Vec<f64>; 7]; 2] = std::array::from_fn(|_| std::array::from_fn(|_| Vec::new()));
            for trial in 0..5 {
                for is_candidate in [trial % 2 != 0, trial % 2 == 0] {
                    let binary = if is_candidate { &candidate } else { &baseline };
                    let measurements = jsx_benchmark_trial(binary, is_candidate, trial + 1);
                    for (samples, value) in results[usize::from(is_candidate)].iter_mut().zip(measurements) {
                        samples.push(value);
                    }
                }
            }
            let [before, after] = results.map(|metrics| metrics.map(|mut samples| {
                samples.sort_unstable_by(f64::total_cmp);
                samples[2]
            }));
            let names = ["cold build", "reload", "peak RSS", "ordinary down p95", "ordinary up p95", "edit p95"];
            let budgets: [(f64, f64); 6] = [(0.10, 0.0), (0.10, 0.0), (0.10, 0.0),
                (0.15, 2.0), (0.15, 2.0), (0.20, 25.0)];
            for ((&name, (ratio, floor)), (&before, &after)) in names.iter().zip(budgets).zip(before.iter().zip(&after)) {
                let max = before + (before * ratio).max(floor);
                assert!(after <= max, "{name}: {after:.3} vs baseline {before:.3} (max {max:.3})");
            }
            println!("median baseline={before:.3?}; median candidate={after:.3?}");
        }
    }

    fn benchmark_trial(binary: &Path, candidate: bool, trial: usize) -> (Vec<f64>, u64) {
        let fixture = Fixture::empty("ts403-benchmark-", "ts");
        for project in 0..100 {
            put(&fixture, &format!("p{project}/tsconfig.json"),
                r#"{"compilerOptions":{"baseUrl":".","paths":{"@local/*":["./*"]}}}"#);
            for group in 0..25 {
                let id = format!("{project}_{group}");
                put(&fixture, &format!("p{project}/module{group}.ts"),
                    &format!("export function unique_{id}() {{}}\nexport function create() {{}}\n"));
                put(&fixture, &format!("p{project}/barrel{group}.ts"),
                    &format!("export {{ unique_{id} as selected }} from './module{group}';\n"));
                put(&fixture, &format!("p{project}/relay{group}.ts"),
                    &format!("export * from './barrel{group}';\n"));
                let from = if project % 2 == 0 { format!("@local/relay{group}") } else { format!("./barrel{group}") };
                put(&fixture, &format!("p{project}/caller{group}.ts"), &format!(
                    "import {{ selected as alias }} from '{from}';\nexport function imported_{id}() {{\n{}}}\n\
                    function helper_{id}() {{}}\nexport function local_{id}() {{ helper_{id}(); }}\n",
                    "alias();\n".repeat(8),
                ));
            }
        }
        let started = Instant::now();
        let mut server = Server::start_with(&fixture.root, false, "ts", command_for(binary));
        server.wait_ready();
        let build_ms = started.elapsed().as_secs_f64() * 1000.0;
        let first = benchmark_query(&mut server, 0, candidate);
        for i in 0..100 {
            benchmark_query(&mut server, i, candidate);
        }
        let mut samples: [Vec<f64>; 4] = std::array::from_fn(|_| Vec::new());
        for i in 0..1000 {
            samples[i % 4].push(benchmark_query(&mut server, i, candidate));
        }
        let bytes = fs::metadata(&fixture.definitions).unwrap().len();
        let label = if candidate { "candidate" } else { "baseline" };
        let mut p95s = Vec::new();
        for (samples, query) in samples.iter_mut().zip(["import DOWN", "import UP", "local DOWN", "local UP"]) {
            samples.sort_unstable_by(f64::total_cmp);
            let p50 = samples[samples.len().div_ceil(2) - 1];
            let p95 = samples[(samples.len() * 95).div_ceil(100) - 1];
            p95s.push(p95);
            println!("{label} trial={trial} {query} p50={p50:.3}ms p95={p95:.3}ms");
        }
        drop(server);
        let started = Instant::now();
        let mut resumed = Server::start_with(&fixture.root, false, "ts", command_for(binary));
        resumed.wait_ready();
        let restart_ms = started.elapsed().as_secs_f64() * 1000.0;
        let restart_first = benchmark_query(&mut resumed, 0, candidate);
        let mutation = resumed.call("xray_edit", json!({
            "path": "p0/caller0.ts",
            "operations": [{"startLine": 1, "endLine": 0, "content": "// benchmark edit"}],
        }));
        assert_eq!(mutation["defIndexUpdated"], true, "{mutation}");
        let after_mutation = benchmark_query(&mut resumed, 0, candidate);
        println!("{label} trial={trial} build={build_ms:.1}ms first={first:.3}ms restart={restart_ms:.1}ms \
            restart_first={restart_first:.3}ms post_edit_first={after_mutation:.3}ms definition_index={bytes} bytes");
        (p95s, bytes)
    }

    #[test]
    #[ignore = "requires two locally built release binaries; see docs/benchmarks.md"]
    fn typescript_modules_large_benchmark() {
        let binary = |name| fs::canonicalize(std::env::var_os(name).expect(name)).unwrap();
        let baseline = binary("XRAY_403_BASELINE");
        let candidate = binary("XRAY_403_CANDIDATE");
        assert_ne!(baseline, candidate);
        for trial in 1..=3 {
            let (before, before_bytes) = benchmark_trial(&baseline, false, trial);
            let (after, after_bytes) = benchmark_trial(&candidate, true, trial);
            assert!(after[0] <= 100.0 && after[1] <= 250.0, "candidate import p95: {after:?}");
            for i in 2..4 {
                assert!(after[i] <= before[i] * 1.20 + 2.0, "local p95 {i}: {} vs {}", after[i], before[i]);
            }
            assert!(after_bytes * 4 <= before_bytes * 5, "index bytes: {after_bytes} vs {before_bytes}");
        }
    }
}

impl Server {
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.request_until(method, params, Instant::now() + WAIT)
    }

    fn request_until(&mut self, method: &str, params: Value, deadline: Instant) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{}", json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).unwrap();
        input.flush().unwrap();
        loop {
            let remaining = deadline.checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("cache smoke stdio deadline exceeded: {method} (id {id})"));
            let reply = self.replies.recv_timeout(remaining)
                .unwrap_or_else(|error| panic!("cache smoke stdio {method} (id {id}): {error}"))
                .unwrap();
            if reply.get("id") == Some(&json!(id)) {
                assert!(reply.get("error").is_none(), "{reply}");
                return reply["result"].clone();
            }
        }
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.call_until(name, arguments, Instant::now() + WAIT)
    }

    fn call_until(&mut self, name: &str, arguments: Value, deadline: Instant) -> Value {
        let result = self.request_until("tools/call", json!({"name": name, "arguments": arguments}), deadline);
        assert_ne!(result["isError"], json!(true), "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().expect("missing tool text")).unwrap()
    }

    fn wait_ready(&mut self) {
        let deadline = Instant::now() + WAIT;
        loop {
            let info = self.call_until("xray_info", json!({}), deadline);
            let indexes = info["indexes"].as_array().expect("missing indexes");
            let mut ready = true;
            for kind in ["content", "definition"] {
                let index = indexes.iter().find(|index| index["type"] == kind)
                    .unwrap_or_else(|| panic!("missing {kind} index: {info}"));
                if let Some(status) = index.get("status") {
                    if status == "building" {
                        ready = false;
                    } else {
                        assert_eq!(status, "ready", "{info}");
                    }
                }
            }
            if ready { return; }
            assert!(Instant::now() < deadline, "cache readiness timeout: {info}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn shutdown(mut self) {
        self.input.take();
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "graceful EOF exit failed: {status}");
                return;
            }
            assert!(Instant::now() < deadline, "server did not exit after EOF");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const ORIGINAL: &str = "lifecycle_original";
const EDITED: &str = "lifecycle_edited";
const SOURCE: &str = "lifecycle.rs";

fn write_lifecycle_source(fixture: &Fixture, name: &str) {
    fs::write(fixture.root.join(SOURCE),
        format!("pub fn lifecycle_target() {{}}\npub fn {name}() {{ lifecycle_target(); }}\n")).unwrap();
}

fn lifecycle_results(server: &mut Server, present: &str, absent: &str, deadline: Instant) -> [Value; 5] {
    let mut call = |tool, args| server.call_until(tool, args, deadline);
    let grep = |name| json!({"terms": [name], "substring": false});
    let definitions = |name| json!({"name": [name], "exactNameOnly": true});
    [call("xray_grep", grep(present)), call("xray_grep", grep(absent)),
        call("xray_definitions", definitions(present)), call("xray_definitions", definitions(absent)),
        call("xray_callers", json!({"method": ["lifecycle_target"], "depth": 1}))]
}

fn lifecycle_matches(results: &[Value; 5], present: &str) -> bool {
    let [grep, old_grep, definitions, old_definitions, callers] = results;
    let one_source = |output: &Value, array: &str, field: &str| {
        let entries = output[array].as_array().unwrap_or_else(|| panic!("missing {array}: {output}"));
        entries.len() == 1 && entries[0][field].as_str().unwrap().ends_with(SOURCE)
    };
    let no_entries = |output: &Value, array: &str| {
        output[array].as_array().unwrap_or_else(|| panic!("missing {array}: {output}")).is_empty()
    };
    one_source(grep, "files", "path") && no_entries(old_grep, "files")
        && one_source(definitions, "definitions", "file") && definitions["definitions"][0]["name"] == present
        && no_entries(old_definitions, "definitions") && one_source(callers, "callTree", "file")
        && callers["callTree"][0]["method"] == present
}

fn assert_lifecycle(server: &mut Server, present: &str, absent: &str) {
    let results = lifecycle_results(server, present, absent, Instant::now() + WAIT);
    assert!(lifecycle_matches(&results, present), "expected {present} without {absent}: {results:?}");
}

fn assert_lifecycle_cache_reused(fixture: &Fixture, saved: &[u8]) {
    let mut restarted = Server::start(&fixture.root, false);
    restarted.wait_ready();
    assert_lifecycle(&mut restarted, EDITED, ORIGINAL);
    assert_eq!(fs::read(&fixture.content).unwrap(), saved, "restart replaced the fixture cache");
    let stderr = fs::read_to_string(fixture.root.join("stderr.log")).unwrap();
    assert!(stderr.contains("Content index loaded from disk")
        && !stderr.contains("Format version mismatch")
        && !stderr.contains("Building content index"), "{stderr}");
    restarted.shutdown();
}

#[test]
fn cold_mcp_builds_both_indexes_from_source() {
    let fixture = Fixture::empty("cold-mcp-", "rs");
    write_lifecycle_source(&fixture, ORIGINAL);
    let mut server = Server::start(&fixture.root, false);
    server.wait_ready();
    assert_lifecycle(&mut server, ORIGINAL, EDITED);
    let fast = server.call("xray_fast", json!({"pattern": [SOURCE], "filesOnly": true}));
    let files = fast["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{fast}");
    assert!(files[0]["path"].as_str().unwrap().ends_with(SOURCE), "{fast}");
    server.shutdown();
}

#[test]
fn stale_content_cache_is_rejected_rebuilt_and_reused() {
    let fixture = Fixture::empty("stale-content-mcp-", "rs");
    write_lifecycle_source(&fixture, ORIGINAL);
    let output = command().args(["test-create-stale-index", "--version", "0", "--dir"])
        .arg(&fixture.root).args(["--ext", "rs"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stale = fs::read(&fixture.content).unwrap();
    write_lifecycle_source(&fixture, EDITED);

    let mut server = Server::start(&fixture.root, false);
    server.wait_ready();
    assert_lifecycle(&mut server, EDITED, ORIGINAL);
    let rebuilt = fs::read(&fixture.content).unwrap();
    assert_ne!(stale, rebuilt, "startup did not replace the version-0 fixture cache");
    let stderr = fs::read_to_string(fixture.root.join("stderr.log")).unwrap();
    assert!(stderr.contains("[content-index] Format version mismatch (found 0, expected "), "{stderr}");
    server.shutdown();
    assert_lifecycle_cache_reused(&fixture, &fs::read(&fixture.content).unwrap());
}

#[test]
fn graceful_eof_persists_watched_edit_for_restart() {
    let fixture = Fixture::empty("eof-persistence-mcp-", "rs");
    write_lifecycle_source(&fixture, ORIGINAL);
    // Keep the seed older than the startup reconciliation tolerance.
    fs::OpenOptions::new().write(true).open(fixture.root.join(SOURCE)).unwrap()
        .set_modified(SystemTime::now() - WAIT).unwrap();
    let output = command().args(["content-index", "--dir"]).arg(&fixture.root)
        .args(["--ext", "rs"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let original = fs::read(&fixture.content).unwrap();

    let mut server = Server::start(&fixture.root, true);
    server.wait_ready();
    assert_lifecycle(&mut server, ORIGINAL, EDITED);
    // An edit racing startup reconciliation would be checkpointed before EOF.
    let deadline = Instant::now() + WAIT;
    loop {
        let stderr = fs::read_to_string(fixture.root.join("stderr.log")).unwrap();
        if stderr.contains("Content index reconciliation: all files up to date")
            && (stderr.contains("Definition index reconciliation: all files up to date")
                || stderr.contains("Definition index reconciliation (non-blocking): all files up to date")) {
            break;
        }
        assert!(Instant::now() < deadline, "startup reconciliation did not finish: {stderr}");
        std::thread::sleep(Duration::from_millis(20));
    }
    write_lifecycle_source(&fixture, EDITED);
    let deadline = Instant::now() + WAIT;
    loop {
        let results = lifecycle_results(&mut server, EDITED, ORIGINAL, deadline);
        if lifecycle_matches(&results, EDITED) { break; }
        assert!(Instant::now() < deadline, "watched edit did not converge: {results:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(fs::read(&fixture.content).unwrap(), original, "fixture cache changed before EOF");
    server.shutdown();
    let saved = fs::read(&fixture.content).unwrap();
    assert_ne!(saved, original, "graceful EOF did not persist the fixture edit");
    assert_lifecycle_cache_reused(&fixture, &saved);
}

#[test]
fn cache_467_public_cli_and_restarted_mcp_reuse_sharded_caches() {
    let fixture = Fixture::new();
    let content = fs::read(&fixture.content).unwrap();
    let definitions = fs::read(&fixture.definitions).unwrap();
    for (token, expected, excluded) in [
        ("cache467alpha", "alpha.rs", "beta.rs"),
        ("cache467beta", "beta.rs", "alpha.rs"),
    ] {
        let output = command().args(["grep", token, "--dir"]).arg(&fixture.root)
            .args(["--ext", "rs", "--exact"]).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains(expected), "{text}");
        assert!(!text.contains(excluded), "{text}");
    }
    let mut server = Server::start(&fixture.root, false);
    server.wait_ready();
    for (token, expected) in [("cache467alpha", "alpha.rs"), ("cache467beta", "beta.rs")] {
        let grep = server.call("xray_grep", json!({"terms": [token], "substring": false}));
        let files = grep["files"].as_array().unwrap();
        assert_eq!(files.len(), 1, "{grep}");
        assert!(files[0]["path"].as_str().unwrap().ends_with(expected), "{grep}");
        let defs = server.call("xray_definitions", json!({"name": [token], "exactNameOnly": true}));
        let entries = defs["definitions"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{defs}");
        assert_eq!(entries[0]["name"], token);
        assert!(entries[0]["file"].as_str().unwrap().ends_with(expected), "{defs}");
    }

    let empty = server.call("xray_grep", json!({"terms": ["cache467absent"], "substring": false}));
    assert!(empty["files"].as_array().unwrap().is_empty(), "{empty}");
    let empty = server.call("xray_definitions", json!({"name": ["cache467absent"], "exactNameOnly": true}));
    assert!(empty["definitions"].as_array().unwrap().is_empty(), "{empty}");
    drop(server);
    assert_eq!(fs::read(&fixture.content).unwrap(), content, "content cache must not be rebuilt");
    assert_eq!(fs::read(&fixture.definitions).unwrap(), definitions, "definition cache must not be rebuilt");
    let log = fs::read_to_string(&fixture.debug).unwrap();
    for label in ["content-index", "definition-index"] {
        assert!(log.lines().any(|line| line.contains("| indexLoad |")
            && line.contains(&format!("indexLabel={label}")) && line.contains("indexStorage=lz4-sharded")), "{log}");
        assert!(!log.lines().any(|line| line.contains("| indexSave |")
            && line.contains(&format!("indexLabel={label}"))), "unexpected rebuild: {log}");
    }
}

#[test]
fn cli_built_caches_reconcile_in_watched_serve_and_survive_restart() {
    let fixture = Fixture::new();
    let content = fs::read(&fixture.content).unwrap();
    let definitions = fs::read(&fixture.definitions).unwrap();
    let path = fixture.root.join("beta.rs");
    fs::write(&path, "pub fn freshnesscaller() { crate::cache467alpha(); }\n").unwrap();
    fs::OpenOptions::new().write(true).open(&path).unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(3)).unwrap();

    let assert_public = |server: &mut Server| {
        for (name, count) in [("freshnesscaller", 1), ("cache467beta", 0)] {
            let grep = server.call("xray_grep", json!({
                "terms": [name], "substring": false, "countOnly": true,
            }));
            assert_eq!(grep["summary"]["totalOccurrences"], count, "{grep}");
            let definitions = server.call("xray_definitions", json!({"name": [name], "exactNameOnly": true}));
            assert_eq!(definitions["definitions"].as_array().unwrap().len(), count, "{definitions}");
        }
        let callers = server.call("xray_callers", json!({"method": ["cache467alpha"], "depth": 1}));
        let tree = callers["callTree"].as_array().unwrap();
        assert_eq!(tree.len(), 1, "{callers}");
        assert_eq!(tree[0]["method"], "freshnesscaller", "{callers}");
    };

    let mut watched = Server::start(&fixture.root, true);
    watched.wait_ready();
    let deadline = Instant::now() + Duration::from_secs(15);
    while fs::read(&fixture.content).unwrap() == content || fs::read(&fixture.definitions).unwrap() == definitions {
        assert!(Instant::now() < deadline, "startup did not checkpoint both CLI-built caches");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_public(&mut watched);
    drop(watched);

    let mut restarted = Server::start(&fixture.root, false);
    restarted.wait_ready();
    assert_public(&mut restarted);
}

#[test]
fn watched_directory_changes_update_all_search_paths_and_survive_restart() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    let relative = "nested/idx551_sample.rs";
    let old = root.join("old");
    let new = root.join("new");
    let ignored = root.join("ignored");
    fs::create_dir_all(old.join("nested")).unwrap();
    fs::write(root.join(".ignore"), "ignored/\nidx551_excluded.rs\n").unwrap();
    fs::write(old.join(relative), "pub fn idx551caller() { crate::cache467alpha(); }\n").unwrap();
    fs::write(old.join("nested/idx551_excluded.rs"), "pub fn idx551caller() {}\n").unwrap();

    let public_paths = |server: &mut Server| {
        let fast = server.call("xray_fast", json!({
            "pattern": ["idx551_sample.rs", "idx551_excluded.rs"], "filesOnly": true,
        }));
        let grep = server.call("xray_grep", json!({
            "terms": ["idx551caller"], "substring": false, "filesOnly": true,
        }));
        let defs = server.call("xray_definitions", json!({
            "name": ["idx551caller"], "exactNameOnly": true,
        }));
        let paths = |value: &Value, array: &str, field: &str| {
            value[array].as_array().unwrap_or_else(|| panic!("missing {array}: {value}"))
                .iter()
                .map(|entry| entry[field].as_str().unwrap().replace('\\', "/")).collect::<Vec<_>>()
        };
        // Caller nodes expose basenames; scope the graph by directory to distinguish the moves.
        let suffixes = ["old/nested/idx551_sample.rs", "new/nested/idx551_sample.rs",
            "ignored/nested/idx551_sample.rs"];
        let mut caller_paths = Vec::new();
        for suffix in suffixes {
            let excluded: Vec<_> = suffixes.into_iter().filter(|other| *other != suffix).collect();
            let calls = server.call("xray_callers", json!({
                "method": ["cache467alpha"], "depth": 1, "excludeFile": excluded,
            }));
            for entry in calls["callTree"].as_array().unwrap_or_else(|| panic!("missing callTree: {calls}")) {
                if entry["method"] == "idx551caller" {
                    assert_eq!(entry["file"], "idx551_sample.rs", "{calls}");
                    caller_paths.push(suffix.to_owned());
                }
            }
        }
        [paths(&fast, "files", "path"), paths(&grep, "files", "path"),
            paths(&defs, "definitions", "file"), caller_paths]
    };
    let wait_paths = |server: &mut Server, expected: Option<&str>| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let paths = public_paths(server);
            if paths.iter().all(|paths| match expected {
                Some(suffix) => paths.len() == 1 && paths[0].ends_with(suffix),
                None => paths.is_empty(),
            }) {
                return;
            }
            assert!(Instant::now() < deadline,
                "expected {expected:?}; fast, grep, definitions, callers: {paths:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };

    let mut server = Server::start(root, true);
    server.wait_ready();
    wait_paths(&mut server, Some("old/nested/idx551_sample.rs"));
    let info = server.call("xray_info", json!({}));
    assert_eq!(info["watcher"]["periodicRescanEnabled"], false, "{info}");
    fs::rename(&old, &new).unwrap();
    wait_paths(&mut server, Some("new/nested/idx551_sample.rs"));
    fs::rename(&new, &ignored).unwrap();
    wait_paths(&mut server, None);
    fs::rename(&ignored, &new).unwrap();
    wait_paths(&mut server, Some("new/nested/idx551_sample.rs"));
    let outside = tempfile::Builder::new().prefix("idx551-outside-")
        .tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let outside_path = outside.path().join("moved");
    fs::rename(&new, &outside_path).unwrap();
    wait_paths(&mut server, None);
    fs::rename(&outside_path, &new).unwrap();
    wait_paths(&mut server, Some("new/nested/idx551_sample.rs"));
    fs::remove_dir_all(&new).unwrap();
    wait_paths(&mut server, None);
    drop(server);

    let mut restarted = Server::start(root, true);
    restarted.wait_ready();
    wait_paths(&mut restarted, None);
    let end = restarted.call("xray_definitions", json!({"name": ["cache467alpha"], "exactNameOnly": true}));
    assert_eq!(end["definitions"].as_array().unwrap().len(), 1, "{end}");
}
