use std::io::{self, BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tracing::{debug, error, info, warn};

use crate::mcp::handlers::{self, HandlerContext};
use crate::mcp::protocol::*;
use crate::save_content_index;
use crate::definitions;

/// Run the MCP server event loop over stdio.
///
/// Accepts a fully-constructed [`HandlerContext`] instead of 12 individual parameters.
/// The caller (`cmd_serve`) builds the context and passes it in.
/// MCP server event loop state — tracks protocol handshake and pending requests.
struct ServerState {
    /// Whether the client advertised `capabilities.roots`.
    client_supports_roots: bool,
    /// Whether the client advertised `capabilities.roots.listChanged`.
    client_supports_roots_list_changed: bool,
    /// ID of the pending `roots/list` request (if any).
    pending_roots_request_id: Option<u64>,
    /// Next request ID for server-initiated requests.
    next_id: u64,
    initialize_completed: bool,
}

impl ServerState {
    fn new() -> Self {
        Self {
            client_supports_roots: false,
            client_supports_roots_list_changed: false,
            pending_roots_request_id: None,
            next_id: 1,
            initialize_completed: false,
        }
    }
}

/// Convert a file:// URI to a local path string using the `url` crate.
/// Handles percent-encoding, drive letters, Unicode, and UNC paths.
pub(crate) fn uri_to_path(uri: &str) -> Option<String> {
    let parsed = url::Url::parse(uri).ok()?;
    if parsed.scheme() != "file" { return None; }
    let path = parsed.to_file_path().ok()?;
    Some(crate::clean_path(&path.to_string_lossy()))
}

/// Send a JSON-RPC request to the client (server-initiated).
fn send_request(writer: &mut impl io::Write, state: &mut ServerState, method: &str, params: Value) -> io::Result<u64> {
    let id = state.next_id;
    state.next_id += 1;
    let request = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });
    let s = serde_json::to_string(&request).unwrap();
    debug!(request = %s, "Sending server request");
    writeln!(writer, "{}", s)?;
    writer.flush()?;
    Ok(id)
}

/// Handle a response to a server-initiated request (e.g., roots/list).
fn handle_pending_response(raw: &Value, state: &mut ServerState, ctx: &HandlerContext) {
    let id = raw.get("id").and_then(|v| v.as_u64());

    // Test seam: a response with this id panics so the panic-guard chain in
    // `run_server_with_io` can be exercised end-to-end. Never compiled into
    // release builds.
    #[cfg(test)]
    if id == Some(TEST_PANIC_PENDING_RESPONSE_ID) {
        panic!("test panic from pending-response with id={TEST_PANIC_PENDING_RESPONSE_ID}");
    }

    // Check if this is the roots/list response
    if let Some(pending_id) = state.pending_roots_request_id
        && id == Some(pending_id) {
            state.pending_roots_request_id = None;

            if let Some(result) = raw.get("result") {
                if let Some(roots) = result.get("roots").and_then(|r| r.as_array()) {
                    if let Some(first_root) = roots.first()
                        && let Some(uri) = first_root.get("uri").and_then(|u| u.as_str())
                            && let Some(path) = uri_to_path(uri) {
                                // Index builders and worker ownership checks use canonical roots.
                                let path = std::fs::canonicalize(&path)
                                    .map(|p| crate::clean_path(&p.to_string_lossy()))
                                    .unwrap_or(path);
                                // Snapshot workspace + ready flags BEFORE touching
                                // them. On panic-unwind the guard restores the
                                // snapshot so the workspace cannot be left in a
                                // half-mutated (status=Reindexing + new dir +
                                // ready=true) state that wedges every subsequent
                                // tool call. dismiss() at the end of the
                                // mutating block commits the switch.
                                let mut state_guard = PendingResponseStateGuard::new(ctx);
                                let mut ws = ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
                                let old_dir = ws.dir.clone();
                                if !code_xray::path_eq(&path, &old_dir) {
                                    ws.set_dir(path.clone());
                                    ws.mode = handlers::WorkspaceBindingMode::ClientRoots;
                                    ws.generation += 1;
                                    ws.status = handlers::WorkspaceStatus::Reindexing;
                                    // Reset ready flags — old indexes are for the wrong workspace.
                                    // This prevents tools from returning stale results from old indexes.
                                    ctx.content_ready.store(false, std::sync::atomic::Ordering::Release);
                                    if ctx.def_index.is_some() {
                                        ctx.def_ready.store(false, std::sync::atomic::Ordering::Release);
                                    }
                                    info!(dir = %path, previous = %old_dir, generation = ws.generation,
                                        roots_count = roots.len(), "Workspace set from roots/list");
                                    // Note: reindexing will happen on next tool call or via xray_reindex.
                                    // For now, set status to Reindexing — tools will see this and
                                    // the LLM can call xray_reindex to complete the switch.
                                } else {
                                    // Same directory — just update mode
                                    ws.mode = handlers::WorkspaceBindingMode::ClientRoots;
                                    info!(dir = %path, "Workspace confirmed by roots/list (same dir)");
                                }
                                // Successful switch: disarm the guard so its
                                // Drop will not roll back the new state.
                                state_guard.dismiss();
                                drop(ws);
                                if !code_xray::path_eq(&path, &old_dir) {
                                    ctx.trigram_build_gate.stop_worker(false);
                                }
                            }
                    if roots.len() > 1 {
                        warn!(count = roots.len(), "Multiple roots received, using first one");
                    }
                }
            } else if let Some(error) = raw.get("error") {
                warn!(error = %error, "roots/list request failed");
            }
            return;
        }

    debug!(id = ?id, "Received response to unknown server request");
}

fn json_rpc_id_for_log(id: &Value) -> String {
    match id {
        Value::String(s) => s.clone(),
        _ => id.to_string(),
    }
}

/// Extract a human-readable message from a panic payload (as returned by
/// `std::panic::catch_unwind`). Handles the two common cases (`&'static str`
/// from `panic!("literal")` and `String` from `panic!("{}", x)`); falls back
/// to a generic marker for anything else.
fn panic_payload_to_string(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&'static str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    }
}

/// Reserved JSON-RPC id used by `handle_pending_response`'s `#[cfg(test)]`
/// panic seam. Tests send a server-initiated response with this id to drive
/// the panic-guard chain end-to-end. Never observable in release builds.
#[cfg(test)]
pub(crate) const TEST_PANIC_PENDING_RESPONSE_ID: u64 = 0xDEAD_BEEF;

/// Snapshot-and-restore guard for workspace state mutated by
/// [`handle_pending_response`]. On panic-unwind (`std::thread::panicking()`
/// returns `true`), restores the snapshot — dir, mode, status, generation,
/// and `{content,def}_ready` atomics — so the workspace cannot be left
/// half-mutated and wedged in `Reindexing` for the lifetime of the server.
/// `dismiss()` at the end of the successful mutation path commits the
/// switch so the Drop is a no-op on normal return.
struct PendingResponseStateGuard<'a> {
    ctx: &'a HandlerContext,
    dir: String,
    mode: handlers::WorkspaceBindingMode,
    status: handlers::WorkspaceStatus,
    generation: u64,
    content_ready: bool,
    def_ready: bool,
    dismissed: bool,
}

impl<'a> PendingResponseStateGuard<'a> {
    fn new(ctx: &'a HandlerContext) -> Self {
        let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
        Self {
            ctx,
            dir: ws.dir.clone(),
            mode: ws.mode,
            status: ws.status,
            generation: ws.generation,
            content_ready: ctx.content_ready.load(std::sync::atomic::Ordering::Acquire),
            def_ready: ctx.def_ready.load(std::sync::atomic::Ordering::Acquire),
            dismissed: false,
        }
    }

    fn dismiss(&mut self) {
        self.dismissed = true;
    }
}

impl Drop for PendingResponseStateGuard<'_> {
    fn drop(&mut self) {
        if self.dismissed || !std::thread::panicking() {
            return;
        }
        let mut ws = self.ctx.workspace.write().unwrap_or_else(|e| e.into_inner());
        ws.set_dir(self.dir.clone());
        ws.mode = self.mode;
        ws.status = self.status;
        ws.generation = self.generation;
        self.ctx.content_ready.store(self.content_ready, std::sync::atomic::Ordering::Release);
        self.ctx.def_ready.store(self.def_ready, std::sync::atomic::Ordering::Release);
    }
}

/// Run `handle_request` under `catch_unwind` so a handler panic returns a
/// JSON-RPC `-32603 Internal error` response instead of killing the server
/// process. The MCP event loop continues with the next request.
fn dispatch_request_with_panic_guard(
    ctx: &HandlerContext,
    method: &str,
    params: &Option<Value>,
    id: Value,
) -> Value {
    let id_for_handler = id.clone();
    let id_for_error = id.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        handle_request(ctx, method, params, id_for_handler)
    }));
    match result {
        Ok(v) => v,
        Err(payload) => {
            let panic_msg = panic_payload_to_string(payload.as_ref());
            error!(method = %method, panic = %panic_msg, "Handler panicked; returning JSON-RPC -32603");
            crate::index::log_protocol_event("handler/panic", &[
                ("id", json_rpc_id_for_log(&id_for_error)),
                ("method", method.to_string()),
                ("reason", panic_msg.clone()),
            ]);
            safe_to_value(
                JsonRpcErrorResponse::new(
                    id_for_error,
                    -32603,
                    format!("Internal error: handler panicked: {}", panic_msg),
                ),
                &Value::Null,
            )
        }
    }
}

fn initialize_capabilities(params: &Option<Value>) -> (bool, bool) {
    let has_roots = params
        .as_ref()
        .and_then(|p| p.pointer("/capabilities/roots"))
        .is_some();
    let has_list_changed = params
        .as_ref()
        .and_then(|p| p.pointer("/capabilities/roots/listChanged"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    (has_roots, has_list_changed)
}

fn xml_on_demand_available(ctx: &HandlerContext) -> bool {
    cfg!(feature = "lang-xml") && ctx.def_index.is_some()
}

fn advertised_tool_count() -> usize {
    handlers::TOOL_DEFINITION_COUNT
}

fn tool_name_for_protocol(params: &Option<Value>) -> String {
    params
        .as_ref()
        .and_then(|p| p.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("<missing>")
        .to_string()
}

fn protocol_request_event(method: &str, params: &Option<Value>, id: String) -> (&'static str, Vec<(&'static str, String)>) {
    match method {
        "initialize" => {
            let (roots, list_changed) = initialize_capabilities(params);
            ("initialize", vec![
                ("id", id),
                ("roots", roots.to_string()),
                ("listChanged", list_changed.to_string()),
            ])
        }
        "tools/list" => {
            ("tools/list", vec![("id", id)])
        }
        "tools/call" => {
            ("tools/call", vec![
                ("id", id),
                ("name", tool_name_for_protocol(params)),
            ])
        }
        "ping" => {
            ("ping", vec![("id", id)])
        }
        "notifications/initialized" => {
            ("notifications/initialized", Vec::new())
        }
        "notifications/roots/list_changed" => {
            ("notifications/roots/list_changed", Vec::new())
        }
        _ => {
            ("request", vec![
                ("id", id),
                ("method", method.to_string()),
            ])
        }
    }
}

fn log_protocol_request(method: &str, params: &Option<Value>, id: String) {
    let (event, fields) = protocol_request_event(method, params, id);
    crate::index::log_protocol_event(event, &fields);
}

fn method_for_protocol(raw: &Value) -> String {
    raw.get("method")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| raw.get("method").map(Value::to_string).unwrap_or_else(|| "<missing>".to_string()))
}

fn params_for_protocol(raw: &Value) -> Option<Value> {
    raw.get("params").cloned()
}

fn id_for_protocol(raw: &Value) -> String {
    raw.get("id")
        .map(json_rpc_id_for_log)
        .unwrap_or_else(|| "null".to_string())
}

fn log_protocol_request_from_raw(raw: &Value) {
    let method = method_for_protocol(raw);
    let params = params_for_protocol(raw);
    let id = id_for_protocol(raw);
    log_protocol_request(&method, &params, id);
}

pub fn run_server(ctx: HandlerContext) {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let stdout = io::stdout();
    let mut writer = stdout.lock();

    run_server_with_io(ctx, &mut reader, &mut writer, true);
}

fn run_server_with_io<R: BufRead, W: Write>(
    ctx: HandlerContext,
    reader: &mut R,
    writer: &mut W,
    install_signal_handler: bool,
) {
    run_server_loop(ctx, reader, writer, install_signal_handler, None);
}

pub(crate) fn run_shared_session<R: BufRead, W: Write>(
    mut ctx: HandlerContext,
    reader: &mut R,
    writer: &mut W,
    request_gate: &Mutex<()>,
) {
    ctx.policy_reminder_state = Arc::new(handlers::utils::PolicyReminderState::new());
    run_server_loop(ctx, reader, writer, false, Some(request_gate));
}

#[cfg(test)]
#[test]
fn shared_protocol_setup_does_not_wait_for_a_busy_tool_gate() {
    let gate = Arc::new(Mutex::new(()));
    let busy_tool = gate.lock().unwrap();
    let other_gate = Arc::clone(&gate);
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"capabilities\":{}}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/list\"}\n",
        );
        let mut reader = std::io::Cursor::new(input);
        let mut output = Vec::new();
        run_shared_session(HandlerContext::default(), &mut reader, &mut output, &other_gate);
        sender.send(output).unwrap();
    });
    let result = receiver.recv_timeout(std::time::Duration::from_secs(2));
    drop(busy_tool);
    worker.join().unwrap();
    let output = String::from_utf8(result.expect("protocol setup was blocked by a tool call")).unwrap();
    let replies: Vec<Value> = output.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(replies.len(), 3);
    assert!(replies.iter().all(|reply| reply.get("result").is_some()));
}

fn run_server_loop<R: BufRead, W: Write>(
    ctx: HandlerContext,
    reader: &mut R,
    mut writer: &mut W,
    install_signal_handler: bool,
    request_gate: Option<&Mutex<()>>,
) {
    let mut state = ServerState::new();

    const MAX_REQUEST_SIZE: usize = 10 * 1024 * 1024; // 10 MB

    // Set up Ctrl+C / SIGINT / SIGTERM handler for graceful shutdown
    let shutdown_flag = Arc::new(AtomicBool::new(false));
    if install_signal_handler {
        let shutdown_clone = shutdown_flag.clone();
        if let Err(e) = ctrlc::set_handler(move || {
            shutdown_clone.store(true, Ordering::SeqCst);
            eprintln!("\nReceived shutdown signal, saving indexes...");
        }) {
            warn!("Failed to set Ctrl+C handler: {}", e);
        }
    }

    info!("MCP server ready, waiting for JSON-RPC requests on stdin");

    let mut line = String::new();
    let shutdown_reason = loop {
        line.clear();
        // Use .take() to cap reading at MAX_REQUEST_SIZE + 1 bytes, preventing OOM
        // from a malicious/buggy client sending gigabytes without a newline.
        match reader.by_ref().take(MAX_REQUEST_SIZE as u64 + 1).read_line(&mut line) {
            Ok(0) => {
                crate::index::log_protocol_event("eof", &[("reason", "stdin closed".to_string())]);
                break "stdin";
            }
            Ok(_) => {
                // Check if shutdown was signaled (belt-and-suspenders for signal between reads)
                if shutdown_flag.load(Ordering::SeqCst) {
                    info!("Shutdown flag set, exiting event loop");
                    break "signal";
                }
                if line.len() > MAX_REQUEST_SIZE {
                    error!(size = line.len(), "Request too large (exceeded {} bytes), skipping", MAX_REQUEST_SIZE);
                    // Drain remaining bytes until newline to re-sync the stream.
                    // MINOR-16: cap the drain itself so a client that keeps streaming
                    // without a newline cannot make us loop forever. 64 MB is 6× the
                    // max legitimate request and still well below any realistic OOM
                    // threshold; once exceeded we give up and exit the event loop
                    // rather than risk an unbounded read.
                    const DRAIN_BYTE_CAP: usize = 64 * 1024 * 1024;
                    let mut drained: usize = 0;
                    let mut discard = String::new();
                    let exceeded = loop {
                        discard.clear();
                        match reader.by_ref().take(8192).read_line(&mut discard) {
                            Ok(0) => break false,
                            Ok(n) => {
                                drained = drained.saturating_add(n);
                                if discard.ends_with('\n') {
                                    break false;
                                }
                                if drained >= DRAIN_BYTE_CAP {
                                    break true;
                                }
                            }
                            Err(_) => break false,
                        }
                    };
                    if exceeded {
                        warn!(
                            drained_bytes = drained,
                            cap = DRAIN_BYTE_CAP,
                            "Oversized-request drain exceeded cap; terminating event loop to avoid unbounded read"
                        );
                        break "error";
                    }
                    continue;
                }
                let trimmed = line.trim().to_string();
                if trimmed.is_empty() {
                    continue;
                }

                debug!(request = %trimmed, "Incoming JSON-RPC");

                // Parse as generic Value first to route requests vs responses
                let raw: Value = match serde_json::from_str(&trimmed) {
                    Ok(v) => v,
                    Err(e) => {
                        warn!(error = %e, "Failed to parse JSON-RPC message");
                        crate::index::log_protocol_event("parse/error", &[
                            ("reason", "invalid_json".to_string()),
                        ]);
                        let err = JsonRpcErrorResponse::new(
                            Value::Null, -32700, format!("Parse error: {}", e),
                        );
                        if let Ok(resp) = serde_json::to_string(&err) {
                            let _ = writeln!(writer, "{}", resp);
                            let _ = writer.flush();
                        }
                        continue;
                    }
                };

                // Route: if has "method" → request or notification; else → response
                if raw.get("method").is_some() {
                    log_protocol_request_from_raw(&raw);
                    // Request or notification
                    let request: JsonRpcRequest = match serde_json::from_value(raw.clone()) {
                        Ok(r) => r,
                        Err(e) => {
                            warn!(error = %e, "Failed to parse JSON-RPC request structure");
                            crate::index::log_protocol_event("request/invalid", &[
                                ("id", id_for_protocol(&raw)),
                                ("method", method_for_protocol(&raw)),
                                ("reason", "invalid_request".to_string()),
                            ]);
                            continue;
                        }
                    };

                    // MINOR-4 / MINOR-25: validate JSON-RPC version. Per JSON-RPC 2.0
                    // §4, `jsonrpc` MUST be exactly "2.0"; any other value is an
                    // Invalid Request (-32600). We previously accepted any string
                    // (field parsed but not checked) which made the server violate
                    // the spec silently.
                    if request.jsonrpc != "2.0" {
                        warn!(
                            jsonrpc = %request.jsonrpc,
                            method = %request.method,
                            "Rejecting request with unsupported JSON-RPC version"
                        );
                        let reply_id = request.id.clone().unwrap_or(Value::Null);
                        crate::index::log_protocol_event("request/invalid", &[
                            ("id", json_rpc_id_for_log(&reply_id)),
                            ("method", request.method.clone()),
                            ("reason", "invalid_jsonrpc".to_string()),
                            ("jsonrpc", request.jsonrpc.clone()),
                        ]);
                        let err = JsonRpcErrorResponse::new(
                            reply_id,
                            -32600,
                            format!(
                                "Invalid Request: jsonrpc must be \"2.0\", got {:?}",
                                request.jsonrpc
                            ),
                        );
                        if let Ok(resp) = serde_json::to_string(&err) {
                            let _ = writeln!(writer, "{}", resp);
                            let _ = writer.flush();
                        }
                        continue;
                    }

                    // Handle notifications (no id)
                    if request.id.is_none() {
                        debug!(method = %request.method, "Received notification");
                        // Handle initialized notification — trigger roots/list
                        if request.method == "notifications/initialized" {
                            if state.initialize_completed { ctx.updates.start(); }
                            let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
                            let is_pinned = ws.mode == handlers::WorkspaceBindingMode::PinnedCli;
                            drop(ws);
                            if state.client_supports_roots && !is_pinned {
                                match send_request(&mut writer, &mut state, "roots/list", json!({})) {
                                    Ok(id) => {
                                        state.pending_roots_request_id = Some(id);
                                        info!(request_id = id, "Requesting roots/list from client");
                                    }
                                    Err(e) => warn!(error = %e, "Failed to send roots/list request"),
                                }
                            }
                        }
                        // Handle roots/list_changed notification
                        if request.method == "notifications/roots/list_changed" {
                            let ws = ctx.workspace.read().unwrap_or_else(|e| e.into_inner());
                            match ws.mode {
                                handlers::WorkspaceBindingMode::PinnedCli => {
                                    debug!("roots/list_changed ignored — workspace is PinnedCli");
                                }
                                handlers::WorkspaceBindingMode::ManualOverride => {
                                    info!("roots/list_changed received but workspace was manually overridden");
                                }
                                _ => {
                                    drop(ws); // release read lock
                                    if state.client_supports_roots {
                                        match send_request(&mut writer, &mut state, "roots/list", json!({})) {
                                            Ok(id) => {
                                                state.pending_roots_request_id = Some(id);
                                                info!(request_id = id, "Re-requesting roots/list after roots_changed");
                                            }
                                            Err(e) => warn!(error = %e, "Failed to send roots/list request"),
                                        }
                                    }
                                }
                            }
                        }
                        continue;
                    }

                    let id = request.id.unwrap();

                    // Special handling for initialize — parse client capabilities
                    if request.method == "initialize"
                        && request.params.is_some() {
                            let (has_roots, has_list_changed) = initialize_capabilities(&request.params);
                            state.client_supports_roots = has_roots;
                            state.client_supports_roots_list_changed = has_list_changed;
                            info!(roots = has_roots, list_changed = has_list_changed,
                                "Client capabilities parsed");
                        }

                    // After initialized notification handling is not needed here —
                    // it's handled above in the notification branch.
                    // But we need to trigger roots/list after initialize response.
                    // We do this after sending the initialize response below.

                    let response = {
                        // Serialize tools, not protocol setup: a long tool call must
                        // not block another client's initialize/recovery handshake.
                        let _request = request_gate.filter(|_| request.method == "tools/call").map(|gate| gate.lock().unwrap_or_else(|e| {
                            warn!("Recovering poisoned shared request gate");
                            e.into_inner()
                        }));
                        if let Some(message) = request_gate.and_then(|_| shared_config_error(&ctx, &request.method, &request.params)) {
                            safe_to_value(
                                JsonRpcResponse::new(id.clone(), safe_to_value(ToolCallResult::error(message), &id)),
                                &id,
                            )
                        } else {
                            dispatch_request_with_panic_guard(&ctx, &request.method, &request.params, id.clone())
                        }
                    };

                    let resp_str = match serde_json::to_string(&response) {
                        Ok(s) => s,
                        Err(ser_err) => {
                            error!(error = %ser_err, "Failed to serialize JSON-RPC response");
                            let fallback = JsonRpcErrorResponse::new(
                                id, -32603,
                                format!("Internal error: response serialization failed: {}", ser_err),
                            );
                            match serde_json::to_string(&fallback) {
                                Ok(s) => s,
                                Err(e2) => {
                                    error!(error = %e2, "Failed to serialize fallback error response, skipping");
                                    continue;
                                }
                            }
                        }
                    };
                    debug!(response = %resp_str, "Outgoing JSON-RPC");
                    if let Err(e) = writeln!(writer, "{}", resp_str) {
                        error!(error = %e, "Failed to write response to stdout, shutting down");
                        break "error";
                    }
                    if let Err(e) = writer.flush() {
                        error!(error = %e, "Failed to flush stdout, shutting down");
                        break "error";
                    }
                    if request.method == "initialize" && response.get("result").is_some() {
                        state.initialize_completed = true;
                    }
                } else if raw.get("result").is_some() || raw.get("error").is_some() {
                    // Response to a server-initiated request. Wrap in
                    // `catch_unwind` so a panic inside the response handler
                    // (e.g. workspace mutation in roots/list) cannot kill the
                    // MCP server; the dispatcher panic guard only covers
                    // `tools/call`. State is rolled back by the inner
                    // `PendingResponseStateGuard`; this catch is the outer
                    // safety net that keeps the event loop alive.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        handle_pending_response(&raw, &mut state, &ctx);
                    }));
                    if let Err(payload) = result {
                        let panic_msg = panic_payload_to_string(payload.as_ref());
                        error!(panic = %panic_msg, "Server-response handler panicked; loop continues");
                        crate::index::log_protocol_event("response/panic", &[
                            ("id", id_for_protocol(&raw)),
                            ("reason", panic_msg),
                        ]);
                    }
                } else {
                    warn!("Received message with no 'method', 'result', or 'error' field");
                    crate::index::log_protocol_event("message/invalid", &[
                        ("reason", "missing_method_result_error".to_string()),
                    ]);
                }
            }
            Err(e) => {
                error!(error = %e, "Error reading stdin");
                break "error";
            }
        }
    };

    crate::index::log_protocol_event("shutdown", &[("reason", shutdown_reason.to_string())]);
    if request_gate.is_some() {
        info!("MCP session closed; workspace backend remains available");
        return;
    }
    info!("stdin closed, saving indexes before shutdown...");
    crate::index::log_memory("shutdown: saving indexes");
    save_indexes_on_shutdown(&ctx);
    crate::index::log_memory("shutdown: complete");
    info!("Shutdown complete");
}

/// Save in-memory indexes to disk on graceful shutdown.
/// This preserves incremental watcher updates that were only held in memory.
///
/// **Skip heuristic (MINOR-17):** the original implementation skipped save
/// when `files.is_empty()` to avoid overwriting a good on-disk index with
/// an empty one when the server started and shut down before the
/// background builder finished. That guard has a false-negative: a user
/// who legitimately removed every indexed file would see the stale
/// populated index persist on disk.
///
/// The corrected heuristic gates on `content_ready` / `def_ready`
/// (Acquire load), which is the authoritative "build finished" signal.
/// If the index is not ready, the builder is either running or failed —
/// either way, the on-disk copy (if any) is more trustworthy than our
/// partial in-memory state. If it is ready, we save unconditionally
/// (including the empty case, which represents a legitimate "all files
/// removed" state).
fn shared_config_error(ctx: &HandlerContext, method: &str, params: &Option<Value>) -> Option<String> {
    if method != "tools/call" {
        return None;
    }
    let params = params.as_ref()?;
    let expected = match params.get("name")?.as_str()? {
        "xray_reindex" => ctx.server_ext.split(',').map(str::to_string).collect(),
        "xray_reindex_definitions" => handlers::effective_definition_build_extensions(ctx),
        _ => return None,
    };
    let ext = params.get("arguments")?.get("ext")?.as_array()?;
    if ext.is_empty() {
        return None;
    }
    let supplied: Option<Vec<String>> = ext.iter().map(|v| v.as_str().map(str::to_string)).collect();
    let mut supplied = supplied?;
    let mut expected: Vec<String> = expected;
    for values in [&mut supplied, &mut expected] {
        for value in values.iter_mut() {
            *value = value.trim().to_lowercase();
        }
        values.sort();
        values.dedup();
    }
    (supplied != expected).then(|| {
        "Cannot change indexed extensions on a shared workspace backend. Omit `ext` to rebuild \
         its current configuration, or restart all connections with the new --ext configuration."
            .to_string()
    })
}

pub(crate) fn save_indexes_on_shutdown(ctx: &HandlerContext) {
    use std::sync::atomic::Ordering;
    ctx.trigram_build_gate.stop_worker(true);

    // Save content index
    if !ctx.content_ready.load(Ordering::Acquire) {
        info!("Content index not ready (builder still running or failed), skipping save");
    } else {
        match ctx.index.read() {
            Ok(idx) => {
                if let Err(e) = save_content_index(&idx, &ctx.index_base) {
                    warn!(error = %e, "Failed to save content index on shutdown");
                } else {
                    info!(files = idx.live_file_count(), "Content index saved on shutdown");
                }
            }
            Err(e) => warn!(error = %e, "Failed to read content index for shutdown save"),
        }
    }

    // Save definition index
    if let Some(ref def) = ctx.def_index {
        if !ctx.def_ready.load(Ordering::Acquire) {
            info!("Definition index not ready (builder still running or failed), skipping save");
        } else {
            match def.read() {
                Ok(idx) => {
                    if let Err(e) = definitions::save_definition_index(&idx, &ctx.index_base) {
                        warn!(error = %e, "Failed to save definition index on shutdown");
                    } else {
                        info!(definitions = idx.definitions.len(), "Definition index saved on shutdown");
                    }
                }
                Err(e) => warn!(error = %e, "Failed to read definition index for shutdown save"),
            }
        }
    }
}

/// Safely serialize a value to a JSON-RPC `Value`, returning a JSON-RPC
/// internal-error response if serialization fails (instead of panicking).
fn safe_to_value<T: serde::Serialize>(v: T, id: &Value) -> Value {
    match serde_json::to_value(v) {
        Ok(val) => val,
        Err(e) => {
            error!(error = %e, "Failed to serialize value to JSON");
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32603,
                    "message": format!("Internal error: serialization failed: {}", e)
                }
            })
        }
    }
}

fn handle_request(
    ctx: &HandlerContext,
    method: &str,
    params: &Option<Value>,
    id: Value,
) -> Value {
    match method {
        "initialize" => {
            // Use ctx.def_extensions (computed once in serve.rs) to ensure
            // initialize instructions are consistent with tools/list descriptions.
            // Both must use the same def_extensions source.
            let id_for_log = json_rpc_id_for_log(&id);
            let content_ext_refs: Vec<&str> = ctx
                .server_ext
                .split(',')
                .map(str::trim)
                .filter(|ext| !ext.is_empty())
                .collect();
            let def_ext_refs: Vec<&str> = ctx.def_extensions.iter().map(|s| s.as_str()).collect();
            let result = InitializeResult::new_with_extensions_and_xml_on_demand(
                &content_ext_refs,
                &def_ext_refs,
                xml_on_demand_available(ctx),
            );
            let result_val = safe_to_value(result, &id);
            let response = safe_to_value(JsonRpcResponse::new(id, result_val), &Value::Null);
            crate::index::log_protocol_event("initialize/response", &[
                ("id", id_for_log),
                ("toolsAdvertised", advertised_tool_count().to_string()),
            ]);
            response
        }
        "tools/list" => {
            let id_for_log = json_rpc_id_for_log(&id);
            let tools = handlers::tool_definitions_with_runtime(&ctx.def_extensions, xml_on_demand_available(ctx));
            let tool_count = tools.len();
            let result = ToolsListResult { tools };
            let result_val = safe_to_value(result, &id);
            let response = safe_to_value(JsonRpcResponse::new(id, result_val), &Value::Null);
            crate::index::log_protocol_event("tools/list/response", &[
                ("id", id_for_log),
                ("tools", tool_count.to_string()),
            ]);
            response
        }
        "tools/call" => {
            let params = match params {
                Some(p) => p,
                None => {
                    let result = ToolCallResult::error("Missing params".to_string());
                    let result_val = safe_to_value(result, &id);
                    return safe_to_value(JsonRpcResponse::new(id, result_val), &Value::Null);
                }
            };

            let tool_name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or(Value::Object(serde_json::Map::new()));

            // Log request (no-op when --debug-log not passed)
            crate::index::log_request(tool_name, &serde_json::to_string(&arguments).unwrap_or_default());

            let tool_start = std::time::Instant::now();
            let notice_was_sent = ctx.updates.notice_sent.load(Ordering::Acquire);
            let result = handlers::dispatch_tool(ctx, tool_name, &arguments);

            // Log response (no-op when --debug-log not passed)
            let elapsed_ms = tool_start.elapsed().as_secs_f64() * 1000.0;
            let mut result_json = safe_to_value(&result, &id);
            if !notice_was_sent && ctx.updates.notice_sent.load(Ordering::Acquire) {
                super::updates::add_notice_meta(&mut result_json);
            }
            let response_str = serde_json::to_string(&result_json).unwrap_or_default();
            let response_bytes = response_str.len();
            crate::index::log_response(tool_name, elapsed_ms, response_bytes, &response_str);

            safe_to_value(JsonRpcResponse::new(id, result_json), &Value::Null)
        }
        "ping" => {
            safe_to_value(JsonRpcResponse::new(id, json!({})), &Value::Null)
        }
        #[cfg(test)]
        "$test/panic" => {
            panic!("test panic from $test/panic method");
        }
        _ => {
            safe_to_value(JsonRpcErrorResponse::new(
                id,
                -32601,
                format!("Method not found: {}", method),
            ), &Value::Null)
        }
    }
}


#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
