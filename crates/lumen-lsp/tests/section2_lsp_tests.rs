use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use lumen_core::semantic_tokens::{merge_semantic_tokens, merge_semantic_tokens_for_line};
use lumen_core::{
    Document, DocumentHighlightKind, HighlightKind, InlayHintKind, Language, SyntaxHighlighter,
    apply_utf16_edits_to_str, normalize_path,
};
use lumen_lsp::{
    ClientState, HierarchyItemInfo, LocationTarget, LspClient, LspEvent, LspManager, LspServerKind,
    PositionEncoding, decode_semantic_tokens_data, path_to_uri, transport,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_lsp_s2_{prefix}_{}_{}",
            std::process::id(),
            id
        ));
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
fn initialize_advertises_section2_capabilities_and_roundtrips_all_features() {
    let guard = TempDirGuard::new("all_features");
    let main_file = guard.path.join("main.rs");
    let other_file = guard.path.join("lib.rs");
    let src = "use std::fmt;\n// aé🦀\nfn add(a: i32, b: i32) -> i32 { a + b }\n";
    fs::write(&main_file, src).unwrap();
    fs::write(&other_file, "pub fn helper() {}\n").unwrap();
    let main_uri = path_to_uri(&main_file).unwrap();
    let other_uri = path_to_uri(&other_file).unwrap();

    let (client_read, mut server_write) = std::io::pipe().unwrap();
    let (mut server_read, client_write) = std::io::pipe().unwrap();
    let (ev_tx, ev_rx) = mpsc::channel();
    let (init_tx, init_rx) = mpsc::channel::<serde_json::Value>();

    let server_thread = thread::spawn(move || {
        let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
        let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
        assert_eq!(init_val["method"], "initialize");
        let _ = init_tx.send(init_val.clone());

        let init_resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": init_val["id"],
            "result": {
                "capabilities": {
                    "positionEncoding": "utf-16",
                    "referencesProvider": true,
                    "implementationProvider": true,
                    "typeDefinitionProvider": true,
                    "workspaceSymbolProvider": true,
                    "signatureHelpProvider": {
                        "triggerCharacters": ["(", ","]
                    },
                    "inlayHintProvider": true,
                    "documentHighlightProvider": true,
                    "semanticTokensProvider": {
                        "legend": {
                            "tokenTypes": ["keyword", "function", "parameter", "type", "variable"],
                            "tokenModifiers": ["declaration", "readonly"]
                        },
                        "full": true
                    },
                    "callHierarchyProvider": true,
                    "typeHierarchyProvider": true,
                    "foldingRangeProvider": true,
                    "documentRangeFormattingProvider": true,
                    "codeActionProvider": { "resolveProvider": true }
                }
            }
        });
        transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
            .unwrap();

        let mut prepared_call_item: Option<serde_json::Value> = None;
        let mut prepared_type_item: Option<serde_json::Value> = None;

        while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
            let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
            match val["method"].as_str() {
                Some("textDocument/references") => {
                    assert_eq!(val["params"]["context"]["includeDeclaration"], true);
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [
                            {
                                "uri": main_uri.as_str(),
                                "range": { "start": { "line": 1, "character": 6 }, "end": { "line": 1, "character": 7 } }
                            },
                            {
                                "uri": other_uri.as_str(),
                                "range": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 13 } }
                            }
                        ]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("textDocument/implementation") => {
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": {
                            "uri": other_uri.as_str(),
                            "range": { "start": { "line": 0, "character": 4 }, "end": { "line": 0, "character": 6 } }
                        }
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("textDocument/typeDefinition") => {
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [{
                            "targetUri": other_uri.as_str(),
                            "targetRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 18 } },
                            "targetSelectionRange": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 13 } }
                        }]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("workspace/symbol") => {
                    assert_eq!(val["params"]["query"], "add");
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [
                            {
                                "name": "add",
                                "kind": 12,
                                "containerName": "math",
                                "location": {
                                    "uri": main_uri.as_str(),
                                    "range": { "start": { "line": 2, "character": 3 }, "end": { "line": 2, "character": 6 } }
                                }
                            },
                            {
                                "name": "helper_unranged",
                                "kind": 12,
                                "location": { "uri": other_uri.as_str() }
                            }
                        ]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("textDocument/signatureHelp") => {
                    assert_eq!(val["params"]["context"]["triggerCharacter"], "(");
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": {
                            "activeSignature": 0,
                            "activeParameter": 1,
                            "signatures": [{
                                "label": "fn add(a: i32, b: i32) -> i32",
                                "documentation": "Adds two ints",
                                "parameters": [
                                    { "label": "a: i32" },
                                    { "label": [15, 21], "documentation": { "kind": "markdown", "value": "second operand" } }
                                ]
                            }]
                        }
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("textDocument/inlayHint") => {
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [
                            {
                                "position": { "line": 2, "character": 34 },
                                "label": "a: ",
                                "kind": 2,
                                "paddingRight": true
                            },
                            {
                                "position": { "line": 2, "character": 25 },
                                "label": [{ "value": ": i32" }],
                                "kind": 1,
                                "paddingLeft": true
                            }
                        ]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("textDocument/documentHighlight") => {
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [
                            { "range": { "start": { "line": 2, "character": 7 }, "end": { "line": 2, "character": 8 } }, "kind": 3 },
                            { "range": { "start": { "line": 2, "character": 34 }, "end": { "line": 2, "character": 35 } }, "kind": 2 },
                            { "range": { "start": { "line": 2, "character": 15 }, "end": { "line": 2, "character": 16 } }, "kind": 1 }
                        ]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("textDocument/semanticTokens/full") => {
                    // Line 2: "fn add(a: i32, b: i32) -> i32 { a + b }"
                    // token 1: line 2, start 3, len 3 ("add"), type 1 ("function"), mod 1 ("declaration")
                    // token 2: delta_line 0, delta_start 4 (col 7), len 1 ("a"), type 2 ("parameter"), mod 0
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": {
                            "resultId": "sem-1",
                            "data": [2, 3, 3, 1, 1, 0, 4, 1, 2, 0]
                        }
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("textDocument/prepareCallHierarchy") => {
                    let item = serde_json::json!({
                        "name": "add",
                        "kind": 12,
                        "detail": "fn(i32, i32) -> i32",
                        "uri": main_uri.as_str(),
                        "range": { "start": { "line": 2, "character": 0 }, "end": { "line": 2, "character": 41 } },
                        "selectionRange": { "start": { "line": 2, "character": 3 }, "end": { "line": 2, "character": 6 } },
                        "data": { "id": 77 }
                    });
                    prepared_call_item = Some(item.clone());
                    let resp =
                        serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": [item] });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("callHierarchy/incomingCalls") => {
                    assert_eq!(val["params"]["item"]["data"]["id"], 77);
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [{
                            "from": {
                                "name": "helper",
                                "kind": 12,
                                "uri": other_uri.as_str(),
                                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 18 } },
                                "selectionRange": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 13 } }
                            },
                            "fromRanges": [{ "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 13 } }]
                        }]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("callHierarchy/outgoingCalls") => {
                    assert_eq!(val["params"]["item"], prepared_call_item.clone().unwrap());
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [{
                            "to": {
                                "name": "callee",
                                "kind": 12,
                                "uri": other_uri.as_str(),
                                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 18 } },
                                "selectionRange": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 13 } }
                            },
                            "fromRanges": [{ "start": { "line": 2, "character": 34 }, "end": { "line": 2, "character": 35 } }]
                        }]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("textDocument/prepareTypeHierarchy") => {
                    let item = serde_json::json!({
                        "name": "MyStruct",
                        "kind": 23,
                        "uri": main_uri.as_str(),
                        "range": { "start": { "line": 2, "character": 0 }, "end": { "line": 2, "character": 10 } },
                        "selectionRange": { "start": { "line": 2, "character": 3 }, "end": { "line": 2, "character": 6 } },
                        "data": { "tid": 99 }
                    });
                    prepared_type_item = Some(item.clone());
                    let resp =
                        serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": [item] });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("typeHierarchy/supertypes") => {
                    assert_eq!(val["params"]["item"], prepared_type_item.clone().unwrap());
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [{
                            "name": "BaseTrait",
                            "kind": 11,
                            "uri": other_uri.as_str(),
                            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 18 } },
                            "selectionRange": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 13 } }
                        }]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("typeHierarchy/subtypes") => {
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [{
                            "name": "DerivedImpl",
                            "kind": 5,
                            "uri": other_uri.as_str(),
                            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 18 } },
                            "selectionRange": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 13 } }
                        }]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("textDocument/rangeFormatting") => {
                    assert_eq!(val["params"]["range"]["start"]["line"], 2);
                    assert_eq!(val["params"]["range"]["end"]["line"], 2);
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [{
                            "range": { "start": { "line": 2, "character": 32 }, "end": { "line": 2, "character": 37 } },
                            "newText": "a + b"
                        }]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("textDocument/codeAction") => {
                    assert_eq!(
                        val["params"]["context"]["only"],
                        serde_json::json!(["source.organizeImports"])
                    );
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [{
                            "title": "Organize Imports",
                            "kind": "source.organizeImports",
                            "data": { "resolve": true }
                        }]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("codeAction/resolve") => {
                    assert_eq!(val["params"]["data"]["resolve"], true);
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": {
                            "title": "Organize Imports",
                            "kind": "source.organizeImports",
                            "edit": {
                                "changes": {
                                    main_uri.as_str(): [{
                                        "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 13 } },
                                        "newText": "use std::fmt::{self};"
                                    }]
                                }
                            }
                        }
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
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

    let init_req = init_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let caps = &init_req["params"]["capabilities"];
    assert!(caps["workspace"]["symbol"].is_object());
    let td = &caps["textDocument"];
    assert!(td["references"].is_object());
    assert_eq!(td["implementation"]["linkSupport"], true);
    assert_eq!(td["typeDefinition"]["linkSupport"], true);
    assert_eq!(
        td["signatureHelp"]["signatureInformation"]["parameterInformation"]["labelOffsetSupport"],
        true
    );
    assert!(td["inlayHint"].is_object());
    assert!(td["documentHighlight"].is_object());
    assert_eq!(td["semanticTokens"]["requests"]["full"], true);
    assert!(td["callHierarchy"].is_object());
    assert!(td["typeHierarchy"].is_object());
    assert!(td["foldingRange"].is_object());
    assert!(td["rangeFormatting"].is_object());
    assert!(
        td["codeAction"]["codeActionLiteralSupport"]["codeActionKind"]["valueSet"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "source.organizeImports")
    );

    assert!(matches!(
        ev_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        LspEvent::Initialized {
            position_encoding: PositionEncoding::Utf16
        }
    ));
    assert_eq!(client.state(), ClientState::Ready);
    assert!(client.supports_references());
    assert!(client.supports_implementation());
    assert!(client.supports_type_definition());
    assert!(client.supports_workspace_symbols());
    assert!(client.supports_signature_help());
    assert_eq!(client.signature_help_trigger_chars(), &["(", ","]);
    assert!(client.supports_inlay_hints());
    assert!(client.supports_document_highlight());
    assert!(client.supports_semantic_tokens());
    assert!(client.supports_call_hierarchy());
    assert!(client.supports_type_hierarchy());
    assert!(client.supports_range_formatting());
    assert!(client.supports_folding_range());
    let legend = client.semantic_tokens_legend().unwrap().clone();
    assert_eq!(legend.token_types[1], "function");

    client.did_open(&main_file, "rust", src);

    // 1. References (including UTF-16 surrogate emoji column conversion: "// aé🦀" -> char 5!)
    let refs_id = client.request_references(&main_file, 2, 3).unwrap();
    let targets = recv_until(&ev_rx, |ev| match ev {
        LspEvent::ReferencesResult {
            request_id,
            targets,
            error,
        } if *request_id == refs_id => {
            assert!(error.is_none());
            Some(targets.clone())
        }
        _ => None,
    });
    assert_eq!(targets.len(), 2);
    assert_eq!(
        targets[0],
        LocationTarget {
            path: normalize_path(&main_file),
            line: 1,
            col: 5, // UTF-16 col 6 after "// aé🦀" is char col 5!
        }
    );
    assert_eq!(targets[1].path, normalize_path(&other_file));

    // 2. Implementation & Type Definition
    let impl_id = client.request_implementation(&main_file, 2, 3).unwrap();
    let impl_targets = recv_until(&ev_rx, |ev| match ev {
        LspEvent::ImplementationResult {
            request_id,
            targets,
            error,
        } if *request_id == impl_id => {
            assert!(error.is_none());
            Some(targets.clone())
        }
        _ => None,
    });
    assert_eq!(impl_targets.len(), 1);
    assert_eq!(impl_targets[0].col, 4);

    let td_id = client.request_type_definition(&main_file, 2, 3).unwrap();
    let td_targets = recv_until(&ev_rx, |ev| match ev {
        LspEvent::TypeDefinitionResult {
            request_id,
            targets,
            error,
        } if *request_id == td_id => {
            assert!(error.is_none());
            Some(targets.clone())
        }
        _ => None,
    });
    assert_eq!(td_targets.len(), 1);
    assert_eq!(td_targets[0].col, 7);

    // 3. Workspace Symbols (Flat + Nested without range)
    let ws_id = client.request_workspace_symbols("add").unwrap();
    let ws_syms = recv_until(&ev_rx, |ev| match ev {
        LspEvent::WorkspaceSymbolsResult {
            request_id,
            symbols,
            error,
        } if *request_id == ws_id => {
            assert!(error.is_none());
            Some(symbols.clone())
        }
        _ => None,
    });
    assert_eq!(ws_syms.len(), 2);
    assert_eq!(ws_syms[0].name, "add");
    assert_eq!(ws_syms[0].container_name.as_deref(), Some("math"));
    assert_eq!(ws_syms[0].kind_tag, "fn");
    assert_eq!(ws_syms[1].name, "helper_unranged");
    assert_eq!(ws_syms[1].target.line, 0);

    // 4. Signature Help (LabelOffsets + Simple)
    let sh_id = client
        .request_signature_help_with_trigger(&main_file, 2, 7, Some("("))
        .unwrap();
    let sh_info = recv_until(&ev_rx, |ev| match ev {
        LspEvent::SignatureHelpResult {
            request_id,
            info,
            error,
        } if *request_id == sh_id => {
            assert!(error.is_none());
            info.clone()
        }
        _ => None,
    });
    assert_eq!(sh_info.active_parameter, Some(1));
    assert_eq!(sh_info.signatures[0].parameters[0].label, "a: i32");
    assert_eq!(sh_info.signatures[0].parameters[1].label, "b: i32");
    assert_eq!(
        sh_info.signatures[0].parameters[1].documentation.as_deref(),
        Some("second operand")
    );

    // 5. Inlay Hints
    let ih_id = client.request_inlay_hints(&main_file, 0, 2).unwrap();
    let hints = recv_until(&ev_rx, |ev| match ev {
        LspEvent::InlayHintsResult {
            request_id,
            path,
            hints,
            error,
        } if *request_id == ih_id => {
            assert!(error.is_none());
            assert_eq!(*path, normalize_path(&main_file));
            Some(hints.clone())
        }
        _ => None,
    });
    assert_eq!(hints.len(), 2);
    assert_eq!(hints[0].col_utf16, 25);
    assert_eq!(hints[0].label, ": i32");
    assert_eq!(hints[0].kind, InlayHintKind::Type);
    assert!(hints[0].padding_left);
    assert_eq!(hints[1].col_utf16, 34);
    assert_eq!(hints[1].label, "a: ");
    assert_eq!(hints[1].kind, InlayHintKind::Parameter);
    assert!(hints[1].padding_right);

    // 6. Document Highlight
    let dh_id = client.request_document_highlight(&main_file, 2, 7).unwrap();
    let highlights = recv_until(&ev_rx, |ev| match ev {
        LspEvent::DocumentHighlightResult {
            request_id,
            highlights,
            error,
            ..
        } if *request_id == dh_id => {
            assert!(error.is_none());
            Some(highlights.clone())
        }
        _ => None,
    });
    assert_eq!(highlights.len(), 3);
    assert_eq!(highlights[0].kind, DocumentHighlightKind::Write);
    assert_eq!(highlights[1].kind, DocumentHighlightKind::Text);
    assert_eq!(highlights[2].kind, DocumentHighlightKind::Read);

    // 7. Semantic Tokens + Decode + Overlay onto SyntaxHighlighter
    let st_id = client.request_semantic_tokens_full(&main_file).unwrap();
    let (sem_data, result_id) = recv_until(&ev_rx, |ev| match ev {
        LspEvent::SemanticTokensResult {
            request_id,
            data,
            result_id,
            error,
            ..
        } if *request_id == st_id => {
            assert!(error.is_none());
            Some((data.clone(), result_id.clone()))
        }
        _ => None,
    });
    assert_eq!(result_id.as_deref(), Some("sem-1"));
    let sem_spans = decode_semantic_tokens_data(&sem_data, src, &legend, PositionEncoding::Utf16);
    assert_eq!(sem_spans.len(), 2);
    assert_eq!(&src[sem_spans[0].start_byte..sem_spans[0].end_byte], "add");
    assert_eq!(sem_spans[0].kind, HighlightKind::Function);
    assert_eq!(&src[sem_spans[1].start_byte..sem_spans[1].end_byte], "a");
    assert_eq!(sem_spans[1].kind, HighlightKind::Variable);

    let doc = Document::from_text_with_language(src, Language::Rust);
    let mut hl = SyntaxHighlighter::new();
    let line2_base = hl.highlight_line_spans(&doc, 2..3).pop().unwrap();
    let line2_start = doc.rope().line_to_byte(2);
    let line2_len = doc.line_str(2).map_or(0, |s| s.len());
    let merged = merge_semantic_tokens_for_line(&line2_base, line2_start, line2_len, &sem_spans);
    assert!(!merged.is_empty());
    let flat_merged = merge_semantic_tokens(&[(0..src.len(), HighlightKind::Variable)], &sem_spans);
    assert!(
        flat_merged
            .iter()
            .any(|(r, k)| *k == HighlightKind::Function && &src[r.clone()] == "add")
    );

    // 8. Call Hierarchy (Prepare -> Incoming -> Outgoing)
    let ch_prep = client.request_call_hierarchy(&main_file, 2, 3).unwrap();
    let ch_roots: Vec<HierarchyItemInfo> = recv_until(&ev_rx, |ev| match ev {
        LspEvent::CallHierarchyResult {
            request_id,
            items,
            error,
        } if *request_id == ch_prep => {
            assert!(error.is_none());
            Some(items.clone())
        }
        _ => None,
    });
    assert_eq!(ch_roots.len(), 1);
    assert_eq!(ch_roots[0].name, "add");

    let ch_in = client
        .request_call_hierarchy_incoming(&ch_roots[0])
        .unwrap();
    let in_items = recv_until(&ev_rx, |ev| match ev {
        LspEvent::CallHierarchyResult {
            request_id,
            items,
            error,
        } if *request_id == ch_in => {
            assert!(error.is_none());
            Some(items.clone())
        }
        _ => None,
    });
    assert_eq!(in_items[0].name, "helper");

    let ch_out = client
        .request_call_hierarchy_outgoing(&ch_roots[0])
        .unwrap();
    let out_items = recv_until(&ev_rx, |ev| match ev {
        LspEvent::CallHierarchyResult {
            request_id,
            items,
            error,
        } if *request_id == ch_out => {
            assert!(error.is_none());
            Some(items.clone())
        }
        _ => None,
    });
    assert_eq!(out_items[0].name, "callee");

    // 9. Type Hierarchy (Prepare -> Supertypes -> Subtypes)
    let th_prep = client.request_type_hierarchy(&main_file, 2, 3).unwrap();
    let th_roots = recv_until(&ev_rx, |ev| match ev {
        LspEvent::TypeHierarchyResult {
            request_id,
            items,
            error,
        } if *request_id == th_prep => {
            assert!(error.is_none());
            Some(items.clone())
        }
        _ => None,
    });
    assert_eq!(th_roots[0].name, "MyStruct");

    let th_sup = client
        .request_type_hierarchy_supertypes(&th_roots[0])
        .unwrap();
    let sup_items = recv_until(&ev_rx, |ev| match ev {
        LspEvent::TypeHierarchyResult {
            request_id,
            items,
            error,
        } if *request_id == th_sup => {
            assert!(error.is_none());
            Some(items.clone())
        }
        _ => None,
    });
    assert_eq!(sup_items[0].name, "BaseTrait");

    let th_sub = client
        .request_type_hierarchy_subtypes(&th_roots[0])
        .unwrap();
    let sub_items = recv_until(&ev_rx, |ev| match ev {
        LspEvent::TypeHierarchyResult {
            request_id,
            items,
            error,
        } if *request_id == th_sub => {
            assert!(error.is_none());
            Some(items.clone())
        }
        _ => None,
    });
    assert_eq!(sub_items[0].name, "DerivedImpl");

    // 10. Range Formatting
    let rf_id = client
        .request_range_formatting(&main_file, 2, 0, 2, 39, 4, true, 1500)
        .unwrap();
    let rf_edits = recv_until(&ev_rx, |ev| match ev {
        LspEvent::FormatResult {
            request_id,
            edits,
            timed_out,
            error,
        } if *request_id == rf_id => {
            assert!(!*timed_out);
            assert!(error.is_none());
            Some(edits.clone())
        }
        _ => None,
    });
    assert_eq!(rf_edits.len(), 1);
    assert_eq!(rf_edits[0].new_text, "a + b");

    // 11. Organize Imports (including codeAction/resolve fallback)
    let oi_id = client.request_organize_imports(&main_file).unwrap();
    let oi_edits = recv_until(&ev_rx, |ev| match ev {
        LspEvent::OrganizeImportsResult {
            request_id,
            edits,
            error,
        } if *request_id == oi_id => {
            assert!(error.is_none());
            Some(edits.clone())
        }
        _ => None,
    });
    assert_eq!(oi_edits.len(), 1);
    let organized = apply_utf16_edits_to_str(src, &oi_edits).unwrap();
    assert!(organized.starts_with("use std::fmt::{self};"));

    client.shutdown();
    server_thread.join().unwrap();
}

#[test]
fn utf8_and_utf32_position_encoding_parity_across_new_lsp_features() {
    for (enc_str, expected_enc) in [
        ("utf-8", PositionEncoding::Utf8),
        ("utf-32", PositionEncoding::Utf32),
    ] {
        let guard = TempDirGuard::new("enc_parity");
        let file = guard.path.join("enc.rs");
        // "aé🦀x" ->
        // char cols: a=0, é=1, 🦀=2, x=3
        // utf-8 byte cols: a=0..1, é=1..3, 🦀=3..7, x=7..8
        // utf-16 cols: a=0..1, é=1..2, 🦀=2..4, x=4..5
        // utf-32 cols: a=0..1, é=1..2, 🦀=2..3, x=3..4
        let src = "// aé🦀x\nfn f() {}\n";
        fs::write(&file, src).unwrap();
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
                        "referencesProvider": true,
                        "inlayHintProvider": true,
                        "documentHighlightProvider": true,
                        "semanticTokensProvider": {
                            "legend": {
                                "tokenTypes": ["comment", "variable"],
                                "tokenModifiers": []
                            },
                            "full": true
                        }
                    }
                }
            });
            transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
                .unwrap();

            let x_col = if expected_enc == PositionEncoding::Utf8 {
                10u32
            } else {
                6u32
            };

            while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
                let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
                match val["method"].as_str() {
                    Some("textDocument/references") => {
                        // Request sent at line 0, char col 6 ('x') -> UTF-8: 10, UTF-32: 6
                        assert_eq!(val["params"]["position"]["character"], x_col);
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [{
                                "uri": file_uri.as_str(),
                                "range": { "start": { "line": 0, "character": x_col }, "end": { "line": 0, "character": x_col + 1 } }
                            }]
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("textDocument/inlayHint") => {
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [{
                                "position": { "line": 0, "character": x_col },
                                "label": ": hint",
                                "kind": 1
                            }]
                        });
                        transport::write_message(
                            &mut server_write,
                            &serde_json::to_vec(&resp).unwrap(),
                        )
                        .unwrap();
                    }
                    Some("textDocument/documentHighlight") => {
                        let resp = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [{
                                "range": {
                                    "start": { "line": 0, "character": x_col },
                                    "end": { "line": 0, "character": x_col + 1 }
                                },
                                "kind": 2
                            }]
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
                                "data": [0, x_col, 1, 1, 0]
                            }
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
            ev_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            LspEvent::Initialized {
                position_encoding: expected_enc
            }
        );

        client.did_open(&file, "rust", src);

        // References: char col 6 is 'x'
        let ref_id = client.request_references(&file, 0, 6).unwrap();
        let ref_targets = recv_until(&ev_rx, |ev| match ev {
            LspEvent::ReferencesResult {
                request_id,
                targets,
                ..
            } if *request_id == ref_id => Some(targets.clone()),
            _ => None,
        });
        assert_eq!(ref_targets[0].col, 6);

        // Inlay hints: normalized to UTF-16 col 7 ("// aé🦀" = 3 + 1 + 1 + 2 = 7 UTF-16 units)
        let ih_id = client.request_inlay_hints(&file, 0, 1).unwrap();
        let ih = recv_until(&ev_rx, |ev| match ev {
            LspEvent::InlayHintsResult {
                request_id, hints, ..
            } if *request_id == ih_id => Some(hints.clone()),
            _ => None,
        });
        assert_eq!(ih[0].col_utf16, 7);

        // Document highlight: normalized to UTF-16 cols 7..8
        let dh_id = client.request_document_highlight(&file, 0, 6).unwrap();
        let dh = recv_until(&ev_rx, |ev| match ev {
            LspEvent::DocumentHighlightResult {
                request_id,
                highlights,
                ..
            } if *request_id == dh_id => Some(highlights.clone()),
            _ => None,
        });
        assert_eq!(dh[0].start_utf16, 7);
        assert_eq!(dh[0].end_utf16, 8);

        // Semantic tokens: byte slice resolves to "x"
        let st_id = client.request_semantic_tokens_full(&file).unwrap();
        let data = recv_until(&ev_rx, |ev| match ev {
            LspEvent::SemanticTokensResult {
                request_id, data, ..
            } if *request_id == st_id => Some(data.clone()),
            _ => None,
        });
        let legend = client.semantic_tokens_legend().unwrap();
        let spans = decode_semantic_tokens_data(&data, src, legend, expected_enc);
        assert_eq!(spans.len(), 1);
        assert_eq!(&src[spans[0].start_byte..spans[0].end_byte], "x");
        assert_eq!(client.position_encoding(), expected_enc);

        client.shutdown();
        server_thread.join().unwrap();
    }
}

#[test]
fn manager_supports_and_route_helpers_fail_safely_when_disconnected() {
    let mut manager = LspManager::new();
    let rs = PathBuf::from("/tmp/nonexistent_s2.rs");
    assert!(!manager.supports_references(LspServerKind::Rust));
    assert!(!manager.supports_implementation(LspServerKind::Rust));
    assert!(!manager.supports_type_definition(LspServerKind::Rust));
    assert!(!manager.supports_workspace_symbols(LspServerKind::Rust));
    assert!(!manager.supports_signature_help(LspServerKind::Rust));
    assert!(!manager.supports_inlay_hints(LspServerKind::Rust));
    assert!(!manager.supports_document_highlight(LspServerKind::Rust));
    assert!(!manager.supports_semantic_tokens(LspServerKind::Rust));
    assert!(!manager.supports_call_hierarchy(LspServerKind::Rust));
    assert!(!manager.supports_type_hierarchy(LspServerKind::Rust));
    assert!(!manager.supports_range_formatting(LspServerKind::Rust));
    assert!(!manager.supports_folding_range(LspServerKind::Rust));
    assert!(
        manager
            .signature_help_trigger_chars_for(LspServerKind::Rust)
            .is_empty()
    );
    assert!(
        manager
            .semantic_tokens_legend_for(LspServerKind::Rust)
            .is_none()
    );

    assert!(manager.route_references(&rs, 0, 0).is_none());
    assert!(manager.route_implementation(&rs, 0, 0).is_none());
    assert!(manager.route_type_definition(&rs, 0, 0).is_none());
    assert!(
        manager
            .route_workspace_symbols(LspServerKind::Rust, "foo")
            .is_none()
    );
    assert!(manager.route_workspace_symbols_all("foo").is_empty());
    assert!(manager.route_signature_help(&rs, 0, 0, None).is_none());
    assert!(manager.route_inlay_hints(&rs, 0, 10).is_none());
    assert!(manager.route_document_highlight(&rs, 0, 0).is_none());
    assert!(manager.route_semantic_tokens_full(&rs).is_none());
    assert!(manager.route_call_hierarchy(&rs, 0, 0).is_none());
    assert!(manager.route_type_hierarchy(&rs, 0, 0).is_none());
    assert!(
        manager
            .route_range_formatting(&rs, 0, 0, 1, 0, 4, true, 500)
            .is_none()
    );
    assert!(manager.route_organize_imports(&rs).is_none());
    assert_eq!(manager.position_encoding_for(LspServerKind::Rust), None);
    assert_eq!(manager.position_encoding_for_path(&rs), None);
}

#[test]
fn organize_imports_command_only_executes_workspace_command() {
    let guard = TempDirGuard::new("org_cmd");
    let file_direct = guard.path.join("direct.ts");
    let file_resolved = guard.path.join("resolved.ts");
    let file_err = guard.path.join("err.ts");
    let src = "import { b, a } from './m';\n";
    fs::write(&file_direct, src).unwrap();
    fs::write(&file_resolved, src).unwrap();
    fs::write(&file_err, src).unwrap();
    let uri_direct = path_to_uri(&file_direct).unwrap();
    let uri_resolved = path_to_uri(&file_resolved).unwrap();
    let uri_err = path_to_uri(&file_err).unwrap();

    let (client_read, mut server_write) = std::io::pipe().unwrap();
    let (mut server_read, client_write) = std::io::pipe().unwrap();
    let (ev_tx, ev_rx) = mpsc::channel();
    let (exec_tx, exec_rx) = mpsc::channel::<serde_json::Value>();

    let uri_direct_srv = uri_direct.clone();
    let uri_resolved_srv = uri_resolved.clone();

    let server_thread = thread::spawn(move || {
        let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
        let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
        let init_resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": init_val["id"],
            "result": {
                "capabilities": {
                    "positionEncoding": "utf-16",
                    "codeActionProvider": { "resolveProvider": true },
                    "executeCommandProvider": { "commands": ["_ts.organizeImports"] }
                }
            }
        });
        transport::write_message(&mut server_write, &serde_json::to_vec(&init_resp).unwrap())
            .unwrap();

        while let Ok(Some(msg_bytes)) = transport::read_message(&mut server_read) {
            let val: serde_json::Value = serde_json::from_slice(&msg_bytes).unwrap();
            match val["method"].as_str() {
                Some("textDocument/codeAction") => {
                    let uri = val["params"]["textDocument"]["uri"].as_str().unwrap();
                    let resp = if uri == uri_direct_srv.as_str() {
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [{
                                "title": "Organize Imports",
                                "kind": "source.organizeImports",
                                "command": {
                                    "title": "Organize Imports",
                                    "command": "_ts.organizeImports",
                                    "arguments": [uri]
                                }
                            }]
                        })
                    } else if uri == uri_resolved_srv.as_str() {
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [{
                                "title": "Organize Imports",
                                "kind": "source.organizeImports",
                                "data": { "uri": uri }
                            }]
                        })
                    } else {
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": [{
                                "title": "Organize Imports",
                                "kind": "source.organizeImports",
                                "command": {
                                    "title": "Fail Organize",
                                    "command": "_ts.failOrganize",
                                    "arguments": [uri_err.as_str()]
                                }
                            }]
                        })
                    };
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("codeAction/resolve") => {
                    let uri = val["params"]["data"]["uri"].as_str().unwrap();
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": {
                            "title": "Organize Imports",
                            "kind": "source.organizeImports",
                            "command": {
                                "title": "Organize Imports",
                                "command": "_ts.organizeImportsResolved",
                                "arguments": [uri]
                            }
                        }
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("workspace/executeCommand") => {
                    let _ = exec_tx.send(val["params"].clone());
                    let cmd = val["params"]["command"].as_str().unwrap();
                    let resp = if cmd == "_ts.failOrganize" {
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "error": { "code": -32000, "message": "organize command failed" }
                        })
                    } else {
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": val["id"],
                            "result": null
                        })
                    };
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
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

    // Ensure lazy didOpen via ensure_doc_loaded infers non-Rust/JSON/TOML/MD languageId ("typescript").
    let r1 = client.request_organize_imports(&file_direct).unwrap();
    let (edits1, err1) = recv_until(&ev_rx, |ev| match ev {
        LspEvent::OrganizeImportsResult {
            request_id,
            edits,
            error,
        } if *request_id == r1 => Some((edits.clone(), error.clone())),
        _ => None,
    });
    assert!(edits1.is_empty());
    assert!(err1.is_none());
    let exec1 = exec_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(exec1["command"], "_ts.organizeImports");
    assert_eq!(exec1["arguments"][0], uri_direct.as_str());

    // Command-only result returned after codeAction/resolve also dispatches workspace/executeCommand.
    let r2 = client.request_organize_imports(&file_resolved).unwrap();
    let (edits2, err2) = recv_until(&ev_rx, |ev| match ev {
        LspEvent::OrganizeImportsResult {
            request_id,
            edits,
            error,
        } if *request_id == r2 => Some((edits.clone(), error.clone())),
        _ => None,
    });
    assert!(edits2.is_empty());
    assert!(err2.is_none());
    let exec2 = exec_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(exec2["command"], "_ts.organizeImportsResolved");
    assert_eq!(exec2["arguments"][0], uri_resolved.as_str());

    // Command execution error propagates cleanly to OrganizeImportsResult.
    let r3 = client.request_organize_imports(&file_err).unwrap();
    let err3 = recv_until(&ev_rx, |ev| match ev {
        LspEvent::OrganizeImportsResult {
            request_id, error, ..
        } if *request_id == r3 => error.clone(),
        _ => None,
    });
    assert_eq!(err3, "organize command failed");
    let _ = exec_rx.recv_timeout(Duration::from_secs(2)).unwrap();

    client.shutdown();
    server_thread.join().unwrap();
}

#[test]
fn hierarchy_cache_clears_on_did_close_and_lazy_open_infers_full_language_ids() {
    let guard = TempDirGuard::new("hier_close");
    let py_file = guard.path.join("app.py");
    let src = "def greet():\n    return 1\n";
    fs::write(&py_file, src).unwrap();
    let py_uri = path_to_uri(&py_file).unwrap();

    let (client_read, mut server_write) = std::io::pipe().unwrap();
    let (mut server_read, client_write) = std::io::pipe().unwrap();
    let (ev_tx, ev_rx) = mpsc::channel();
    let (opened_tx, opened_rx) = mpsc::channel::<String>();

    let server_thread = thread::spawn(move || {
        let init_bytes = transport::read_message(&mut server_read).unwrap().unwrap();
        let init_val: serde_json::Value = serde_json::from_slice(&init_bytes).unwrap();
        let init_resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": init_val["id"],
            "result": {
                "capabilities": {
                    "positionEncoding": "utf-16",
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
                Some("textDocument/didOpen") => {
                    if let Some(lang) = val["params"]["textDocument"]["languageId"].as_str() {
                        let _ = opened_tx.send(lang.to_string());
                    }
                }
                Some("textDocument/prepareCallHierarchy") => {
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [{
                            "name": "greet",
                            "kind": 12,
                            "uri": py_uri.as_str(),
                            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 1, "character": 12 } },
                            "selectionRange": { "start": { "line": 0, "character": 4 }, "end": { "line": 0, "character": 9 } }
                        }]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
                    .unwrap();
                }
                Some("textDocument/prepareTypeHierarchy") => {
                    let resp = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": val["id"],
                        "result": [{
                            "name": "MyCls",
                            "kind": 5,
                            "uri": py_uri.as_str(),
                            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 1, "character": 12 } },
                            "selectionRange": { "start": { "line": 0, "character": 4 }, "end": { "line": 0, "character": 9 } }
                        }]
                    });
                    transport::write_message(
                        &mut server_write,
                        &serde_json::to_vec(&resp).unwrap(),
                    )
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

    let ch_id = client.request_call_hierarchy(&py_file, 0, 4).unwrap();
    assert_eq!(
        opened_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        "python"
    );
    let ch_items = recv_until(&ev_rx, |ev| match ev {
        LspEvent::CallHierarchyResult {
            request_id, items, ..
        } if *request_id == ch_id => Some(items.clone()),
        _ => None,
    });
    assert_eq!(ch_items.len(), 1);

    let th_id = client.request_type_hierarchy(&py_file, 0, 4).unwrap();
    let th_items = recv_until(&ev_rx, |ev| match ev {
        LspEvent::TypeHierarchyResult {
            request_id, items, ..
        } if *request_id == th_id => Some(items.clone()),
        _ => None,
    });
    assert_eq!(th_items.len(), 1);

    // Closing the document evicts cached hierarchy items for that path.
    client.did_close(&py_file);

    let in_id = client
        .request_call_hierarchy_incoming(&ch_items[0])
        .unwrap();
    let in_err = recv_until(&ev_rx, |ev| match ev {
        LspEvent::CallHierarchyResult {
            request_id, error, ..
        } if *request_id == in_id => error.clone(),
        _ => None,
    });
    assert_eq!(in_err, "call hierarchy item not prepared");

    let sup_id = client
        .request_type_hierarchy_supertypes(&th_items[0])
        .unwrap();
    let sup_err = recv_until(&ev_rx, |ev| match ev {
        LspEvent::TypeHierarchyResult {
            request_id, error, ..
        } if *request_id == sup_id => error.clone(),
        _ => None,
    });
    assert_eq!(sup_err, "type hierarchy item not prepared");

    client.shutdown();
    server_thread.join().unwrap();
}
