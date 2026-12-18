use std::collections::HashMap;
use std::io::{PipeReader, PipeWriter};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use lsp_types::{
    Diagnostic, GotoDefinitionResponse, Location, LocationLink, Position, PublishDiagnosticsParams,
    Range,
};
use lumen_lsp::transport::{read_message, write_message};
use lumen_lsp::{
    ClientState, DiagnosticItem, DiagnosticSeverity, LocationTarget, LspClient, LspEvent,
    LspServerConfig, PositionEncoding, normalize_path, path_to_uri,
};
use serde_json::{Value, json};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "lumen_lsp_int_{prefix}_{}_{}",
            std::process::id(),
            id
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self { path: normalize_path(&dir) }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write_file(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.path.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, content).unwrap();
        normalize_path(&p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[derive(Debug, Clone)]
struct RecordedMsg {
    val: Value,
    received_at: Instant,
}

struct MockServer {
    read: PipeReader,
    write: PipeWriter,
}

impl MockServer {
    fn read_next(&mut self) -> Option<Value> {
        read_message(&mut self.read)
            .unwrap()
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
    }

    fn send(&mut self, val: &Value) {
        let bytes = serde_json::to_vec(val).unwrap();
        write_message(&mut self.write, &bytes).unwrap();
    }

    fn send_result(&mut self, id: &Value, result: Value) {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }));
    }

    fn send_error(&mut self, id: &Value, code: i64, message: &str) {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message,
            }
        }));
    }

    fn send_request(&mut self, id: u64, method: &str, params: Value) {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }));
    }

    fn send_notification(&mut self, method: &str, params: Value) {
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }));
    }
}

fn spawn_client_with_mock<F>(
    workspace: &Path,
    server_fn: F,
) -> (LspClient, mpsc::Receiver<LspEvent>, JoinHandle<()>)
where
    F: FnOnce(MockServer) + Send + 'static,
{
    let (client_read, server_write) = std::io::pipe().unwrap();
    let (server_read, client_write) = std::io::pipe().unwrap();

    let server_handle = thread::spawn(move || {
        server_fn(MockServer {
            read: server_read,
            write: server_write,
        });
    });

    let (ev_tx, ev_rx) = mpsc::channel();
    let mut client = LspClient::new();
    client
        .start_with_io(workspace, client_read, client_write, move |ev| {
            let _ = ev_tx.send(ev);
        })
        .unwrap();

    (client, ev_rx, server_handle)
}

fn recv_event(ev_rx: &mpsc::Receiver<LspEvent>) -> LspEvent {
    ev_rx
        .recv_timeout(Duration::from_secs(3))
        .expect("timed out waiting for LspEvent")
}

fn recv_until<T>(
    rx: &mpsc::Receiver<LspEvent>,
    mut pred: impl FnMut(&LspEvent) -> Option<T>,
) -> T {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let ev = rx
            .recv_timeout(remaining)
            .expect("timed out waiting for matching LspEvent");
        if let Some(found) = pred(&ev) {
            return found;
        }
    }
}

fn build_init_result(encoding: Option<&str>) -> Value {
    let mut caps = json!({
        "textDocumentSync": 1,
        "definitionProvider": true,
        "hoverProvider": true
    });
    if let Some(enc) = encoding {
        caps["positionEncoding"] = json!(enc);
    }
    json!({ "capabilities": caps })
}

#[test]
fn handshake_negotiates_position_encodings_and_server_capabilities() {
    let cases = [
        (Some("utf-32"), PositionEncoding::Utf32),
        (Some("utf-8"), PositionEncoding::Utf8),
        (Some("utf-16"), PositionEncoding::Utf16),
        (None, PositionEncoding::Utf16),
    ];

    for (server_enc, expected_enc) in cases {
        let dir = TempDir::new("handshake");
        let expected_ws_uri = path_to_uri(dir.path()).unwrap();
        let server_enc_owned = server_enc.map(str::to_string);

        let (init_tx, init_rx) = mpsc::channel::<Value>();
        let (initialized_tx, initialized_rx) = mpsc::channel::<Value>();

        let (mut client, ev_rx, server_handle) =
            spawn_client_with_mock(dir.path(), move |mut srv| {
                let init_req = srv.read_next().unwrap();
                let _ = init_tx.send(init_req.clone());
                srv.send_result(
                    &init_req["id"],
                    build_init_result(server_enc_owned.as_deref()),
                );

                while let Some(msg) = srv.read_next() {
                    match msg.get("method").and_then(|m| m.as_str()) {
                        Some("initialized") => {
                            let _ = initialized_tx.send(msg);
                        }
                        Some("shutdown") => {
                            srv.send_result(&msg["id"], Value::Null);
                        }
                        Some("exit") => break,
                        _ => {}
                    }
                }
            });

        let init_req = init_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(init_req["jsonrpc"], "2.0");
        assert_eq!(init_req["method"], "initialize");
        assert!(init_req["id"].as_u64().is_some());
        assert_eq!(
            init_req["params"]["processId"].as_u64(),
            Some(u64::from(std::process::id()))
        );
        assert_eq!(
            init_req["params"]["rootUri"].as_str(),
            Some(expected_ws_uri.as_str())
        );
        assert_eq!(
            init_req["params"]["workspaceFolders"][0]["uri"].as_str(),
            Some(expected_ws_uri.as_str())
        );
        let advertised = init_req["params"]["capabilities"]["general"]["positionEncodings"]
            .as_array()
            .unwrap();
        assert_eq!(advertised, &vec![json!("utf-32"), json!("utf-8"), json!("utf-16")]);
        assert_eq!(
            init_req["params"]["capabilities"]["textDocument"]["synchronization"]["didSave"],
            json!(true)
        );
        assert_eq!(
            init_req["params"]["capabilities"]["textDocument"]["definition"]["linkSupport"],
            json!(true)
        );

        let ev = recv_event(&ev_rx);
        assert_eq!(
            ev,
            LspEvent::Initialized {
                position_encoding: expected_enc
            }
        );
        assert_eq!(client.state(), ClientState::Ready);
        assert_eq!(client.position_encoding(), expected_enc);

        let caps = client
            .server_capabilities()
            .expect("server_capabilities must be populated after Initialized");
        assert!(caps.definition_provider.is_some());
        assert!(caps.hover_provider.is_some());

        let initialized_notif = initialized_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(initialized_notif["method"], "initialized");
        assert!(initialized_notif.get("id").is_none());

        client.shutdown();
        assert_eq!(client.state(), ClientState::Disconnected);
        assert!(client.server_capabilities().is_none());
        assert_eq!(recv_event(&ev_rx), LspEvent::Exited { clean: true });

        server_handle.join().unwrap();
    }
}

#[test]
fn server_to_client_requests_answered_without_stalling_coordinator() {
    let dir = TempDir::new("srv_reqs");
    let file = dir.write_file("src/lib.rs", "pub fn answer() -> i32 { 42 }\n");
    let file_uri = path_to_uri(&file).unwrap();

    let (msg_tx, msg_rx) = mpsc::channel::<Value>();
    let (mut client, ev_rx, server_handle) = spawn_client_with_mock(dir.path(), move |mut srv| {
        let init_req = srv.read_next().unwrap();
        srv.send_result(&init_req["id"], build_init_result(Some("utf-32")));

        let mut sent_reqs = false;
        while let Some(msg) = srv.read_next() {
            let _ = msg_tx.send(msg.clone());
            match msg.get("method").and_then(|m| m.as_str()) {
                Some("initialized") if !sent_reqs => {
                    sent_reqs = true;
                    // Multi-item workspace/configuration
                    srv.send_request(
                        501,
                        "workspace/configuration",
                        json!({ "items": [{ "section": "rust-analyzer" }, { "section": "files" }] }),
                    );
                    // Empty items workspace/configuration -> expects [null]
                    srv.send_request(502, "workspace/configuration", json!({ "items": [] }));
                    // client/registerCapability -> expects null
                    srv.send_request(
                        503,
                        "client/registerCapability",
                        json!({ "registrations": [{ "id": "watch", "method": "workspace/didChangeWatchedFiles" }] }),
                    );
                    // Arbitrary server request -> expects null
                    srv.send_request(
                        504,
                        "window/workDoneProgress/create",
                        json!({ "token": "ra-init" }),
                    );
                }
                Some("textDocument/definition") => {
                    let loc = Location::new(
                        file_uri.clone(),
                        Range::new(Position::new(0, 7), Position::new(0, 13)),
                    );
                    srv.send_result(
                        &msg["id"],
                        serde_json::to_value(GotoDefinitionResponse::Scalar(loc)).unwrap(),
                    );
                }
                Some("shutdown") => {
                    srv.send_result(&msg["id"], Value::Null);
                }
                Some("exit") => break,
                _ => {}
            }
        }
    });

    assert_eq!(
        recv_event(&ev_rx),
        LspEvent::Initialized {
            position_encoding: PositionEncoding::Utf32
        }
    );

    client.did_open(&file, "rust", "pub fn answer() -> i32 { 42 }\n");
    let def_id = client.request_definition(&file, 0, 7).unwrap();
    let target = recv_until(&ev_rx, |ev| match ev {
        LspEvent::DefinitionResult { request_id, target } if *request_id == def_id => {
            Some(target.clone())
        }
        _ => None,
    });
    assert_eq!(
        target,
        Some(LocationTarget {
            path: file.clone(),
            line: 0,
            col: 7,
        })
    );

    client.shutdown();
    server_handle.join().unwrap();

    let recorded: Vec<Value> = msg_rx.try_iter().collect();
    let reply_for = |id: i64| -> Value {
        recorded
            .iter()
            .find(|v| v.get("id").and_then(|x| x.as_i64()) == Some(id) && v.get("method").is_none())
            .unwrap_or_else(|| panic!("missing response for server request id {id}"))
            .clone()
    };

    assert_eq!(reply_for(501)["result"], json!([null, null]));
    assert_eq!(reply_for(502)["result"], json!([null]));
    assert_eq!(reply_for(503)["result"], Value::Null);
    assert_eq!(reply_for(504)["result"], Value::Null);
}

#[test]
fn did_change_debounces_burst_flushes_on_save_and_definition_and_discards_on_close() {
    let dir = TempDir::new("debounce");
    let file = dir.write_file("src/main.rs", "fn main() {}\n");
    let file_uri = path_to_uri(&file).unwrap();

    let (msg_tx, msg_rx) = mpsc::channel::<RecordedMsg>();
    let (changed_tx, changed_rx) = mpsc::channel::<()>();

    let (mut client, ev_rx, server_handle) = spawn_client_with_mock(dir.path(), move |mut srv| {
        let init_req = srv.read_next().unwrap();
        srv.send_result(&init_req["id"], build_init_result(Some("utf-16")));

        while let Some(msg) = srv.read_next() {
            let method = msg
                .get("method")
                .and_then(|m| m.as_str())
                .map(str::to_string);
            let _ = msg_tx.send(RecordedMsg {
                val: msg.clone(),
                received_at: Instant::now(),
            });
            match method.as_deref() {
                Some("textDocument/didChange") => {
                    let _ = changed_tx.send(());
                }
                Some("textDocument/definition") => {
                    let loc = Location::new(
                        file_uri.clone(),
                        Range::new(Position::new(0, 0), Position::new(0, 2)),
                    );
                    srv.send_result(
                        &msg["id"],
                        serde_json::to_value(GotoDefinitionResponse::Scalar(loc)).unwrap(),
                    );
                }
                Some("shutdown") => {
                    srv.send_result(&msg["id"], Value::Null);
                }
                Some("exit") => break,
                _ => {}
            }
        }
    });

    // Queue did_open BEFORE Initialized completes to also verify deferred queue delivery.
    client.did_open(&file, "rust", "fn main() {}\n");
    assert_eq!(
        recv_event(&ev_rx),
        LspEvent::Initialized {
            position_encoding: PositionEncoding::Utf16
        }
    );

    // 1) Rapid burst of edits spaced < 200ms resets the sliding debounce timer.
    client.did_change(&file, "fn main() { let a = 1; }\n");
    thread::sleep(Duration::from_millis(45));
    client.did_change(&file, "fn main() { let a = 2; }\n");
    thread::sleep(Duration::from_millis(45));
    let last_edit_at = Instant::now();
    client.did_change(&file, "fn main() { let a = 3; }\n");

    // Must NOT flush early (within 100ms of last edit).
    assert!(
        changed_rx.recv_timeout(Duration::from_millis(100)).is_err(),
        "didChange flushed before 200ms debounce window elapsed"
    );

    // Should flush shortly after the remaining ~100ms.
    changed_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("coalesced didChange was never sent");

    // 2) Pending didChange must flush immediately before didSave.
    client.did_change(&file, "fn main() { let saved = true; }\n");
    client.did_save(&file, Some("fn main() { let saved = true; }\n"));
    changed_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("did_save did not flush pending didChange");

    // 3) Pending didChange with multi-byte text must flush immediately before request_definition
    //    and be used for UTF-16 column conversion on the outgoing definition request.
    let updated_for_def = "let x = \"🦀\"; let y = x;\n";
    let y_byte_idx = updated_for_def.find('y').unwrap();
    let y_char_col = updated_for_def[..y_byte_idx].chars().count();
    let expected_utf16_col: u64 = updated_for_def[..y_byte_idx]
        .chars()
        .map(|c| c.len_utf16() as u64)
        .sum();
    assert_ne!(y_char_col as u64, expected_utf16_col);

    client.did_change(&file, updated_for_def);
    let def_id = client.request_definition(&file, 0, y_char_col).unwrap();
    changed_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("request_definition did not flush pending didChange");
    recv_until(&ev_rx, |ev| match ev {
        LspEvent::DefinitionResult { request_id, .. } if *request_id == def_id => Some(()),
        _ => None,
    });

    // 4) Pending didChange followed immediately by did_close must discard stale edit (no didChange sent).
    client.did_change(&file, "stale edit before close\n");
    client.did_close(&file);
    // Wait longer than the 200ms debounce window to confirm no stale didChange fires.
    assert!(
        changed_rx.recv_timeout(Duration::from_millis(280)).is_err(),
        "did_close flushed stale pending didChange instead of discarding it"
    );

    client.shutdown();
    server_handle.join().unwrap();

    let recorded: Vec<RecordedMsg> = msg_rx.try_iter().collect();
    let methods: Vec<(&str, usize)> = recorded
        .iter()
        .enumerate()
        .filter_map(|(i, m)| m.val["method"].as_str().map(|s| (s, i)))
        .collect();

    let did_changes: Vec<&RecordedMsg> = recorded
        .iter()
        .filter(|m| m.val["method"] == "textDocument/didChange")
        .collect();
    assert_eq!(did_changes.len(), 3, "expected exactly 3 didChange messages");

    // Burst coalesced into version 2 with final text, after >=150ms from last_edit_at.
    assert_eq!(did_changes[0].val["params"]["textDocument"]["version"], 2);
    assert_eq!(
        did_changes[0].val["params"]["contentChanges"][0]["text"],
        "fn main() { let a = 3; }\n"
    );
    assert!(
        did_changes[0].received_at.duration_since(last_edit_at) >= Duration::from_millis(150),
        "debounced didChange arrived too early"
    );

    // Flushed by did_save -> version 3
    assert_eq!(did_changes[1].val["params"]["textDocument"]["version"], 3);
    assert_eq!(
        did_changes[1].val["params"]["contentChanges"][0]["text"],
        "fn main() { let saved = true; }\n"
    );

    // Flushed by request_definition -> version 4
    assert_eq!(did_changes[2].val["params"]["textDocument"]["version"], 4);
    assert_eq!(
        did_changes[2].val["params"]["contentChanges"][0]["text"],
        updated_for_def
    );

    // Verify ordering: didChange(v3) before didSave, didChange(v4) before definition, didClose present.
    let idx_of = |method: &str, nth: usize| -> usize {
        methods
            .iter()
            .filter(|(m, _)| *m == method)
            .nth(nth)
            .unwrap()
            .1
    };
    assert!(idx_of("textDocument/didOpen", 0) < idx_of("textDocument/didChange", 0));
    assert!(idx_of("textDocument/didChange", 1) < idx_of("textDocument/didSave", 0));
    assert!(idx_of("textDocument/didChange", 2) < idx_of("textDocument/definition", 0));
    assert!(idx_of("textDocument/didChange", 2) < idx_of("textDocument/didClose", 0));

    let def_req = &recorded[idx_of("textDocument/definition", 0)].val;
    assert_eq!(def_req["params"]["position"]["line"], 0);
    assert_eq!(def_req["params"]["position"]["character"], expected_utf16_col);
}

#[test]
fn publish_diagnostics_converts_columns_for_dirty_buffers_and_disk_files_across_encodings() {
    // Line 0: "aé🦀中z"
    // char indices:  0:'a', 1:'é', 2:'🦀', 3:'中', 4:'z'
    // UTF-16 units:  0:'a'(1), 1:'é'(1), 2..4:'🦀'(2), 4:'中'(1), 5:'z'(1)  => "中z" is 4..6
    // UTF-8 bytes:   0:'a'(1), 1..3:'é'(2), 3..7:'🦀'(4), 7..10:'中'(3), 10:'z'(1) => "中z" is 7..11
    // UTF-32 units:  "中z" is 3..5
    let rich_text = "aé🦀中z\nsecond line\n";
    let cases = [
        ("utf-16", PositionEncoding::Utf16, 4u32, 6u32),
        ("utf-8", PositionEncoding::Utf8, 7u32, 11u32),
        ("utf-32", PositionEncoding::Utf32, 3u32, 5u32),
    ];

    for (enc_name, expected_enc, lsp_start, lsp_end) in cases {
        let dir = TempDir::new("diag_enc");
        // Dirty buffer has stale ASCII on disk, rich UTF-8/UTF-16 in memory.
        let dirty_file = dir.write_file("src/dirty.rs", "stale ascii text on disk\n");
        let dirty_uri = path_to_uri(&dirty_file).unwrap();
        // Disk-only file is NOT opened via did_open, so client must read from disk.
        let disk_file = dir.write_file("src/disk_only.rs", rich_text);
        let disk_uri = path_to_uri(&disk_file).unwrap();

        let (trigger_tx, trigger_rx) = mpsc::channel::<u8>();

        let (mut client, ev_rx, server_handle) =
            spawn_client_with_mock(dir.path(), move |mut srv| {
                let init_req = srv.read_next().unwrap();
                srv.send_result(&init_req["id"], build_init_result(Some(enc_name)));

                while let Some(msg) = srv.read_next() {
                    match msg.get("method").and_then(|m| m.as_str()) {
                        Some("textDocument/didChange") => {
                            // Emit multi-severity + multi-line diagnostics for dirty buffer
                            let params = PublishDiagnosticsParams {
                                uri: dirty_uri.clone(),
                                diagnostics: vec![
                                    Diagnostic {
                                        range: Range::new(
                                            Position::new(0, lsp_start),
                                            Position::new(0, lsp_end),
                                        ),
                                        severity: Some(lsp_types::DiagnosticSeverity::ERROR),
                                        message: "dirty error".to_string(),
                                        ..Default::default()
                                    },
                                    Diagnostic {
                                        range: Range::new(
                                            Position::new(0, 0),
                                            Position::new(1, 3),
                                        ),
                                        severity: None, // defaults to Warning
                                        message: "multiline default warn".to_string(),
                                        ..Default::default()
                                    },
                                    Diagnostic {
                                        range: Range::new(
                                            Position::new(1, 0),
                                            Position::new(1, 6),
                                        ),
                                        severity: Some(lsp_types::DiagnosticSeverity::INFORMATION),
                                        message: "info msg".to_string(),
                                        ..Default::default()
                                    },
                                    Diagnostic {
                                        range: Range::new(
                                            Position::new(1, 7),
                                            Position::new(1, 11),
                                        ),
                                        severity: Some(lsp_types::DiagnosticSeverity::HINT),
                                        message: "hint msg".to_string(),
                                        ..Default::default()
                                    },
                                ],
                                version: None,
                            };
                            srv.send_notification(
                                "textDocument/publishDiagnostics",
                                serde_json::to_value(params).unwrap(),
                            );
                        }
                        Some("textDocument/didSave") => {
                            let step = trigger_rx.try_recv().unwrap_or(0);
                            if step == 1 {
                                // Publish diagnostic on disk-only file
                                let params = PublishDiagnosticsParams {
                                    uri: disk_uri.clone(),
                                    diagnostics: vec![Diagnostic {
                                        range: Range::new(
                                            Position::new(0, lsp_start),
                                            Position::new(0, lsp_end),
                                        ),
                                        severity: Some(lsp_types::DiagnosticSeverity::WARNING),
                                        message: "disk warn".to_string(),
                                        ..Default::default()
                                    }],
                                    version: None,
                                };
                                srv.send_notification(
                                    "textDocument/publishDiagnostics",
                                    serde_json::to_value(params).unwrap(),
                                );
                            } else if step == 2 {
                                // Clear diagnostics for dirty file
                                let params = PublishDiagnosticsParams {
                                    uri: dirty_uri.clone(),
                                    diagnostics: vec![],
                                    version: None,
                                };
                                srv.send_notification(
                                    "textDocument/publishDiagnostics",
                                    serde_json::to_value(params).unwrap(),
                                );
                            }
                        }
                        Some("shutdown") => {
                            srv.send_result(&msg["id"], Value::Null);
                        }
                        Some("exit") => break,
                        _ => {}
                    }
                }
            });

        assert_eq!(
            recv_event(&ev_rx),
            LspEvent::Initialized {
                position_encoding: expected_enc
            }
        );

        client.did_open(&dirty_file, "rust", "initial\n");
        client.did_change(&dirty_file, rich_text);

        let (diag_path, items) = recv_until(&ev_rx, |ev| match ev {
            LspEvent::Diagnostics { path, diagnostics } => {
                Some((path.clone(), diagnostics.clone()))
            }
            _ => None,
        });
        assert_eq!(diag_path, dirty_file);
        assert_eq!(
            items,
            vec![
                DiagnosticItem {
                    line: 0,
                    col_start: 3,
                    col_end: 5,
                    severity: DiagnosticSeverity::Error,
                    message: "dirty error".to_string(),
                },
                DiagnosticItem {
                    line: 0,
                    col_start: 0,
                    col_end: usize::MAX,
                    severity: DiagnosticSeverity::Warning,
                    message: "multiline default warn".to_string(),
                },
                DiagnosticItem {
                    line: 1,
                    col_start: 0,
                    col_end: 6,
                    severity: DiagnosticSeverity::Info,
                    message: "info msg".to_string(),
                },
                DiagnosticItem {
                    line: 1,
                    col_start: 7,
                    col_end: 11,
                    severity: DiagnosticSeverity::Hint,
                    message: "hint msg".to_string(),
                },
            ]
        );

        // Trigger disk-only diagnostic via a didSave signal
        trigger_tx.send(1).unwrap();
        client.did_save(&dirty_file, None);
        let (disk_diag_path, disk_items) = recv_until(&ev_rx, |ev| match ev {
            LspEvent::Diagnostics { path, diagnostics } => {
                Some((path.clone(), diagnostics.clone()))
            }
            _ => None,
        });
        assert_eq!(disk_diag_path, disk_file);
        assert_eq!(
            disk_items,
            vec![DiagnosticItem {
                line: 0,
                col_start: 3,
                col_end: 5,
                severity: DiagnosticSeverity::Warning,
                message: "disk warn".to_string(),
            }]
        );

        // Trigger empty diagnostics clear
        trigger_tx.send(2).unwrap();
        client.did_save(&dirty_file, None);
        let (cleared_path, cleared_items) = recv_until(&ev_rx, |ev| match ev {
            LspEvent::Diagnostics { path, diagnostics } => {
                Some((path.clone(), diagnostics.clone()))
            }
            _ => None,
        });
        assert_eq!(cleared_path, dirty_file);
        assert!(cleared_items.is_empty());

        client.shutdown();
        server_handle.join().unwrap();
    }
}

#[test]
fn out_of_order_definition_requests_correlate_all_variants_and_errors() {
    let dir = TempDir::new("defs");
    let src_file = dir.write_file("src/caller.rs", "fn caller() { target(); }\n");
    let unopened_file = dir.write_file("src/unopened.rs", "fn other() {}\n");
    // Target file has multi-byte UTF-8 / surrogate pair before column 3 ('中') -> UTF-16 col 4
    let target_file = dir.write_file("src/target.rs", "aé🦀中 fn target() {}\n");
    let target_uri = path_to_uri(&target_file).unwrap();

    let (seen_open_tx, seen_open_rx) = mpsc::channel::<String>();

    let (mut client, ev_rx, server_handle) = spawn_client_with_mock(dir.path(), move |mut srv| {
        let init_req = srv.read_next().unwrap();
        srv.send_result(&init_req["id"], build_init_result(Some("utf-16")));

        let mut def_ids: Vec<Value> = Vec::new();
        while let Some(msg) = srv.read_next() {
            match msg.get("method").and_then(|m| m.as_str()) {
                Some("textDocument/didOpen") => {
                    if let Some(uri) = msg["params"]["textDocument"]["uri"].as_str() {
                        let _ = seen_open_tx.send(uri.to_string());
                    }
                }
                Some("textDocument/definition") => {
                    def_ids.push(msg["id"].clone());
                    if def_ids.len() == 5 {
                        // Reply deliberately out of order: [4], [2], [0], [3], [1]
                        // Request 5 (index 4): JSON-RPC error -> target: None, ClientState stays Ready
                        srv.send_error(&def_ids[4], -32801, "content modified");

                        // Request 3 (index 2): LocationLink (uses target_selection_range.start)
                        let link = GotoDefinitionResponse::Link(vec![LocationLink {
                            origin_selection_range: None,
                            target_uri: target_uri.clone(),
                            target_range: Range::new(Position::new(0, 0), Position::new(0, 20)),
                            target_selection_range: Range::new(
                                Position::new(0, 4), // UTF-16 col 4 == char col 3 ('中')
                                Position::new(0, 5),
                            ),
                        }]);
                        srv.send_result(&def_ids[2], serde_json::to_value(link).unwrap());

                        // Request 1 (index 0): Scalar Location
                        let scalar = GotoDefinitionResponse::Scalar(Location::new(
                            target_uri.clone(),
                            Range::new(Position::new(0, 2), Position::new(0, 4)), // UTF-16 col 2 == char col 2 ('🦀')
                        ));
                        srv.send_result(&def_ids[0], serde_json::to_value(scalar).unwrap());

                        // Request 4 (index 3): JSON null -> target: None
                        srv.send_result(&def_ids[3], Value::Null);

                        // Request 2 (index 1): Array of Locations (picks first)
                        let arr = GotoDefinitionResponse::Array(vec![
                            Location::new(
                                target_uri.clone(),
                                Range::new(Position::new(0, 1), Position::new(0, 2)), // UTF-16 col 1 == char col 1 ('é')
                            ),
                            Location::new(
                                target_uri.clone(),
                                Range::new(Position::new(0, 8), Position::new(0, 14)),
                            ),
                        ]);
                        srv.send_result(&def_ids[1], serde_json::to_value(arr).unwrap());
                    }
                }
                Some("shutdown") => {
                    srv.send_result(&msg["id"], Value::Null);
                }
                Some("exit") => break,
                _ => {}
            }
        }
    });

    assert_eq!(
        recv_event(&ev_rx),
        LspEvent::Initialized {
            position_encoding: PositionEncoding::Utf16
        }
    );

    client.did_open(&src_file, "rust", "fn caller() { target(); }\n");

    let id1 = client.request_definition(&src_file, 0, 14).unwrap();
    let id2 = client.request_definition(&src_file, 0, 15).unwrap();
    let id3 = client.request_definition(&src_file, 0, 16).unwrap();
    let id4 = client.request_definition(&src_file, 0, 17).unwrap();
    // 5th request on a file NOT yet opened -> must auto-send didOpen before definition
    let id5 = client.request_definition(&unopened_file, 0, 3).unwrap();

    let mut results: HashMap<u64, Option<LocationTarget>> = HashMap::new();
    while results.len() < 5 {
        match recv_event(&ev_rx) {
            LspEvent::DefinitionResult { request_id, target } => {
                results.insert(request_id, target);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    assert_eq!(client.state(), ClientState::Ready);
    assert_eq!(
        results[&id1],
        Some(LocationTarget {
            path: target_file.clone(),
            line: 0,
            col: 2,
        })
    );
    assert_eq!(
        results[&id2],
        Some(LocationTarget {
            path: target_file.clone(),
            line: 0,
            col: 1,
        })
    );
    assert_eq!(
        results[&id3],
        Some(LocationTarget {
            path: target_file,
            line: 0,
            col: 3,
        })
    );
    assert_eq!(results[&id4], None);
    assert_eq!(results[&id5], None);

    client.shutdown();
    server_handle.join().unwrap();

    let opened_uris: Vec<String> = seen_open_rx.try_iter().collect();
    assert_eq!(opened_uris.len(), 2);
    assert_eq!(opened_uris[1], path_to_uri(&unopened_file).unwrap().as_str());
}

#[test]
fn initialize_error_and_unexpected_server_disconnect_transition_states() {
    // Case A: initialize JSON-RPC error -> ClientState::Error + LspEvent::Error
    {
        let dir = TempDir::new("init_err");
        let file = dir.write_file("src/lib.rs", "fn main() {}\n");

        let (mut client, ev_rx, server_handle) =
            spawn_client_with_mock(dir.path(), |mut srv| {
                let init_req = srv.read_next().unwrap();
                srv.send_error(&init_req["id"], -32600, "workspace rejected");
                while let Some(msg) = srv.read_next() {
                    if msg.get("method").and_then(|m| m.as_str()) == Some("shutdown") {
                        srv.send_result(&msg["id"], Value::Null);
                    } else if msg.get("method").and_then(|m| m.as_str()) == Some("exit") {
                        break;
                    }
                }
            });

        assert_eq!(
            recv_event(&ev_rx),
            LspEvent::Error {
                message: "workspace rejected".to_string(),
            }
        );
        assert_eq!(client.state(), ClientState::Error);
        assert!(client.server_capabilities().is_none());
        assert_eq!(client.request_definition(&file, 0, 0), None);

        client.shutdown();
        assert_eq!(client.state(), ClientState::Disconnected);
        server_handle.join().unwrap();
    }

    // Case B: server abruptly drops stdout after initialization -> Exited { clean: false }
    {
        let dir = TempDir::new("abrupt_eof");
        let (client, ev_rx, server_handle) =
            spawn_client_with_mock(dir.path(), |mut srv| {
                let init_req = srv.read_next().unwrap();
                srv.send_result(&init_req["id"], build_init_result(Some("utf-16")));
                let _ = srv.read_next(); // initialized
                // Drop MockServer without waiting for shutdown -> EOF on client reader
            });

        assert_eq!(
            recv_event(&ev_rx),
            LspEvent::Initialized {
                position_encoding: PositionEncoding::Utf16
            }
        );
        assert_eq!(recv_event(&ev_rx), LspEvent::Exited { clean: false });
        assert_eq!(client.state(), ClientState::Disconnected);
        server_handle.join().unwrap();
    }

    // Case C: server sends invalid JSON frame -> LspEvent::Error + ClientState::Error + Exited { clean: false }
    {
        let dir = TempDir::new("bad_json");
        let (mut client, ev_rx, server_handle) =
            spawn_client_with_mock(dir.path(), |mut srv| {
                let init_req = srv.read_next().unwrap();
                srv.send_result(&init_req["id"], build_init_result(Some("utf-16")));
                let _ = srv.read_next(); // initialized
                write_message(&mut srv.write, b"{not valid json").unwrap();
            });

        assert_eq!(
            recv_event(&ev_rx),
            LspEvent::Initialized {
                position_encoding: PositionEncoding::Utf16
            }
        );
        let err_msg = recv_until(&ev_rx, |ev| match ev {
            LspEvent::Error { message } => Some(message.clone()),
            _ => None,
        });
        assert!(!err_msg.is_empty());
        assert_eq!(recv_event(&ev_rx), LspEvent::Exited { clean: false });
        assert_eq!(client.state(), ClientState::Error);
        client.shutdown();
        server_handle.join().unwrap();
    }
}

fn wait_for_pid_file(pid_file: &Path) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(content) = std::fs::read_to_string(pid_file) {
            if content.ends_with('\n') {
                if let Ok(pid) = content.trim().parse::<u32>() {
                    return pid;
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for child PID file at {}",
            pid_file.display()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn assert_pid_gone(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(2);
    let proc_stat = PathBuf::from(format!("/proc/{pid}/stat"));
    loop {
        if !proc_stat.exists() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "child process {pid} still exists (orphan or zombie) after shutdown/drop"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn real_child_process_lifecycle_shutdown_drop_and_missing_binary() {
    let dir = TempDir::new("child_proc");

    // 1) Missing binary -> returns Err and sets ClientState::Error
    let mut missing_client = LspClient::new();
    let err = missing_client
        .start(
            dir.path(),
            LspServerConfig {
                program: "nonexistent-lumen-lsp-bin".to_string(),
                args: Vec::new(),
            },
            |_| {},
        )
        .unwrap_err();
    assert!(!err.0.is_empty());
    assert_eq!(missing_client.state(), ClientState::Error);

    // 2) Lingering child killed cleanly on explicit shutdown()
    let pid_file_1 = dir.path().join("child1.pid");
    let script_1 = format!("echo $$ > '{}'; exec sleep 60", pid_file_1.display());
    let (ev_tx, ev_rx) = mpsc::channel();
    let mut client1 = LspClient::new();
    client1
        .start(
            dir.path(),
            LspServerConfig {
                program: "/bin/sh".to_string(),
                args: vec!["-c".to_string(), script_1],
            },
            move |ev| {
                let _ = ev_tx.send(ev);
            },
        )
        .unwrap();

    let pid1 = wait_for_pid_file(&pid_file_1);
    client1.shutdown();
    assert_eq!(client1.state(), ClientState::Disconnected);
    assert_pid_gone(pid1);

    // Unresponsive child didn't answer shutdown, so Exited { clean: false }
    let exited_ev = recv_until(&ev_rx, |ev| match ev {
        LspEvent::Exited { clean } => Some(*clean),
        _ => None,
    });
    assert!(!exited_ev);

    // 3) Lingering child killed cleanly on Drop without explicit shutdown()
    let pid_file_2 = dir.path().join("child2.pid");
    let script_2 = format!("echo $$ > '{}'; exec sleep 60", pid_file_2.display());
    let pid2 = {
        let mut client2 = LspClient::new();
        client2
            .start(
                dir.path(),
                LspServerConfig {
                    program: "/bin/sh".to_string(),
                    args: vec!["-c".to_string(), script_2],
                },
                |_| {},
            )
            .unwrap();
        wait_for_pid_file(&pid_file_2)
    };
    assert_pid_gone(pid2);
}
