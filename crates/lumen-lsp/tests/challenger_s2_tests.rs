use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use lumen_core::diagnostics::{DiagnosticSeverityFilter, DiagnosticStore};
use lumen_core::semantic_tokens::{merge_semantic_tokens, merge_semantic_tokens_for_line};
use lumen_core::{
    DiagnosticItem, DiagnosticSeverity, Document, HighlightKind, Language, SemanticTokenLegend,
    SemanticTokenSpan, SyntaxHighlighter, normalize_path,
};
use lumen_lsp::{
    ClientState, LspClient, LspEvent, PositionEncoding, decode_semantic_tokens_data,
    parse_call_hierarchy_incoming_value, parse_call_hierarchy_outgoing_value,
    parse_call_hierarchy_prepare_value, parse_document_highlights_response_value,
    parse_inlay_hints_response_value, parse_locations_value, parse_organize_imports_response_value,
    parse_semantic_tokens_response_value, parse_signature_help_response_value,
    parse_type_hierarchy_items_value, parse_workspace_symbols_response_value, path_to_uri,
    transport,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_challenger_s2_{prefix}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn recv_until<T>(rx: &mpsc::Receiver<LspEvent>, mut pred: impl FnMut(&LspEvent) -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for LspEvent");
        if let Ok(ev) = rx.recv_timeout(remaining)
            && let Some(v) = pred(&ev)
        {
            return v;
        }
    }
}

#[test]
fn out_of_order_responses_cancelled_and_stale_ids_correlate_cleanly() {
    let guard = TempDirGuard::new("ooo");
    let file_a = guard.path.join("a.rs");
    let file_b = guard.path.join("b.rs");
    let src_a = "fn alpha() {}\n";
    let src_b = "fn beta() {}\n";
    fs::write(&file_a, src_a).unwrap();
    fs::write(&file_b, src_b).unwrap();
    let uri_a = path_to_uri(&file_a).unwrap();
    let uri_b = path_to_uri(&file_b).unwrap();

    let (client_read, mut server_write) = std::io::pipe().unwrap();
    let (mut server_read, client_write) = std::io::pipe().unwrap();
    let (ev_tx, ev_rx) = mpsc::channel();

    let server_thread = thread::spawn(move || {
        let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
        let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
        let init_resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": init_val["id"],
            "result": {
                "capabilities": {
                    "positionEncoding": "utf-16",
                    "referencesProvider": true,
                    "inlayHintProvider": true,
                    "documentHighlightProvider": true,
                    "semanticTokensProvider": {
                        "legend": { "tokenTypes": ["function"], "tokenModifiers": [] },
                        "full": true
                    },
                    "workspaceSymbolProvider": true
                }
            }
        });
        transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
            .unwrap();

        let mut held: Vec<(String, serde_json::Value)> = Vec::new();
        let mut flushed_batch = false;

        while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
            let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
            let method = val["method"].as_str().unwrap_or("");
            match method {
                "textDocument/references"
                | "textDocument/inlayHint"
                | "textDocument/documentHighlight"
                | "textDocument/semanticTokens/full"
                | "workspace/symbol" => {
                    held.push((method.to_string(), val));
                    if held.len() == 5 && !flushed_batch {
                        flushed_batch = true;
                        // Inject unsolicited stale/unknown ID response + null-id response + server request.
                        let stale = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": 999_999,
                            "result": []
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&stale).unwrap(),
                        )
                        .unwrap();

                        let null_id = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": null,
                            "result": []
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&null_id).unwrap(),
                        )
                        .unwrap();

                        let srv_req = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": "srv-1",
                            "method": "window/workDoneProgress/create",
                            "params": { "token": "idx" }
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&srv_req).unwrap(),
                        )
                        .unwrap();

                        // Interleave publishDiagnostics notification.
                        let diag = serde_json::json!({
                            "jsonrpc": "2.0",
                            "method": "textDocument/publishDiagnostics",
                            "params": {
                                "uri": uri_a.as_str(),
                                "diagnostics": [{
                                    "range": { "start": { "line": 0, "character": 3 }, "end": { "line": 0, "character": 8 } },
                                    "severity": 2,
                                    "message": "interleaved warning"
                                }]
                            }
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&diag).unwrap(),
                        )
                        .unwrap();

                        // Flush all 5 held responses in REVERSE order!
                        for (m, req) in held.drain(..).rev() {
                            let resp = match m.as_str() {
                                "textDocument/references" => serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": req["id"],
                                    "result": [{ "uri": uri_a.as_str(), "range": { "start": { "line": 0, "character": 3 }, "end": { "line": 0, "character": 8 } } }]
                                }),
                                "textDocument/inlayHint" => serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": req["id"],
                                    "result": [{ "position": { "line": 0, "character": 10 }, "label": ": ()", "kind": 1 }]
                                }),
                                "textDocument/documentHighlight" => serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": req["id"],
                                    "result": [{ "range": { "start": { "line": 0, "character": 3 }, "end": { "line": 0, "character": 7 } }, "kind": 2 }]
                                }),
                                "textDocument/semanticTokens/full" => serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": req["id"],
                                    "result": { "data": [0, 3, 5, 0, 0] }
                                }),
                                "workspace/symbol" => serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": req["id"],
                                    "result": [{
                                        "name": "beta",
                                        "kind": 12,
                                        "location": { "uri": uri_b.as_str(), "range": { "start": { "line": 0, "character": 3 }, "end": { "line": 0, "character": 7 } } }
                                    }]
                                }),
                                _ => unreachable!(),
                            };
                            transport::write_message(
                                &mut server_write,
                                &serde_json::to_vec(&resp).unwrap(),
                            )
                            .unwrap();
                        }
                    }
                }
                "shutdown" => {
                    let ok =
                        serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": null });
                    transport::write_message(&mut server_write, &serde_json::to_vec(&ok).unwrap())
                        .unwrap();
                }
                "exit" => break,
                _ => {}
            }
        }
    });

    let mut client = LspClient::new();
    client
        .start_with_io(&guard.path, client_read, client_write, move |ev| {
            let _ = ev_tx.send(ev);
        })
        .unwrap();

    recv_until(&ev_rx, |ev| {
        matches!(ev, LspEvent::Initialized { .. }).then_some(())
    });
    client.did_open(&file_a, "rust", src_a);
    client.did_open(&file_b, "rust", src_b);

    let id_refs = client.request_references(&file_a, 0, 3).unwrap();
    let id_ih = client.request_inlay_hints(&file_b, 0, 0).unwrap();
    let id_dh = client.request_document_highlight(&file_b, 0, 3).unwrap();
    let id_st = client.request_semantic_tokens_full(&file_a).unwrap();
    let id_ws = client.request_workspace_symbols("beta").unwrap();

    let mut got_refs = false;
    let mut got_ih = false;
    let mut got_dh = false;
    let mut got_st = false;
    let mut got_ws = false;
    let mut got_diag = false;

    let deadline = Instant::now() + Duration::from_secs(3);
    while !(got_refs && got_ih && got_dh && got_st && got_ws && got_diag) {
        let rem = deadline.saturating_duration_since(Instant::now());
        assert!(
            !rem.is_zero(),
            "timed out waiting for out-of-order responses"
        );
        match ev_rx.recv_timeout(rem).unwrap() {
            LspEvent::ReferencesResult {
                request_id,
                targets,
                error,
            } => {
                assert_eq!(request_id, id_refs);
                assert!(error.is_none());
                assert_eq!(targets[0].path, normalize_path(&file_a));
                got_refs = true;
            }
            LspEvent::InlayHintsResult {
                request_id,
                path,
                hints,
                error,
            } => {
                assert_eq!(request_id, id_ih);
                assert!(error.is_none());
                assert_eq!(path, normalize_path(&file_b));
                assert_eq!(hints[0].label, ": ()");
                got_ih = true;
            }
            LspEvent::DocumentHighlightResult {
                request_id,
                path,
                highlights,
                error,
            } => {
                assert_eq!(request_id, id_dh);
                assert!(error.is_none());
                assert_eq!(path, normalize_path(&file_b));
                assert_eq!(highlights.len(), 1);
                got_dh = true;
            }
            LspEvent::SemanticTokensResult {
                request_id,
                path,
                data,
                error,
                ..
            } => {
                assert_eq!(request_id, id_st);
                assert!(error.is_none());
                assert_eq!(path, normalize_path(&file_a));
                assert_eq!(data, vec![0, 3, 5, 0, 0]);
                got_st = true;
            }
            LspEvent::WorkspaceSymbolsResult {
                request_id,
                symbols,
                error,
            } => {
                assert_eq!(request_id, id_ws);
                assert!(error.is_none());
                assert_eq!(symbols[0].name, "beta");
                got_ws = true;
            }
            LspEvent::Diagnostics { path, diagnostics } => {
                assert_eq!(path, normalize_path(&file_a));
                assert_eq!(diagnostics[0].message, "interleaved warning");
                got_diag = true;
            }
            _ => {}
        }
    }

    assert_eq!(client.state(), ClientState::Ready);
    client.shutdown();
    server_thread.join().unwrap();
}

#[test]
fn null_and_malformed_payloads_keep_client_ready_and_return_clean_errors_or_empty() {
    // Unit-level parser checks for null and malformed payloads across all Section 2 parsers.
    assert!(
        parse_locations_value(serde_json::Value::Null)
            .unwrap()
            .is_empty()
    );
    assert!(parse_locations_value(serde_json::json!(42)).is_err());
    assert!(
        parse_workspace_symbols_response_value(serde_json::Value::Null)
            .unwrap()
            .is_empty()
    );
    assert!(parse_workspace_symbols_response_value(serde_json::json!({"bad": true})).is_err());
    assert!(
        parse_signature_help_response_value(serde_json::Value::Null)
            .unwrap()
            .is_none()
    );
    assert!(
        parse_signature_help_response_value(serde_json::json!({"signatures": []}))
            .unwrap()
            .is_none()
    );
    assert!(parse_signature_help_response_value(serde_json::json!("bad")).is_err());
    assert!(
        parse_inlay_hints_response_value(serde_json::Value::Null, None, PositionEncoding::Utf16)
            .unwrap()
            .is_empty()
    );
    assert!(
        parse_inlay_hints_response_value(
            serde_json::json!({"not": "array"}),
            None,
            PositionEncoding::Utf16
        )
        .is_err()
    );
    assert!(
        parse_document_highlights_response_value(
            serde_json::Value::Null,
            None,
            PositionEncoding::Utf16
        )
        .unwrap()
        .is_empty()
    );
    assert!(
        parse_document_highlights_response_value(
            serde_json::json!(123),
            None,
            PositionEncoding::Utf16
        )
        .is_err()
    );
    assert_eq!(
        parse_semantic_tokens_response_value(serde_json::Value::Null).unwrap(),
        (Vec::new(), None)
    );
    assert!(parse_semantic_tokens_response_value(serde_json::json!([1, 2])).is_err());
    assert!(
        parse_call_hierarchy_prepare_value(
            serde_json::Value::Null,
            PositionEncoding::Utf16,
            |_| None
        )
        .unwrap()
        .is_empty()
    );
    assert!(
        parse_call_hierarchy_prepare_value(
            serde_json::json!("bad"),
            PositionEncoding::Utf16,
            |_| None
        )
        .is_err()
    );
    assert!(
        parse_call_hierarchy_incoming_value(
            serde_json::Value::Null,
            PositionEncoding::Utf16,
            |_| None
        )
        .unwrap()
        .is_empty()
    );
    assert!(
        parse_call_hierarchy_incoming_value(serde_json::json!(1), PositionEncoding::Utf16, |_| {
            None
        })
        .is_err()
    );
    assert!(
        parse_call_hierarchy_outgoing_value(
            serde_json::Value::Null,
            PositionEncoding::Utf16,
            |_| None
        )
        .unwrap()
        .is_empty()
    );
    assert!(
        parse_call_hierarchy_outgoing_value(serde_json::json!(1), PositionEncoding::Utf16, |_| {
            None
        })
        .is_err()
    );
    assert!(
        parse_type_hierarchy_items_value(serde_json::Value::Null, PositionEncoding::Utf16, |_| {
            None
        })
        .unwrap()
        .is_empty()
    );
    assert!(
        parse_type_hierarchy_items_value(serde_json::json!(false), PositionEncoding::Utf16, |_| {
            None
        })
        .is_err()
    );
    let empty_org = parse_organize_imports_response_value(
        serde_json::Value::Null,
        std::path::Path::new("/tmp/x.rs"),
        None,
        PositionEncoding::Utf16,
    )
    .unwrap();
    assert!(empty_org.edits.is_empty());
    assert!(
        parse_organize_imports_response_value(
            serde_json::json!({"not": "array"}),
            std::path::Path::new("/tmp/x.rs"),
            None,
            PositionEncoding::Utf16,
        )
        .is_err()
    );

    // End-to-end pipe-backed mock server returning null, malformed JSON results, and error without message.
    let guard = TempDirGuard::new("malformed");
    let file = guard.path.join("m.rs");
    fs::write(&file, "fn m() {}\n").unwrap();

    let (client_read, mut server_write) = std::io::pipe().unwrap();
    let (mut server_read, client_write) = std::io::pipe().unwrap();
    let (ev_tx, ev_rx) = mpsc::channel();

    let server_thread = thread::spawn(move || {
        let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
        let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
        let init_resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": init_val["id"],
            "result": { "capabilities": {} }
        });
        transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
            .unwrap();

        while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
            let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
            match val["method"].as_str() {
                Some("textDocument/references") => {
                    // Explicit JSON-RPC null result + null error
                    let r = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": null, "error": null });
                    transport::write_message(&mut server_write, &serde_json::to_vec(&r).unwrap())
                        .unwrap();
                }
                Some("textDocument/inlayHint") => {
                    // Malformed result shape
                    let r = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": "wrong-type" });
                    transport::write_message(&mut server_write, &serde_json::to_vec(&r).unwrap())
                        .unwrap();
                }
                Some("textDocument/signatureHelp") => {
                    // Malformed error object missing `message`
                    let r = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "error": { "code": -32000 } });
                    transport::write_message(&mut server_write, &serde_json::to_vec(&r).unwrap())
                        .unwrap();
                }
                Some("textDocument/semanticTokens/full") => {
                    let r = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": { "data": ["not_u32"] } });
                    transport::write_message(&mut server_write, &serde_json::to_vec(&r).unwrap())
                        .unwrap();
                }
                Some("textDocument/prepareCallHierarchy") => {
                    // Non-file URI items should be filtered out cleanly
                    let r = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [{
                            "name": "macro_item",
                            "kind": 12,
                            "uri": "rust-analyzer-macro-expansion://0",
                            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
                            "selectionRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } }
                        }]
                    });
                    transport::write_message(&mut server_write, &serde_json::to_vec(&r).unwrap())
                        .unwrap();
                }
                Some("shutdown") => {
                    let ok =
                        serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": null });
                    transport::write_message(&mut server_write, &serde_json::to_vec(&ok).unwrap())
                        .unwrap();
                }
                Some("exit") => break,
                _ => {}
            }
        }
    });

    let mut client = LspClient::new();
    client
        .start_with_io(&guard.path, client_read, client_write, move |ev| {
            let _ = ev_tx.send(ev);
        })
        .unwrap();
    recv_until(&ev_rx, |ev| {
        matches!(ev, LspEvent::Initialized { .. }).then_some(())
    });
    client.did_open(&file, "rust", "fn m() {}\n");

    let r1 = client.request_references(&file, 0, 3).unwrap();
    recv_until(&ev_rx, |ev| match ev {
        LspEvent::ReferencesResult {
            request_id,
            targets,
            error,
        } if *request_id == r1 => {
            assert!(error.is_none());
            assert!(targets.is_empty());
            Some(())
        }
        _ => None,
    });

    let r2 = client.request_inlay_hints(&file, 0, 0).unwrap();
    recv_until(&ev_rx, |ev| match ev {
        LspEvent::InlayHintsResult {
            request_id,
            hints,
            error,
            ..
        } if *request_id == r2 => {
            assert!(hints.is_empty());
            assert!(error.is_some());
            Some(())
        }
        _ => None,
    });

    let r3 = client.request_signature_help(&file, 0, 4).unwrap();
    recv_until(&ev_rx, |ev| match ev {
        LspEvent::SignatureHelpResult {
            request_id,
            info,
            error,
        } if *request_id == r3 => {
            assert!(info.is_none());
            assert_eq!(error.as_deref(), Some("LSP JSON-RPC error"));
            Some(())
        }
        _ => None,
    });

    let r4 = client.request_semantic_tokens_full(&file).unwrap();
    recv_until(&ev_rx, |ev| match ev {
        LspEvent::SemanticTokensResult {
            request_id,
            data,
            error,
            ..
        } if *request_id == r4 => {
            assert!(data.is_empty());
            assert!(error.is_some());
            Some(())
        }
        _ => None,
    });

    let r5 = client.request_call_hierarchy(&file, 0, 3).unwrap();
    recv_until(&ev_rx, |ev| match ev {
        LspEvent::CallHierarchyResult {
            request_id,
            items,
            error,
        } if *request_id == r5 => {
            assert!(error.is_none());
            assert!(items.is_empty());
            Some(())
        }
        _ => None,
    });

    assert_eq!(client.state(), ClientState::Ready);
    client.shutdown();
    server_thread.join().unwrap();
}

#[test]
fn invalid_json_wire_transitions_client_to_error_without_hang() {
    let guard = TempDirGuard::new("bad_wire");
    let (client_read, mut server_write) = std::io::pipe().unwrap();
    let (mut server_read, client_write) = std::io::pipe().unwrap();
    let (ev_tx, ev_rx) = mpsc::channel();

    let server_thread = thread::spawn(move || {
        let _ = transport::read_message(&mut server_read).unwrap();
        let bad = b"{not valid json";
        let frame = format!("Content-Length: {}\r\n\r\n", bad.len());
        server_write.write_all(frame.as_bytes()).unwrap();
        server_write.write_all(bad).unwrap();
        server_write.flush().unwrap();
    });

    let mut client = LspClient::new();
    client
        .start_with_io(&guard.path, client_read, client_write, move |ev| {
            let _ = ev_tx.send(ev);
        })
        .unwrap();

    recv_until(&ev_rx, |ev| {
        matches!(ev, LspEvent::Error { .. }).then_some(())
    });
    recv_until(&ev_rx, |ev| {
        matches!(ev, LspEvent::Exited { clean: false }).then_some(())
    });
    assert_eq!(client.state(), ClientState::Error);
    client.shutdown();
    server_thread.join().unwrap();
}

#[test]
fn utf8_utf16_utf32_non_ascii_columns_on_inlay_signature_hierarchy_and_semantic_tokens() {
    // Line: "let α🦀β = foo(1);"
    // Chars: 'l'(0) 'e'(1) 't'(2) ' '(3) 'α'(4) '🦀'(5) 'β'(6) ' '(7) '='(8) ' '(9) 'f'(10)..
    // UTF-8 byte offsets: "let "(4) + "α"(2)=6 + "🦀"(4)=10 + "β"(2)=12 + " = "(3)=15 -> "foo" at 15..18
    // UTF-16 offsets: "let "(4) + "α"(1)=5 + "🦀"(2)=7 + "β"(1)=8 + " = "(3)=11 -> "foo" at 11..14
    // UTF-32 offsets: "let "(4) + "α"(1)=5 + "🦀"(1)=6 + "β"(1)=7 + " = "(3)=10 -> "foo" at 10..13
    let line = "let α🦀β = foo(1);\r\n";

    // Signature help LabelOffsets edge cases (non-ASCII + mid-surrogate + inverted + OOB)
    let sig_json = serde_json::json!({
        "activeSignature": 0,
        "activeParameter": 1,
        "signatures": [{
            "label": "fn f(α: 🦀, β: 中)",
            "parameters": [
                { "label": [5, 10] },   // "α: 🦀" -> UTF-16: "fn f("(5), 'α'(1), ':'(1), ' '(1), '🦀'(2) => 5..10
                { "label": [12, 16] },  // "β: 中" -> UTF-16: ','(1) ' '(1) => 12..16
                { "label": [8, 9] },    // mid-surrogate inside '🦀' (8..10) -> safe empty/clamped string
                { "label": [15, 5] },   // inverted offsets -> safe empty string
                { "label": [12, 999] }  // out-of-bounds end -> clamped cleanly
            ]
        }]
    });
    let sh = parse_signature_help_response_value(sig_json)
        .unwrap()
        .unwrap();
    assert_eq!(sh.signatures[0].parameters[0].label, "α: 🦀");
    assert_eq!(sh.signatures[0].parameters[1].label, "β: 中");
    assert_eq!(sh.signatures[0].parameters[3].label, "");
    assert_eq!(sh.signatures[0].parameters[4].label, "β: 中)");

    for (enc_str, enc, foo_col, after_beta_col) in [
        ("utf-8", PositionEncoding::Utf8, 15u32, 12u32),
        ("utf-16", PositionEncoding::Utf16, 11u32, 8u32),
        ("utf-32", PositionEncoding::Utf32, 10u32, 7u32),
    ] {
        let guard = TempDirGuard::new("non_ascii_enc");
        let file = guard.path.join("uni.rs");
        // Write DIFFERENT content on disk to prove dirty in-memory buffer is used for conversions!
        fs::write(&file, "fn disk_stale() {}\n").unwrap();
        let file_uri = path_to_uri(&file).unwrap();

        let (client_read, mut server_write) = std::io::pipe().unwrap();
        let (mut server_read, client_write) = std::io::pipe().unwrap();
        let (ev_tx, ev_rx) = mpsc::channel();
        let enc_owned = enc_str.to_string();

        let server_thread = thread::spawn(move || {
            let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
            let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
            let init_resp = serde_json::json!({
                "jsonrpc": "2.0",
                "id": init_val["id"],
                "result": {
                    "capabilities": {
                        "positionEncoding": enc_owned,
                        "inlayHintProvider": true,
                        "semanticTokensProvider": {
                            "legend": { "tokenTypes": ["variable", "function"], "tokenModifiers": [] },
                            "full": true
                        },
                        "callHierarchyProvider": true,
                        "typeHierarchyProvider": true
                    }
                }
            });
            transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
                .unwrap();

            while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
                let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
                match val["method"].as_str() {
                    Some("textDocument/inlayHint") => {
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [
                                { "position": { "line": 0, "character": after_beta_col }, "label": ": i32", "kind": 1 },
                                { "position": { "line": 99, "character": 500 }, "label": "oob", "kind": 2 }
                            ]
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("textDocument/semanticTokens/full") => {
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": {
                                "data": [0, foo_col, 3, 1, 0]
                            }
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("textDocument/prepareCallHierarchy") => {
                        assert_eq!(val["params"]["position"]["character"], foo_col);
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [{
                                "name": "foo",
                                "kind": 12,
                                "uri": file_uri.as_str(),
                                "range": { "start": { "line": 0, "character": foo_col }, "end": { "line": 0, "character": foo_col + 3 } },
                                "selectionRange": { "start": { "line": 0, "character": foo_col }, "end": { "line": 0, "character": foo_col + 3 } },
                                "data": { "k": enc_owned }
                            }]
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("callHierarchy/incomingCalls") => {
                        assert_eq!(val["params"]["item"]["data"]["k"], enc_owned);
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [{
                                "from": {
                                    "name": "caller_α🦀",
                                    "kind": 12,
                                    "uri": file_uri.as_str(),
                                    "range": { "start": { "line": 0, "character": foo_col }, "end": { "line": 0, "character": foo_col + 3 } },
                                    "selectionRange": { "start": { "line": 0, "character": foo_col }, "end": { "line": 0, "character": foo_col + 3 } }
                                },
                                "fromRanges": []
                            }]
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("textDocument/prepareTypeHierarchy") => {
                        assert_eq!(val["params"]["position"]["character"], foo_col);
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [{
                                "name": "Ty_α🦀",
                                "kind": 23,
                                "uri": file_uri.as_str(),
                                "range": { "start": { "line": 0, "character": foo_col }, "end": { "line": 0, "character": foo_col + 3 } },
                                "selectionRange": { "start": { "line": 0, "character": foo_col }, "end": { "line": 0, "character": foo_col + 3 } }
                            }]
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("shutdown") => {
                        let ok = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": null });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&ok).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("exit") => break,
                    _ => {}
                }
            }
        });

        let mut client = LspClient::new();
        client
            .start_with_io(&guard.path, client_read, client_write, move |ev| {
                let _ = ev_tx.send(ev);
            })
            .unwrap();
        assert_eq!(
            recv_until(&ev_rx, |ev| match ev {
                LspEvent::Initialized { position_encoding } => Some(*position_encoding),
                _ => None,
            }),
            enc
        );

        client.did_open(&file, "rust", line);

        // Inlay hints: normalized to UTF-16 col 8 ("let α🦀β" = 4 + 1 + 2 + 1 = 8 UTF-16 units)
        let ih_id = client.request_inlay_hints(&file, 0, 0).unwrap();
        let hints = recv_until(&ev_rx, |ev| match ev {
            LspEvent::InlayHintsResult {
                request_id, hints, ..
            } if *request_id == ih_id => Some(hints.clone()),
            _ => None,
        });
        assert_eq!(hints[0].line, 0);
        assert_eq!(hints[0].col_utf16, 8);
        assert_eq!(hints[1].line, 99);

        // Semantic tokens: "foo" extracted cleanly even on CRLF + non-ASCII line
        let st_id = client.request_semantic_tokens_full(&file).unwrap();
        let st_data = recv_until(&ev_rx, |ev| match ev {
            LspEvent::SemanticTokensResult {
                request_id, data, ..
            } if *request_id == st_id => Some(data.clone()),
            _ => None,
        });
        let legend = client.semantic_tokens_legend().unwrap();
        let spans = decode_semantic_tokens_data(&st_data, line, legend, enc);
        assert_eq!(spans.len(), 1);
        assert_eq!(&line[spans[0].start_byte..spans[0].end_byte], "foo");

        // Call hierarchy prepare + incoming roundtrip with non-ASCII char col 10 -> UTF-16 col 11
        let ch_id = client.request_call_hierarchy(&file, 0, 10).unwrap();
        let ch_items = recv_until(&ev_rx, |ev| match ev {
            LspEvent::CallHierarchyResult {
                request_id, items, ..
            } if *request_id == ch_id => Some(items.clone()),
            _ => None,
        });
        assert_eq!(ch_items[0].target.col, 10);
        assert_eq!(ch_items[0].selection_col_utf16, 11);

        let in_id = client
            .request_call_hierarchy_incoming(&ch_items[0])
            .unwrap();
        let in_items = recv_until(&ev_rx, |ev| match ev {
            LspEvent::CallHierarchyResult {
                request_id, items, ..
            } if *request_id == in_id => Some(items.clone()),
            _ => None,
        });
        assert_eq!(in_items[0].name, "caller_α🦀");
        assert_eq!(in_items[0].target.col, 10);
        assert_eq!(in_items[0].selection_col_utf16, 11);

        // Type hierarchy prepare
        let th_id = client.request_type_hierarchy(&file, 0, 10).unwrap();
        let th_items = recv_until(&ev_rx, |ev| match ev {
            LspEvent::TypeHierarchyResult {
                request_id, items, ..
            } if *request_id == th_id => Some(items.clone()),
            _ => None,
        });
        assert_eq!(th_items[0].name, "Ty_α🦀");
        assert_eq!(th_items[0].target.col, 10);
        assert_eq!(th_items[0].selection_col_utf16, 11);

        client.shutdown();
        server_thread.join().unwrap();
    }
}

#[test]
fn semantic_tokens_delta_decoding_edge_cases_and_overlapping_tree_sitter_spans() {
    let legend = SemanticTokenLegend {
        token_types: vec![
            "keyword".into(),
            "function".into(),
            "variable".into(),
            "type".into(),
        ],
        token_modifiers: vec!["constant".into()],
    };

    // 1. Edge-case raw delta arrays:
    // - non-multiple-of-5 trailing elements ignored safely
    // - zero-length token skipped
    // - unknown token_type skipped without breaking delta accumulation for subsequent tokens!
    // - out-of-range delta_line terminates safely
    // - CRLF + non-ASCII + mid-character UTF-8/UTF-16 clamping never splits a char
    let crlf_text = "aé🦀中\r\nfn ok() {}\r\n";
    for enc in [
        PositionEncoding::Utf8,
        PositionEncoding::Utf16,
        PositionEncoding::Utf32,
    ] {
        for col in 0..=14u32 {
            for len in 0..=10u32 {
                let data = [
                    0,
                    col,
                    len,
                    2,
                    0, // token on line 0 at arbitrary col/len
                    0,
                    0,
                    0,
                    0,
                    0, // zero-length token
                    0,
                    1,
                    2,
                    999,
                    0, // unknown token_type (must still advance delta? delta_start=1!)
                    1,
                    0,
                    2,
                    0,
                    0, // line 1 col 0 ("fn"), keyword
                    u32::MAX,
                    0,
                    1,
                    0,
                    0, // saturating line OOB
                    1,
                    2, // trailing incomplete tuple (< 5)
                ];
                let spans = decode_semantic_tokens_data(&data, crlf_text, &legend, enc);
                for s in &spans {
                    assert!(s.start_byte < s.end_byte);
                    assert!(crlf_text.is_char_boundary(s.start_byte));
                    assert!(crlf_text.is_char_boundary(s.end_byte));
                    let _ = &crlf_text[s.start_byte..s.end_byte];
                }
                assert!(
                    spans
                        .iter()
                        .any(|s| &crlf_text[s.start_byte..s.end_byte] == "fn"
                            && s.kind == HighlightKind::Keyword),
                    "expected 'fn' token on line 1 for enc={enc:?} col={col} len={len}"
                );
            }
        }
    }

    // Empty text & short array
    assert!(
        decode_semantic_tokens_data(&[0, 0, 1, 0, 0], "", &legend, PositionEncoding::Utf16)
            .is_empty()
    );
    assert!(
        decode_semantic_tokens_data(&[0, 0, 1, 0], "abc", &legend, PositionEncoding::Utf16)
            .is_empty()
    );

    // 2. Overlapping semantic spans & tree-sitter spans invariants:
    // Verify merged output is strictly sorted, non-overlapping, non-empty, and preserves exact byte coverage.
    let base = vec![
        (0..5, HighlightKind::Keyword),
        (5..12, HighlightKind::Variable),
        (12..20, HighlightKind::Punctuation),
    ];
    let overlapping_sem = vec![
        SemanticTokenSpan {
            start_byte: 3,
            end_byte: 9,
            kind: HighlightKind::Function,
        },
        SemanticTokenSpan {
            start_byte: 7,
            end_byte: 15,
            kind: HighlightKind::Type,
        },
        SemanticTokenSpan {
            start_byte: 14,
            end_byte: 14,
            kind: HighlightKind::Comment,
        }, // zero-len ignored
        SemanticTokenSpan {
            start_byte: 18,
            end_byte: 25,
            kind: HighlightKind::String,
        }, // extends past end
    ];
    let merged = merge_semantic_tokens(&base, &overlapping_sem);
    assert!(!merged.is_empty());
    assert_eq!(merged.first().unwrap().0.start, 0);
    assert_eq!(merged.last().unwrap().0.end, 20);
    for pair in merged.windows(2) {
        assert!(pair[0].0.start < pair[0].0.end);
        assert_eq!(
            pair[0].0.end, pair[1].0.start,
            "gap or overlap in merged spans: {merged:?}"
        );
        assert_ne!(
            pair[0].1, pair[1].1,
            "adjacent equal kinds should coalesce: {merged:?}"
        );
    }

    // Real tree-sitter spans + multi-line semantic overlay via merge_semantic_tokens_for_line
    let src = "fn demo(x: MyType) -> MyType {\n    let val = x;\n    val\n}\n";
    let doc = Document::from_text_with_language(src, Language::Rust);
    let mut hl = SyntaxHighlighter::new();
    let line0_base = hl.highlight_line_spans(&doc, 0..1).pop().unwrap();
    let line0_len = doc.line_str(0).unwrap().len();
    let sem_line0 = vec![
        // Cover "x: MyType" across tree-sitter punctuation/type boundaries
        SemanticTokenSpan {
            start_byte: 8,
            end_byte: 17,
            kind: HighlightKind::NumberConstant,
        },
    ];
    let merged_l0 = merge_semantic_tokens_for_line(&line0_base, 0, line0_len, &sem_line0);
    for pair in merged_l0.windows(2) {
        assert!(pair[0].0.start < pair[0].0.end);
        assert!(pair[0].0.end <= pair[1].0.start);
    }
    assert!(
        merged_l0
            .iter()
            .any(|(r, k)| *k == HighlightKind::NumberConstant && r.start >= 8 && r.end <= 17)
    );
}

#[test]
fn diagnostic_store_normalization_filtering_and_ordering_stress() {
    let guard = TempDirGuard::new("diag_store");
    let dir_sub = guard.path.join("sub");
    fs::create_dir_all(&dir_sub).unwrap();
    let file = dir_sub.join("lib.rs");
    fs::write(&file, "fn x() {}\n").unwrap();
    let dotdot_alias = dir_sub.join("..").join("sub").join("lib.rs");

    let mut store = DiagnosticStore::new();
    store.replace_for_path(
        &dotdot_alias,
        vec![
            DiagnosticItem {
                line: 2,
                col_start: 4,
                col_end: 8,
                severity: DiagnosticSeverity::Warning,
                message: "Unused variable α".to_string(),
            },
            DiagnosticItem {
                line: 2,
                col_start: 1,
                col_end: 3,
                severity: DiagnosticSeverity::Error,
                message: "Type mismatch".to_string(),
            },
            DiagnosticItem {
                line: 0,
                col_start: 0,
                col_end: usize::MAX,
                severity: DiagnosticSeverity::Hint,
                message: "Consider inline".to_string(),
            },
        ],
    );

    assert_eq!(store.file_count(), 1);
    assert_eq!(store.for_path(&file).len(), 3);
    // Error sorts before Warning on same line
    let line2 = store.diagnostics_on_line(&file, 2);
    assert_eq!(line2.len(), 2);
    assert_eq!(line2[0].severity, DiagnosticSeverity::Error);
    assert_eq!(
        store.first_on_line(&file, 2).unwrap().severity,
        DiagnosticSeverity::Error
    );

    let all = store.all_entries();
    assert_eq!(all[0].item.severity, DiagnosticSeverity::Error);
    assert_eq!(all[1].item.severity, DiagnosticSeverity::Warning);
    assert_eq!(all[2].item.severity, DiagnosticSeverity::Hint);

    let errs = DiagnosticStore::filter_entries(&all, DiagnosticSeverityFilter::Errors, "mismatch");
    assert_eq!(errs, vec![0]);
    let by_path = DiagnosticStore::filter_entries(&all, DiagnosticSeverityFilter::All, "LIB.RS");
    assert_eq!(by_path.len(), 3);
    let info_hints =
        DiagnosticStore::filter_entries(&all, DiagnosticSeverityFilter::InfoAndHints, "");
    assert_eq!(info_hints, vec![2]);

    // Clearing via empty slice removes file entry completely
    store.replace_for_path(&file, Vec::new());
    assert_eq!(store.file_count(), 0);
    assert!(store.all_entries().is_empty());
}

#[test]
fn organize_imports_non_ascii_utf8_utf32_and_cancel_formatting_suppresses_timeout() {
    let guard = TempDirGuard::new("org_cancel");
    let file = guard.path.join("org.rs");
    let src = "use crate::α🦀;\nfn f() {}\n";
    fs::write(&file, src).unwrap();
    let uri = path_to_uri(&file).unwrap();

    // AnnotatedTextEdit in documentChanges under UTF-8 encoding:
    // "use crate::" = 11 bytes, "α" = 2 bytes, "🦀" = 4 bytes -> "α🦀" is UTF-8 bytes 11..17, UTF-16 cols 11..14
    let raw_val = serde_json::json!([{
        "title": "Organize Imports",
        "kind": "source.organizeImports",
        "edit": {
            "documentChanges": [{
                "textDocument": { "uri": uri.as_str(), "version": 1 },
                "edits": [{
                    "range": { "start": { "line": 0, "character": 11 }, "end": { "line": 0, "character": 17 } },
                    "newText": "beta",
                    "annotationId": "org"
                }]
            }]
        }
    }]);
    let parsed_utf8 = parse_organize_imports_response_value(
        raw_val.clone(),
        &file,
        Some(src),
        PositionEncoding::Utf8,
    )
    .unwrap();
    assert_eq!(parsed_utf8.edits.len(), 1);
    assert_eq!(parsed_utf8.edits[0].start_utf16, 11);
    assert_eq!(parsed_utf8.edits[0].end_utf16, 14);
    let applied = lumen_core::apply_utf16_edits_to_str(src, &parsed_utf8.edits).unwrap();
    assert_eq!(applied, "use crate::beta;\nfn f() {}\n");

    // Pipe-backed check: didChange flushes before semanticTokens/full, and cancelling formatting suppresses timeout
    let (client_read, mut server_write) = std::io::pipe().unwrap();
    let (mut server_read, client_write) = std::io::pipe().unwrap();
    let (ev_tx, ev_rx) = mpsc::channel();
    let (seen_tx, seen_rx) = mpsc::channel::<String>();

    let server_thread = thread::spawn(move || {
        let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
        let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
        let init_resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": init_val["id"],
            "result": {
                "capabilities": {
                    "positionEncoding": "utf-16",
                    "semanticTokensProvider": {
                        "legend": { "tokenTypes": ["keyword"], "tokenModifiers": [] },
                        "full": true
                    },
                    "documentFormattingProvider": true
                }
            }
        });
        transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
            .unwrap();

        while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
            let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
            if let Some(m) = val["method"].as_str() {
                let _ = seen_tx.send(m.to_string());
                match m {
                    "textDocument/semanticTokens/full" => {
                        let r = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": { "data": [0, 0, 3, 0, 0] } });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&r).unwrap(),
                        )
                        .unwrap();
                    }
                    "shutdown" => {
                        let ok = serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": null });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&ok).unwrap(),
                        )
                        .unwrap();
                    }
                    "exit" => break,
                    _ => {}
                }
            }
        }
    });

    let mut client = LspClient::new();
    client
        .start_with_io(&guard.path, client_read, client_write, move |ev| {
            let _ = ev_tx.send(ev);
        })
        .unwrap();
    recv_until(&ev_rx, |ev| {
        matches!(ev, LspEvent::Initialized { .. }).then_some(())
    });
    client.did_open(&file, "rust", src);
    client.did_change(&file, "pub fn changed() {}\n");
    let st_id = client.request_semantic_tokens_full(&file).unwrap();
    recv_until(&ev_rx, |ev| match ev {
        LspEvent::SemanticTokensResult {
            request_id, data, ..
        } if *request_id == st_id => {
            assert_eq!(data, &[0, 0, 3, 0, 0]);
            Some(())
        }
        _ => None,
    });

    // Request formatting with short 60ms timeout and immediately cancel it; wait 120ms and verify no timeout event fires
    let fmt_id = client.request_formatting(&file, 4, true, 60).unwrap();
    client.cancel_request(fmt_id);
    thread::sleep(Duration::from_millis(120));
    client.shutdown();
    server_thread.join().unwrap();

    let events: Vec<LspEvent> = ev_rx.try_iter().collect();
    assert!(
        !events.iter().any(
            |e| matches!(e, LspEvent::FormatResult { request_id, .. } if *request_id == fmt_id)
        ),
        "cancelled formatting must not emit FormatResult timeout: {events:?}"
    );
    let methods: Vec<String> = seen_rx.try_iter().collect();
    let idx_change = methods
        .iter()
        .position(|m| m == "textDocument/didChange")
        .unwrap();
    let idx_sem = methods
        .iter()
        .position(|m| m == "textDocument/semanticTokens/full")
        .unwrap();
    assert!(
        idx_change < idx_sem,
        "didChange must flush before semanticTokens/full: {methods:?}"
    );
}
