#![allow(clippy::disallowed_methods, reason = "Process-level tests exercise native creation flags and stdio directly")]

use std::collections::{BTreeSet, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use serde_json::{Value, json};

struct Server {
    child: Child,
    input: ChildStdin,
    replies: Receiver<Result<Value, String>>,
    next_id: u64,
    max_seen: usize,
}

impl Server {
    fn start(root: &std::path::Path, limit: &str) -> Self {
        Self::start_with_strict_args(root, limit, false)
    }

    fn start_with_strict_args(root: &std::path::Path, limit: &str, strict_args: bool) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_xray"))
            .args(["serve", "--standalone", "--dir"]).arg(root).args(["--ext", "rs", "--definitions"])
            .current_dir(root)
            .env("XRAY_TRANSPORT_MAX_BYTES", limit)
            .env("XRAY_CHECK_UPDATES", "0")
            .env("XRAY_GUIDANCE_PREFIX", "1")
            .env("XRAY_STRICT_ARGS", if strict_args { "1" } else { "0" })
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().unwrap();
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
        let mut server = Self { child, input, replies, next_id: 1, max_seen: 0 };
        server.request("initialize", json!({"protocolVersion": "2025-03-26",
            "capabilities": {}, "clientInfo": {"name": "delivery-smoke", "version": "1"}}));
        writeln!(server.input, "{}", json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).unwrap();
        server
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(self.input, "{}", json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).unwrap();
        self.input.flush().unwrap();
        loop {
            let reply = self.replies.recv_timeout(Duration::from_secs(60)).expect("stdio response timeout").unwrap();
            if reply.get("id") == Some(&json!(id)) {
                assert!(reply.get("error").is_none(), "{reply}");
                return reply["result"].clone();
            }
        }
    }

    fn wait_for_definitions(&mut self, limit: usize) {
        let started = Instant::now();
        loop {
            let info = self.call("xray_info", json!({}), limit, false);
            let indexes = info["indexes"].as_array().expect("missing indexes");
            let definition = indexes.iter().find(|index| index["type"] == "definition")
                .unwrap_or_else(|| panic!("missing definition index: {info}"));
            if definition.get("status").is_none() {
                return;
            }
            assert_eq!(definition["status"], "building", "{info}");
            assert!(started.elapsed() < Duration::from_secs(60), "definition index timeout: {info}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_for_all_indexes(&mut self, limit: usize) {
        let started = Instant::now();
        loop {
            let info = self.call("xray_info", json!({}), limit, false);
            let indexes = info["indexes"].as_array().expect("missing indexes");
            if indexes.iter().any(|index| index["type"] == "definition")
                && indexes.iter().all(|index| index.get("status").is_none())
            {
                return;
            }
            assert!(started.elapsed() < Duration::from_secs(60), "index timeout: {info}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn call(&mut self, tool: &str, args: Value, limit: usize, error: bool) -> Value {
        let result = self.request("tools/call", json!({"name": tool, "arguments": args}));
        assert_eq!(result["isError"].as_bool().unwrap_or(false), error, "{result}");
        let bytes: usize = result["content"].as_array().unwrap().iter()
            .map(|content| content["text"].as_str().unwrap().len()).sum();
        self.max_seen = self.max_seen.max(bytes);
        assert!(bytes <= limit, "{bytes} exceeds {limit}");
        let text = result["content"][0]["text"].as_str().unwrap();
        let json = text.split_once("\n\n").map(|(_, suffix)| suffix).unwrap_or(text);
        let output: Value = serde_json::from_str(json).unwrap();
        if let Some(measured) = output["summary"]["responseBytes"].as_u64() {
            assert_eq!(measured, bytes as u64);
        }
        output
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn collect_fragment(entry: &Value, source: &[String], seen: &mut BTreeSet<usize>, pending: &mut VecDeque<Value>) {
    let start = entry["bodyStartLine"].as_u64().unwrap() as usize;
    let end = entry["bodyEndLine"].as_u64().unwrap() as usize;
    assert_eq!(entry["body"], json!(source[start - 1..end]));
    for line in start..=end { assert!(seen.insert(line), "duplicate line {line}"); }
    assert_eq!(entry["bodyComplete"], start == 2 && end == source.len());
    for field in ["bodyRead", "bodySourceHash", "bodyFile", "bodyDefinitionStartLine",
        "bodyDefinitionEndLine", "bodyAvailableStartLine", "bodyRequestedStartLine",
        "bodyRequestedEndLine", "bodyExplicitRange"]
    {
        assert!(entry.get(field).is_none(), "leaked {field}");
    }
    for field in ["beforeArgs", "nextArgs"] {
        if let Some(args) = entry["bodyContinuation"].get(field) {
            assert_eq!(entry["bodyContinuation"]["tool"], "xray_definitions");
            assert!(args["bodyTarget"]["sourceHash"].as_str().unwrap().starts_with("sha256:"));
            pending.push_back(args.clone());
        }
    }
}

#[test]
fn body_delivery_stdio_env_budget_anchor_and_continuation() {
    let temp = tempfile::tempdir().unwrap();
    let root = code_xray::canonicalize_test_root(temp.path());
    let path = root.join("sample.rs");
    let mut source = vec!["fn small() {}".to_string(), "fn deliver() {".to_string()];
    source.extend((3..=182).map(|line| format!("    // line {line}: {}", "\u{03bb}\"\\".repeat(40))));
    source.push("}".to_string());
    std::fs::write(&path, source.join("\n")).unwrap();
    let limit = 8192;
    let mut server = Server::start(&root, &limit.to_string());
    server.wait_for_definitions(limit);
    let first = server.call("xray_definitions", json!({"file": [path], "containsLine": 90,
        "includeBody": true, "maxBodyLines": 0, "maxTotalBodyLines": 0}), limit, false);
    let anchor = &first["containingDefinitions"][0];
    assert_eq!(anchor["bodyAnchorLine"], 90, "{first}");
    assert_eq!(anchor["bodyAnchorVisible"], true);
    assert_eq!(anchor["bodyComplete"], false);
    assert_eq!(anchor["bodyRangeComplete"], false);
    assert!(anchor["bodyContinuation"]["beforeArgs"].is_object());
    assert!(anchor["bodyContinuation"]["nextArgs"].is_object());
    assert_eq!(first["resultStatus"]["total"]["bodyLines"], 182, "{first}");
    assert_eq!(first["summary"]["totalBodyLinesAvailable"], 182, "{first}");
    let mut seen = BTreeSet::new();
    let mut pending = VecDeque::new();
    collect_fragment(anchor, &source, &mut seen, &mut pending);
    let mut pages = 1;
    while let Some(args) = pending.pop_front() {
        assert!(pages < source.len(), "continuation did not advance");
        let output = server.call("xray_definitions", args.clone(), limit, false);
        assert_eq!(output["definitions"].as_array().unwrap().len(), 1);
        let entry = &output["definitions"][0];
        let requested = args["bodyLineEnd"].as_u64().unwrap() - args["bodyLineStart"].as_u64().unwrap() + 1;
        let shown = entry["body"].as_array().unwrap().len() as u64;
        let status = &output["resultStatus"];
        assert_eq!(entry["bodyRangeComplete"], shown == requested);
        assert_eq!(status["total"]["bodyLines"], requested);
        assert_eq!(status["shown"]["bodyLines"], shown);
        assert_eq!(status["omitted"]["bodyLines"], requested - shown);
        let reasons = status["reasons"].as_array().unwrap();
        assert_eq!(reasons.contains(&json!("body_byte_budget")), shown < requested);
        assert!(!reasons.contains(&json!("body_line_budget")));
        if shown < requested {
            assert_eq!(output["summary"]["totalBodyLinesAvailable"], requested, "{output}");
        } else {
            assert!(output["summary"].get("totalBodyLinesAvailable").is_none(), "{output}");
        }
        collect_fragment(entry, &source, &mut seen, &mut pending);
        pages += 1;
    }
    assert_eq!(seen, (2..=source.len()).collect());
    let small = server.call("xray_definitions", json!({"file": [path], "name": ["small"],
        "includeBody": true}), limit, false);
    let entry = &small["definitions"][0];
    assert_eq!(entry["body"], json!([source[0]]));
    assert_eq!(entry["bodyComplete"], true);
    assert_eq!(entry["bodyRangeComplete"], true);
    assert!(entry.get("bodyContinuation").is_none());
    println!("stdio: {pages} body pages, {} unique lines, peak {} / {limit} UTF-8 text bytes", seen.len(), server.max_seen);
}

#[test]
fn body_delivery_stdio_counts_each_requested_doc_comment_range() {
    let temp = tempfile::tempdir().unwrap();
    let root = code_xray::canonicalize_test_root(temp.path());
    let path = root.join("sample.rs");
    let source = [
        "/// Documentation line one",
        "/// Documentation line two",
        "fn deliver() {",
        "    // first \u{03bb}",
        "    // second \u{03bb}",
        "    // third \u{03bb}",
        "    // fourth \u{03bb}",
        "}",
    ];
    std::fs::write(&path, source.join("\r\n")).unwrap();
    let limit = 8192;
    let mut server = Server::start(&root, &limit.to_string());
    server.wait_for_definitions(limit);
    let mut args = json!({"file": [path], "name": ["deliver"], "exactNameOnly": true,
        "includeDocComments": true, "maxBodyLines": 3});
    for (start, end) in [(1, 3), (4, 6), (7, 8)] {
        let output = server.call("xray_definitions", args, limit, false);
        let body = &output["definitions"][0];
        let status = &output["resultStatus"];
        assert_eq!(body["body"], json!(source[start - 1..end]));
        assert_eq!(body["bodyComplete"], false);
        assert_eq!(body["bodyRangeComplete"], end == source.len());
        assert_eq!(status["total"]["bodyLines"], source.len() - start + 1, "{output}");
        assert_eq!(status["shown"]["bodyLines"], end - start + 1);
        assert_eq!(status["omitted"]["bodyLines"], source.len() - end);
        assert_eq!(status["reasons"].as_array().unwrap().contains(&json!("body_line_budget")),
            end != source.len());
        if end == source.len() {
            assert!(body.get("bodyContinuation").is_none());
        } else {
            args = body["bodyContinuation"]["nextArgs"].clone();
            assert!(args.is_object());
            continue;
        }
        break;
    }
    let slice = server.call("xray_definitions", json!({"file": [path], "name": ["deliver"],
        "includeDocComments": true, "bodyLineStart": 2, "bodyLineEnd": 3, "maxBodyLines": 0}),
        limit, false);
    assert_eq!(slice["definitions"][0]["body"], json!(source[1..3]));
    assert_eq!(slice["definitions"][0]["bodyComplete"], false);
    assert_eq!(slice["definitions"][0]["bodyRangeComplete"], true);
    assert_eq!(slice["resultStatus"]["total"]["bodyLines"], 2);
    assert_eq!(slice["resultStatus"]["omitted"]["bodyLines"], 0);
    assert_eq!(slice["resultStatus"]["reasons"], json!([]));

    // A range outside the definition is an empty request: satisfied, without a budget reason.
    let outside = server.call("xray_definitions", json!({"file": [path], "name": ["deliver"],
        "bodyLineStart": 20, "bodyLineEnd": 30, "includeBody": true}), limit, false);
    let entry = &outside["definitions"][0];
    assert_eq!(entry["body"], json!([]), "{outside}");
    assert_eq!(entry["bodyRangeComplete"], true, "{outside}");
    assert!(entry.get("bodyTruncated").is_none() && entry.get("bodyOmitted").is_some(), "{outside}");
    assert!(entry.get("bodyContinuation").is_none(), "{outside}");
    let status = &outside["resultStatus"];
    assert_eq!(status["total"]["bodyLines"], 0, "{outside}");
    assert_eq!(status["reasons"], json!([]), "{outside}");
    assert_eq!(status["complete"], true, "{outside}");
    assert_eq!(status["safeForExhaustiveClaims"], false, "{outside}");
}

fn assert_body_accounting(output: &Value, shown: u64, total: u64, line_cut: bool) {
    let status = &output["resultStatus"];
    assert_eq!(status["shown"]["bodyLines"], shown, "{output}");
    assert_eq!(status["total"]["bodyLines"], total, "{output}");
    assert_eq!(status["omitted"]["bodyLines"], total - shown, "{output}");
    assert_eq!(output["summary"]["totalBodyLinesReturned"], shown, "{output}");
    let reasons = status["reasons"].as_array().unwrap();
    assert_eq!(reasons.contains(&json!("body_line_budget")), line_cut, "{output}");
    assert!(!reasons.contains(&json!("body_byte_budget")), "{output}");
    if line_cut {
        assert_eq!(output["summary"]["totalBodyLinesAvailable"], total, "{output}");
        assert_eq!(status["complete"], false, "{output}");
        assert_eq!(status["evidenceLevel"], "truncated_body", "{output}");
    } else {
        assert!(output["summary"].get("totalBodyLinesAvailable").is_none(), "{output}");
    }
}

#[test]
fn body_delivery_stdio_counts_contains_line_innermost_body() {
    let temp = tempfile::tempdir().unwrap();
    let root = code_xray::canonicalize_test_root(temp.path());
    let nested = root.join("nested.rs");
    std::fs::write(&nested, [
        "trait Holder {", "    /// doc", "    fn inner(&self) {",
        "        let x = 1;", "        let y = 2;", "    }", "}",
    ].join("\r\n")).unwrap();
    let limit = 65536;
    let mut server = Server::start(&root, &limit.to_string());
    server.wait_for_definitions(limit);

    // Only the innermost definition carries a body; its doc-comment range is counted.
    let anchored = server.call("xray_definitions", json!({"file": [nested], "containsLine": 5,
        "includeBody": true, "includeDocComments": true, "maxBodyLines": 2}), limit, false);
    let containing = anchored["containingDefinitions"].as_array().unwrap();
    assert_eq!(containing.len(), 2, "{anchored}");
    assert_eq!(containing[0]["name"], "inner", "{anchored}");
    assert_eq!(containing[0]["body"].as_array().unwrap().len(), 2);
    assert!(containing[1].get("body").is_none() && containing[1].get("bodyOmitted").is_some(), "{anchored}");
    assert_body_accounting(&anchored, 2, 5, true);
    let whole = server.call("xray_definitions", json!({"file": [nested], "containsLine": 5,
        "includeBody": true}), limit, false);
    assert_body_accounting(&whole, 4, 4, false);
    assert_eq!(whole["resultStatus"]["complete"], true, "{whole}");
    let slice = server.call("xray_definitions", json!({"file": [nested], "containsLine": 5,
        "includeBody": true, "bodyLineStart": 4, "bodyLineEnd": 5}), limit, false);
    assert_body_accounting(&slice, 2, 2, false);
    let status = &slice["resultStatus"];
    assert_eq!((&status["complete"], &status["status"]), (&json!(true), &json!("complete")), "{slice}");
    assert_eq!(status["safeForExhaustiveClaims"], false, "{slice}");
    assert_eq!(status["evidenceLevel"], "truncated_body", "{slice}");
}

/// Pages one definition with a line cap and checks every page before reassembly.
fn reconstruct(server: &mut Server, mut args: Value, source: &[&str], first: usize, last: usize) {
    let mut seen = BTreeSet::new();
    let mut requested = (first, last);
    for page in 0.. {
        assert!(page < source.len(), "continuation did not advance");
        let output = server.call("xray_definitions", args, 65536, false);
        let entry = &output["definitions"][0];
        let start = entry["bodyStartLine"].as_u64().unwrap() as usize;
        let body = entry["body"].as_array().unwrap();
        assert_eq!(start, requested.0, "{output}");
        assert_eq!(entry["body"], json!(source[start - 1..start - 1 + body.len()]), "{output}");
        for line in start..start + body.len() { assert!(seen.insert(line), "duplicate line {line}"); }
        let total = requested.1 - requested.0 + 1;
        let cut = body.len() < total;
        assert_eq!(body.len(), total.min(4), "{output}");
        assert_body_accounting(&output, body.len() as u64, total as u64, cut);
        let status = &output["resultStatus"];
        assert_eq!(status["complete"], !cut, "{output}");
        assert_eq!(status["safeForExhaustiveClaims"], false, "{output}");
        assert_eq!(status["evidenceLevel"], "truncated_body", "{output}");
        assert_eq!(entry["bodyRangeComplete"], !cut, "{output}");
        assert_eq!(entry["bodyComplete"], false, "{output}");
        if !cut {
            assert!(entry.get("bodyContinuation").is_none(), "{output}");
            break;
        }
        assert!(entry["bodyContinuation"].get("beforeArgs").is_none(), "{output}");
        args = entry["bodyContinuation"]["nextArgs"].clone();
        requested = (args["bodyLineStart"].as_u64().unwrap() as usize, args["bodyLineEnd"].as_u64().unwrap() as usize);
        assert_eq!(requested, (start + body.len(), last), "{output}");
    }
    assert_eq!(seen, (first..=last).collect());
}

#[test]
fn body_delivery_stdio_reconstructs_container_and_member_lf_and_crlf() {
    let temp = tempfile::tempdir().unwrap();
    let root = code_xray::canonicalize_test_root(temp.path());
    let mut source = vec!["/// Container docs \u{03bb}", "trait Widget {", "    /// Member docs \u{03bb}",
        "    fn render(&self) -> usize {"];
    let body: Vec<String> = (1..=10).map(|line| format!("        let v{line} = {line}; // \u{00e9}\u{4e16}")).collect();
    source.extend(body.iter().map(String::as_str));
    source.extend(["        0", "    }", "    fn other(&self) {}", "}"]);
    let paths = [("lf.rs", "\n"), ("crlf.rs", "\r\n")].map(|(name, eol)| {
        let path = root.join(name);
        std::fs::write(&path, source.join(eol)).unwrap();
        path
    });
    let mut server = Server::start(&root, "65536");
    server.wait_for_definitions(65536);
    for path in &paths {
        for (name, first, last) in [("Widget", 1, source.len()), ("render", 3, 16)] {
            reconstruct(&mut server, json!({"file": [path], "name": [name], "exactNameOnly": true,
                "includeDocComments": true, "maxBodyLines": 4}), &source, first, last);
        }
    }
}

#[test]
fn body_delivery_stdio_counts_caller_and_list_bodies() {
    let temp = tempfile::tempdir().unwrap();
    let root = code_xray::canonicalize_test_root(temp.path());
    let graph = root.join("graph.rs");
    std::fs::write(&graph, [
        "fn root() {", "    helper_a();", "    helper_b();", "}",
        "fn helper_a() {", "    let a = 1;", "    let b = 2;", "}",
        "fn helper_b() {", "    let c = 3;", "    let d = 4;", "}",
    ].join("\n")).unwrap();
    let limit = 65536;
    let mut server = Server::start(&root, &limit.to_string());
    server.wait_for_all_indexes(limit);

    // Zero-delivery bodies still count toward the requested total.
    let callees = server.call("xray_callers", json!({"method": ["root"], "direction": "down",
        "depth": 1, "includeBody": true, "maxBodyLines": 0, "maxTotalBodyLines": 6}), limit, false);
    assert_body_accounting(&callees, 6, 12, true);
    let callers = server.call("xray_callers", json!({"method": ["helper_a"], "direction": "up",
        "depth": 1, "includeBody": true, "maxTotalBodyLines": 0}), limit, false);
    assert_body_accounting(&callers, 8, 8, false);
    assert_eq!(callers["resultStatus"]["evidenceLevel"], "full_body", "{callers}");
    let slice = server.call("xray_callers", json!({"method": ["helper_a"], "direction": "up",
        "depth": 1, "includeBody": true, "bodyLineStart": 6, "bodyLineEnd": 7}), limit, false);
    assert_body_accounting(&slice, 6, 6, false);
    assert_eq!(slice["resultStatus"]["safeForExhaustiveClaims"], false, "{slice}");
    assert_eq!(slice["resultStatus"]["evidenceLevel"], "truncated_body", "{slice}");
    assert_eq!(slice["resultStatus"]["complete"], callers["resultStatus"]["complete"], "{slice}");
    assert_eq!(slice["resultStatus"]["status"], callers["resultStatus"]["status"], "{slice}");
    let batch = server.call("xray_callers", json!({"method": ["helper_a", "helper_b"], "direction": "up",
        "depth": 1, "includeBody": true, "maxBodyLines": 0, "maxTotalBodyLines": 5}), limit, false);
    assert_body_accounting(&batch, 5, 16, true);

    let defs = server.call("xray_definitions", json!({"file": [graph], "name": ["helper"],
        "includeBody": true, "maxTotalBodyLines": 4}), limit, false);
    assert_eq!(defs["definitions"].as_array().unwrap().len(), 2);
    assert_body_accounting(&defs, 4, 8, true);
    // A complete body page must not clear unrelated list truncation.
    let page = server.call("xray_definitions", json!({"file": [graph], "name": ["helper"],
        "includeBody": true, "maxResults": 1}), limit, false);
    assert_body_accounting(&page, 4, 4, false);
    assert_eq!(page["resultStatus"]["complete"], false, "{page}");
    assert_eq!(page["resultStatus"]["safeForExhaustiveClaims"], false, "{page}");
}

#[test]
fn definitions_auto_summary_opens_the_byte_fitted_record_stream() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("src");
    std::fs::create_dir(&dir).unwrap();
    let expected: Vec<_> = (0..64).map(|i| format!("cursor_record_{i:02}")).collect();
    let source: String = expected.iter().map(|name| format!("fn {name}() {{}}\n")).collect();
    std::fs::write(dir.join("records.rs"), source).unwrap();

    let limit = 6000;
    let mut server = Server::start(temp.path(), &limit.to_string());
    server.wait_for_all_indexes(limit);
    let tools = server.request("tools/list", json!({}));
    assert!(tools["tools"].as_array().unwrap().iter()
        .any(|tool| tool["name"] == "xray_definitions"));

    let query = json!({"file": ["src/"], "maxResults": 32});
    let summary = server.call("xray_definitions", query.clone(), limit, false);
    assert_eq!(summary["resultStatus"]["status"], "summary_only");
    assert_eq!(summary["autoSummary"]["totalDefinitions"], expected.len());
    assert!(summary.get("definitions").is_none());
    let args = &summary["resultStatus"]["page"]["nextArgs"];
    assert_eq!(args["file"], query["file"]);
    assert_eq!(args["maxResults"], query["maxResults"]);
    let mut explicit = query.clone();
    explicit["offset"] = json!(0);
    let explicit = server.call("xray_definitions", explicit, limit, false);
    let mut page = server.call("xray_definitions", args.clone(), limit, false);
    assert_eq!(page["definitions"], explicit["definitions"]);
    assert!(page["definitions"].as_array().unwrap().len() < 32, "{page}");

    let mut seen = Vec::new();
    loop {
        let status = &page["resultStatus"]["page"];
        assert_eq!(status["offset"], seen.len());
        let records = page["definitions"].as_array().unwrap();
        assert!(!records.is_empty());
        seen.extend(records.iter().map(|entry| entry["name"].as_str().unwrap().to_owned()));
        assert!(seen.len() <= expected.len());
        let Some(args) = status.get("nextArgs") else {
            assert!(status.get("continuationToken").is_none());
            break;
        };
        page = server.call("xray_definitions", args.clone(), limit, false);
    }
    assert_eq!(seen, expected);

    let mut unknown_query = query;
    unknown_query["unexpectedFilter"] = json!("ignored");
    let summary = server.call("xray_definitions", unknown_query.clone(), limit, false);
    assert_eq!(summary["resultStatus"]["status"], "summary_only");
    assert_eq!(summary["summary"]["unknownArgs"][0]["key"], "unexpectedFilter");
    let args = summary["resultStatus"]["page"].get("nextArgs")
        .expect("a permissive summary must offer a first record page");
    assert_eq!(args["file"], unknown_query["file"]);
    assert_eq!(args["maxResults"], unknown_query["maxResults"]);
    assert!(args.get("unexpectedFilter").is_none());
    assert!(summary.get("continuationUnavailable").is_none());
    let page = server.call("xray_definitions", args.clone(), limit, false);
    assert_eq!(page["definitions"], explicit["definitions"]);
    assert!(page["summary"].get("unknownArgsWarning").is_none());
    drop(server);

    let mut strict = Server::start_with_strict_args(temp.path(), &limit.to_string(), true);
    strict.wait_for_all_indexes(limit);
    let rejected = strict.call("xray_definitions", unknown_query, limit, true);
    assert_eq!(rejected["error"], "UNKNOWN_ARGS");
    assert!(rejected.pointer("/resultStatus/page/nextArgs").is_none());
}

#[test]
fn body_delivery_stdio_invalid_env_is_structured() {
    let temp = tempfile::tempdir().unwrap();
    let root = code_xray::canonicalize_test_root(temp.path());
    let mut server = Server::start(&root, "511");
    let output = server.call("xray_help", json!({}), 512, true);
    assert_eq!(output["error"]["code"], "invalid_transport_max_bytes");
    assert_eq!(output["error"]["parameter"], "XRAY_TRANSPORT_MAX_BYTES");
    assert_eq!(output["resultStatus"]["complete"], false);
}
