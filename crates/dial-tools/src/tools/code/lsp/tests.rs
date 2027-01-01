#![cfg(test)]
//! End-to-end tests of the client and the tool against an in-process fake language server
//! talking over a unix socket pair: real framing, real threads, no external binaries.

use crate::config::tools::lsp::LspConfig;

use super::client::{Client, ServerOptions, Timeouts, UnsettledRequest};
use super::framing::{read_message, write_message};
use super::*;
use crate::config::tools::lsp::LspServerConfig;
use crate::config::types::Config;
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

type Log = Arc<Mutex<Vec<Value>>>;

fn fast() -> Timeouts {
    Timeouts {
        initialize: Duration::from_secs(5),
        request: Duration::from_secs(5),
        shutdown: Duration::from_millis(500),
        diagnostics: Duration::from_secs(3),
        settle: Duration::from_millis(50),
    }
}

fn reply(out: &mut UnixStream, id: &Value, result: Value) {
    let _ = write_message(out, &json!({"jsonrpc": "2.0", "id": id, "result": result}));
}

fn publish(out: &mut UnixStream, uri: &Value, text: &str) {
    let diagnostics: Vec<Value> = text
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("ERROR"))
        .map(|(n, _)| {
            json!({"range": {"start": {"line": n, "character": 0}, "end": {"line": n, "character": 5}},
                   "severity": 1, "source": "fake", "message": "found ERROR"})
        })
        .collect();
    let _ = write_message(
        out,
        &json!({
            "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
            "params": {"uri": uri, "diagnostics": diagnostics},
        }),
    );
}

/// A language server that echoes positions, so tests can see exactly what the client sent.
fn serve(stream: UnixStream, log: Log) {
    serve_with_rename(stream, log, || Value::Null);
}

fn serve_with_rename(stream: UnixStream, log: Log, mut rename: impl FnMut() -> Value) {
    let mut out = stream.try_clone().unwrap();
    let mut input = BufReader::new(stream);
    while let Ok(Some(message)) = read_message(&mut input) {
        log.lock().push(message.clone());
        let params = &message["params"];
        let uri = &params["textDocument"]["uri"];
        let position = params["position"].clone();
        let here = json!({"uri": uri, "range": {"start": position, "end": position}});
        let (Some(method), id) = (message["method"].as_str(), message.get("id").cloned()) else {
            continue;
        };
        match (method, id) {
            ("workspace/willRenameFiles", Some(id)) => reply(&mut out, &id, rename()),
            ("initialize", Some(id)) if params["initializationOptions"]["bare"] == true => {
                reply(&mut out, &id, json!({"capabilities": {}}))
            }
            ("initialize", Some(id)) => reply(
                &mut out,
                &id,
                json!({"capabilities": {"documentFormattingProvider": true, "codeActionProvider": true,
                    "completionProvider": {}, "signatureHelpProvider": {}, "callHierarchyProvider": true, "typeDefinitionProvider": true,
                    "workspace": {"fileOperations": {"willRename": {"filters": [{"pattern": {"glob": "**/*"}}]}}}}}),
            ),
            ("initialized", None) => {
                let _ = write_message(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": "cfg", "method": "workspace/configuration", "params": {"items": [{}, {}]}}),
                );
                let _ = write_message(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": 99, "method": "window/workDoneProgress/create", "params": {"token": "t"}}),
                );
            }
            ("textDocument/didOpen", None) => publish(
                &mut out,
                &params["textDocument"]["uri"],
                params["textDocument"]["text"].as_str().unwrap(),
            ),
            ("textDocument/didChange", None) => publish(
                &mut out,
                uri,
                params["contentChanges"][0]["text"].as_str().unwrap(),
            ),
            (
                "textDocument/definition"
                | "textDocument/implementation"
                | "textDocument/typeDefinition",
                Some(id),
            ) => reply(&mut out, &id, here),
            ("textDocument/codeAction", Some(id)) => {
                // Quick fixes for the diagnostic sent in the context; a refactor and a disabled fix
                // are offered too and must not be named.
                let fixes = if params["context"]["diagnostics"][0]["message"] == "found ERROR" {
                    json!([
                        {"title": "Extract function", "kind": "refactor.extract"},
                        {"title": "Delete line", "kind": "quickfix"},
                        {"title": "Unavailable fix", "kind": "quickfix", "disabled": {"reason": "no"}},
                        {"title": "Remove ERROR", "kind": "quickfix", "isPreferred": true},
                    ])
                } else {
                    json!([])
                };
                reply(&mut out, &id, fixes)
            }
            ("textDocument/references", Some(id)) => {
                reply(&mut out, &id, json!([here.clone(), here]))
            }
            ("textDocument/hover", Some(id))
                if uri.as_str().is_some_and(|uri| uri.ends_with("busy.fk")) =>
            {
                // An indexing server: progress has begun and hover has nothing yet.
                let _ = write_message(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "method": "$/progress",
                        "params": {"token": "index", "value": {"kind": "begin", "title": "indexing"}}}),
                );
                reply(&mut out, &id, Value::Null)
            }
            ("textDocument/hover", Some(id)) => reply(
                &mut out,
                &id,
                json!({"contents": {"kind": "markdown", "value": "hover!"}}),
            ),
            ("textDocument/documentSymbol", Some(id)) => reply(
                &mut out,
                &id,
                json!([{"name": "thing", "kind": 12, "location": {"uri": uri, "range": here["range"]}}]),
            ),
            ("workspace/symbol", Some(id)) => {
                let name = format!("sym-{}", params["query"].as_str().unwrap());
                reply(
                    &mut out,
                    &id,
                    json!([{"name": name, "kind": 12, "location": {"uri": "file:///elsewhere/x.fk"}}]),
                )
            }
            ("textDocument/rename", Some(id)) => {
                let edit = json!({"range": here["range"], "newText": params["newName"]});
                reply(
                    &mut out,
                    &id,
                    json!({"changes": {uri.as_str().unwrap(): [edit]}}),
                )
            }
            ("textDocument/formatting", Some(id)) => {
                // Formatting inserts a header once: a document that already carries it has no edits left.
                let current = uri
                    .as_str()
                    .and_then(path_from_uri)
                    .and_then(|path| std::fs::read_to_string(path).ok())
                    .unwrap_or_default();
                let edits = if current.starts_with("// formatted") {
                    json!([])
                } else {
                    json!([{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "// formatted\n"}])
                };
                reply(&mut out, &id, edits)
            }
            ("textDocument/completion", Some(id)) => reply(
                &mut out,
                &id,
                json!({"isIncomplete": false, "items": [
                    {"label": "alpha", "kind": 3, "detail": "fn alpha()"},
                    {"label": "beta"}]}),
            ),
            ("textDocument/signatureHelp", Some(id)) => reply(
                &mut out,
                &id,
                json!({"signatures": [{"label": "f(a, b)", "documentation": "adds"}, {"label": "f(a)"}],
                    "activeSignature": 0, "activeParameter": 1}),
            ),
            ("textDocument/prepareCallHierarchy", Some(id)) => {
                let item = json!({"name": "target", "kind": 12, "uri": uri, "range": here["range"], "selectionRange": here["range"]});
                reply(&mut out, &id, json!([item]))
            }
            ("callHierarchy/incomingCalls", Some(id)) => {
                let from = json!({"name": "caller", "kind": 12, "uri": params["item"]["uri"], "range": call_site(), "selectionRange": call_site()});
                let mut calls = vec![json!({"from": from, "fromRanges": [call_site()]})];
                let uri = params["item"]["uri"].as_str().unwrap();
                if let Some(root) = uri.strip_suffix("covered.fk") {
                    let test = json!({"name": "checks_target", "kind": 12, "uri": format!("{root}tests/covered.fk"), "range": call_site(), "selectionRange": call_site()});
                    calls.push(json!({"from": test, "fromRanges": [call_site()]}));
                }
                reply(&mut out, &id, json!(calls))
            }
            ("callHierarchy/outgoingCalls", Some(id)) => {
                let to = json!({"name": "helper", "kind": 12, "uri": params["item"]["uri"], "range": call_site(), "selectionRange": call_site()});
                reply(
                    &mut out,
                    &id,
                    json!([{"to": to, "fromRanges": [{"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 5}}]}]),
                )
            }
            ("test/fail", Some(id)) => {
                let _ = write_message(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "boom"}}),
                );
            }
            ("test/never", Some(_)) => {}
            ("test/hangup", Some(_)) => return,
            ("shutdown", Some(id)) => reply(&mut out, &id, Value::Null),
            ("exit", None) => return,
            (_, Some(id)) => {
                let _ = write_message(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "nope"}}),
                );
            }
            _ => {}
        }
    }
}

fn fake_client(root: &Path, timeouts: Timeouts) -> (Client, Log) {
    fake_client_with(root, timeouts, ServerOptions::default())
}

fn fake_client_with(root: &Path, timeouts: Timeouts, options: ServerOptions) -> (Client, Log) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let log = Log::default();
    let server_log = Arc::clone(&log);
    thread::spawn(move || serve(theirs, server_log));
    let input = ours.try_clone().unwrap();
    let client = Client::connect(
        "fake",
        root,
        Box::new(input),
        Box::new(ours),
        None,
        timeouts,
        options,
    )
    .unwrap();
    (client, log)
}

fn methods(log: &Log) -> Vec<String> {
    log.lock()
        .iter()
        .filter_map(|m| m["method"].as_str().map(str::to_owned))
        .collect()
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn project() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    (dir, ws)
}

#[test]
fn handshake_announces_the_project_and_answers_server_requests() {
    let (_dir, ws) = project();
    let (_client, log) = fake_client(ws.root(), fast());
    let init = log.lock()[0].clone();
    assert_eq!(init["method"], "initialize");
    assert_eq!(init["params"]["rootUri"], uri_from_path(ws.root()));
    wait_until("replies to the server's requests", || {
        let log = log.lock();
        let answer = |id: Value| {
            log.iter()
                .find(|m| m["id"] == id && m.get("method").is_none())
                .cloned()
        };
        answer(json!("cfg")).is_some_and(|m| m["result"] == json!([null, null]))
            && answer(json!(99)).is_some_and(|m| m["result"].is_null() && m.get("error").is_none())
    });
    assert!(methods(&log).contains(&"initialized".to_string()));
}

#[test]
fn concurrent_requests_receive_their_own_responses() {
    let (_dir, ws) = project();
    let (client, _log) = fake_client(ws.root(), fast());
    thread::scope(|scope| {
        for n in 0..16 {
            let client = &client;
            scope.spawn(move || {
                let result = client
                    .request("workspace/symbol", json!({"query": n.to_string()}))
                    .unwrap();
                assert_eq!(result[0]["name"], format!("sym-{n}"));
            });
        }
    });
}

#[test]
fn server_errors_timeouts_and_exits_become_errors() {
    let (_dir, ws) = project();
    let timeouts = Timeouts {
        request: Duration::from_millis(200),
        ..fast()
    };
    let (client, log) = fake_client(ws.root(), timeouts);

    let error = client
        .request("test/fail", Value::Null)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("-32000") && error.contains("boom"),
        "{error}"
    );

    let error = client.request("test/never", Value::Null).unwrap_err();
    assert!(error.is::<UnsettledRequest>(), "{error:#}");
    let error = format!("{error:#}");
    assert!(error.contains("did not answer test/never"), "{error}");
    wait_until("cancel notification", || {
        methods(&log).contains(&"$/cancelRequest".to_string())
    });

    let error = client.request("test/hangup", Value::Null).unwrap_err();
    assert!(error.is::<UnsettledRequest>(), "{error:#}");
    let error = format!("{error:#}");
    assert!(error.contains("exited"), "{error}");
    wait_until("client to notice the exit", || !client.is_alive());
    assert!(
        client
            .request("textDocument/hover", Value::Null)
            .unwrap_err()
            .to_string()
            .contains("exited")
    );
}

#[test]
fn documents_are_opened_once_changed_on_edit_and_closed_when_deleted() {
    let (dir, ws) = project();
    let (client, log) = fake_client(ws.root(), fast());
    let (a, b) = (ws.root().join("a.fk"), ws.root().join("b.fk"));

    assert!(client.sync_document(&a, "fake", "one").unwrap());
    assert!(
        !client.sync_document(&a, "fake", "one").unwrap(),
        "unchanged content sends nothing"
    );
    assert!(client.sync_document(&a, "fake", "two").unwrap());
    std::fs::write(&b, "bee").unwrap();
    assert!(client.sync_document(&b, "fake", "bee").unwrap());

    std::fs::write(&b, "bee, edited").unwrap();
    std::fs::remove_file(&a).ok();
    client.refresh_open_documents(&dir.path().join("elsewhere"));
    wait_until("didClose and didChange", || {
        let m = methods(&log);
        m.contains(&"textDocument/didClose".to_string())
            && m.iter().filter(|m| *m == "textDocument/didChange").count() == 2
    });

    let log = log.lock();
    let change_to_b = log
        .iter()
        .rev()
        .find(|m| m["method"] == "textDocument/didChange")
        .unwrap();
    assert_eq!(change_to_b["params"]["textDocument"]["version"], 2);
    assert_eq!(
        change_to_b["params"]["contentChanges"][0]["text"],
        "bee, edited"
    );
    let open = log
        .iter()
        .find(|m| m["method"] == "textDocument/didOpen")
        .unwrap();
    assert_eq!(open["params"]["textDocument"]["languageId"], "fake");
    assert_eq!(open["params"]["textDocument"]["version"], 1);
}

#[test]
fn diagnostics_wait_for_a_publish_after_the_change_and_none_means_timeout() {
    let (_dir, ws) = project();
    let timeouts = Timeouts {
        diagnostics: Duration::from_millis(300),
        ..fast()
    };
    let (client, _log) = fake_client(ws.root(), timeouts);
    let path = ws.root().join("a.fk");

    let mark = client.diagnostics_mark(&path);
    let fresh = client
        .sync_document(&path, "fake", "ok\nERROR here")
        .unwrap();
    let items = client.diagnostics(&path, mark, fresh).expect("published");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["range"]["start"]["line"], 1);

    // Fixing the file must yield the new (empty) list, not the stale one.
    let mark = client.diagnostics_mark(&path);
    let fresh = client.sync_document(&path, "fake", "ok").unwrap();
    assert_eq!(client.diagnostics(&path, mark, fresh), Some(vec![]));

    // Unchanged document: the last publish is returned immediately.
    let mark = client.diagnostics_mark(&path);
    assert_eq!(client.diagnostics(&path, mark, false), Some(vec![]));

    // A document the server never published for: nothing arrives in time.
    assert_eq!(
        client.diagnostics(&ws.root().join("never.fk"), 0, true),
        None
    );
}

#[test]
fn dropping_the_client_runs_shutdown_then_exit() {
    let (_dir, ws) = project();
    let (client, log) = fake_client(ws.root(), fast());
    drop(client);
    wait_until("exit notification", || {
        methods(&log).last().is_some_and(|m| m == "exit")
    });
    let m = methods(&log);
    assert_eq!(&m[m.len() - 2..], ["shutdown", "exit"]);
}

// ---- the tool ----

struct Harness {
    _dir: tempfile::TempDir,
    ws: Workspace,
    tool: LspTool,
    starts: Arc<AtomicUsize>,
    logs: Arc<Mutex<Vec<Log>>>,
}

impl Harness {
    fn new() -> Self {
        Self::with_launch_error(None)
    }

    fn with_launch_error(error: Option<&'static str>) -> Self {
        let (dir, ws) = project();
        let config = LspConfig {
            servers: BTreeMap::from([(
                "fake".to_string(),
                LspServerConfig {
                    program: PathBuf::from("/bin/sh"),
                    args: Some(vec![]),
                    extensions: Some(vec!["fk".into()]),
                    ..LspServerConfig::default()
                },
            )]),
            ..LspConfig::default()
        };
        let (starts, logs) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(Mutex::new(Vec::new())),
        );
        let (counter, collected) = (Arc::clone(&starts), Arc::clone(&logs));
        let tool = LspTool::with_launcher(
            &config,
            Box::new(move |_server, root, _cancel| {
                counter.fetch_add(1, Ordering::SeqCst);
                if let Some(error) = error {
                    anyhow::bail!(error);
                }
                let (client, log) = fake_client(root, fast());
                collected.lock().push(log);
                Ok(client)
            }),
        );
        Self {
            _dir: dir,
            ws,
            tool,
            starts,
            logs,
        }
    }

    fn write(&self, rel: &str, content: &str) {
        std::fs::write(self.ws.root().join(rel), content).unwrap();
    }

    fn call(&self, args: Value) -> ToolOutput {
        let config = Config::default();
        let original = crate::llm::ToolCall {
            id: "fixture".into(),
            name: "lsp".into(),
            arguments: args,
            malformed_arguments: false,
        };
        let authorize = crate::tools::testkit::authorize_in_workspace(&self.ws, "lsp");
        self.tool.call(
            &ToolContext {
                workspace: &self.ws,
                config: &config,
                mutation_authorizer: Some(&authorize),
                confirm: None,
            },
            &original.arguments,
        )
    }

    fn ok(&self, args: Value) -> String {
        let out = self.call(args);
        assert!(!out.is_error, "{}", out.text);
        out.text
    }

    fn err(&self, args: Value) -> String {
        let out = self.call(args);
        assert!(out.is_error, "expected an error, got {}", out.text);
        out.text
    }

    fn log(&self) -> Log {
        Arc::clone(&self.logs.lock()[0])
    }
}

#[test]
fn position_actions_send_utf16_columns_and_print_character_columns() {
    let h = Harness::new();
    h.write("a.fk", "😀 foo()\nlet x = 1\n");
    // `foo` is the third character but starts at UTF-16 offset 3.
    let by_symbol =
        h.ok(json!({"action": "definition", "path": "a.fk", "line": 1, "symbol": "foo"}));
    assert_eq!(by_symbol, "1 definition\na.fk:1:3  😀 foo()");
    let by_column = h.ok(json!({"action": "definition", "path": "a.fk", "line": 1, "column": 3}));
    assert_eq!(by_column, by_symbol);

    let sent = h
        .log()
        .lock()
        .iter()
        .rev()
        .find(|m| m["method"] == "textDocument/definition")
        .cloned()
        .unwrap();
    assert_eq!(
        sent["params"]["position"],
        json!({"line": 0, "character": 3})
    );
    assert_eq!(
        sent["params"]["textDocument"]["uri"],
        uri_from_path(&h.ws.root().join("a.fk"))
    );

    assert_eq!(
        h.ok(json!({"action": "references", "path": "a.fk", "line": 2, "symbol": "x"}))
            .lines()
            .next(),
        Some("1 reference"),
        "identical locations are de-duplicated"
    );
    assert!(
        h.ok(json!({"action": "type_definition", "path": "a.fk", "line": 2, "column": 1}))
            .starts_with("1 type definition")
    );
    assert!(
        h.ok(json!({"action": "implementation", "path": "a.fk", "line": 2, "column": 1}))
            .starts_with("1 implementation")
    );
    assert_eq!(
        h.ok(json!({"action": "hover", "path": "a.fk", "line": 1, "column": 1})),
        "hover!"
    );
}

#[test]
fn empty_hover_while_indexing_says_the_server_is_still_indexing() {
    let h = Harness::new();
    h.write("busy.fk", "x\n");
    let text = h.ok(json!({"action": "hover", "path": "busy.fk", "line": 1, "column": 1}));
    assert!(
        text.starts_with("no hover information yet") && text.contains("still indexing"),
        "{text}"
    );
}

#[test]
fn coincident_text_edits_preserve_server_order_and_reject_overlaps() {
    for resources in [false, true] {
        let h = Harness::new();
        h.write("a.fk", "abcdef\n");
        let (client, _) = fake_client(h.ws.root(), fast());
        let path = h.ws.root().join("a.fk");
        let extra = h.ws.root().join("extra.fk");
        let uri = uri_from_path(&path);
        let edit = |start, end, text| {
            json!({
                "range": {"start": {"line": 0, "character": start},
                          "end": {"line": 0, "character": end}},
                "newText": text
            })
        };
        let workspace_edit = |edits: Vec<Value>| {
            if resources {
                json!({"documentChanges": [
                    {"kind": "create", "uri": uri_from_path(&extra)},
                    {"textDocument": {"uri": uri, "version": null}, "edits": edits}
                ]})
            } else {
                json!({"changes": {uri.clone(): edits}})
            }
        };
        let snapshot = super::workspace_edit::Snapshot::capture(&h.ws).unwrap();
        for edits in [
            vec![edit(1, 3, "R"), edit(1, 1, "I")],
            vec![edit(1, 4, "R"), edit(2, 2, "I")],
            vec![edit(1, 4, "R"), edit(3, 5, "S")],
        ] {
            assert!(
                super::workspace_edit::Plan::prepare(
                    &h.ws,
                    &client,
                    &snapshot,
                    &workspace_edit(edits)
                )
                .is_err()
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "abcdef\n");
            assert!(!extra.exists());
        }
        let edits = vec![
            edit(5, 5, "Z"),
            edit(1, 1, "A"),
            edit(1, 1, "B"),
            edit(1, 3, "R"),
            edit(3, 3, "C"),
        ];
        let plan =
            super::workspace_edit::Plan::prepare(&h.ws, &client, &snapshot, &workspace_edit(edits))
                .unwrap();
        plan.commit(&h.ws, &snapshot).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "aABRCdeZf\n");
    }
}

#[test]
fn ordered_file_resources_share_transaction_and_refuse_overwriting_external_recovery() {
    let h = Harness::new();
    h.write("before.fk", "original\n");
    let (client, _) = fake_client(h.ws.root(), fast());
    let from = h.ws.root().join("before.fk");
    let to = h.ws.root().join("after.fk");
    let snapshot = super::workspace_edit::Snapshot::capture(&h.ws).unwrap();
    let edit = json!({"documentChanges":[
        {"kind":"rename","oldUri":uri_from_path(&from),"newUri":uri_from_path(&to)},
        {"textDocument":{"uri":uri_from_path(&to),"version":null},"edits":[
            {"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":8}},"newText":"rewritten"}
        ]}
    ]});
    let plan = super::workspace_edit::Plan::prepare(&h.ws, &client, &snapshot, &edit).unwrap();
    plan.commit(&h.ws, &snapshot).unwrap();
    assert!(!from.exists());
    assert_eq!(std::fs::read_to_string(&to).unwrap(), "rewritten\n");
    std::fs::write(&to, "external owner\n").unwrap();
    assert!(plan.revert(&h.ws).is_err());
    assert!(!from.exists());
    assert_eq!(std::fs::read_to_string(&to).unwrap(), "external owner\n");
}

#[test]
fn resource_create_edit_delete_batches_validate_every_target_before_publication() {
    let h = Harness::new();
    let (client, _) = fake_client(h.ws.root(), fast());
    let created = h.ws.root().join("new.fk");
    let snapshot = super::workspace_edit::Snapshot::capture(&h.ws).unwrap();
    let edit = json!({"documentChanges":[
        {"kind":"create","uri":uri_from_path(&created)},
        {"textDocument":{"uri":uri_from_path(&created),"version":null},"edits":[
            {"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"new source\n"}
        ]}
    ]});
    let plan = super::workspace_edit::Plan::prepare(&h.ws, &client, &snapshot, &edit).unwrap();
    plan.commit(&h.ws, &snapshot).unwrap();
    assert_eq!(std::fs::read_to_string(&created).unwrap(), "new source\n");
    let snapshot = super::workspace_edit::Snapshot::capture(&h.ws).unwrap();
    let delete = json!({"documentChanges":[{"kind":"delete","uri":uri_from_path(&created)}]});
    super::workspace_edit::Plan::prepare(&h.ws, &client, &snapshot, &delete)
        .unwrap()
        .commit(&h.ws, &snapshot)
        .unwrap();
    assert!(!created.exists());
    let escape = json!({"documentChanges":[
        {"kind":"create","uri":uri_from_path(&created)},
        {"kind":"create","uri":uri_from_path(&h.ws.root().parent().unwrap().join("escape.fk"))}
    ]});
    assert!(super::workspace_edit::Plan::prepare(&h.ws, &client, &snapshot, &escape).is_err());
    assert!(!created.exists());
}

#[test]
fn symbol_and_diagnostic_actions_format_server_results() {
    let h = Harness::new();
    h.write("a.fk", "fn thing() {}\nERROR\n");
    assert_eq!(
        h.ok(json!({"action": "document_symbols", "path": "a.fk"}))
            .lines()
            .last(),
        Some("1:1  function thing")
    );
    let found = h.ok(json!({"action": "workspace_symbols", "path": "a.fk", "query": "q"}));
    assert_eq!(found, "1 symbols\n/elsewhere/x.fk  function sym-q");
    let diagnostics = h.ok(json!({"action": "diagnostics", "path": "a.fk"}));
    assert_eq!(
        diagnostics,
        "1 diagnostics in a.fk (1 errors, 0 warnings)\na.fk:2:1  error[fake] found ERROR"
    );
}

#[test]
fn diagnostics_follow_edits_made_on_disk_between_calls() {
    let h = Harness::new();
    h.write("a.fk", "ERROR\n");
    assert!(
        h.ok(json!({"action": "diagnostics", "path": "a.fk"}))
            .starts_with("1 diagnostics")
    );
    h.write("a.fk", "fixed\n");
    assert_eq!(
        h.ok(json!({"action": "diagnostics", "path": "a.fk"})),
        "no diagnostics for a.fk"
    );
    let m = methods(&h.log());
    assert_eq!(m.iter().filter(|m| *m == "textDocument/didOpen").count(), 1);
    assert_eq!(
        m.iter().filter(|m| *m == "textDocument/didChange").count(),
        1
    );
}

#[test]
fn rename_preview_lists_edits_and_leaves_files_untouched() {
    let h = Harness::new();
    h.write("a.fk", "let old = 1\n");
    let text = h.ok(json!({"action": "rename_preview", "path": "a.fk", "line": 1, "symbol": "old", "new_name": "fresh"}));
    assert!(
        text.starts_with("rename preview, NOT applied: 1 edits in 1 files"),
        "{text}"
    );
    assert!(
        text.contains("a.fk:1:5-1:5 -> \"fresh\"  | let old = 1"),
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(h.ws.root().join("a.fk")).unwrap(),
        "let old = 1\n"
    );
}

#[test]
fn approval_is_needed_only_to_start_a_server() {
    let h = Harness::new();
    h.write("a.fk", "x\n");
    let args = json!({"action": "hover", "path": "a.fk", "line": 1, "column": 1});
    assert!(
        h.tool.needs_approval(&args),
        "first call would start the server"
    );
    h.ok(args.clone());
    assert!(
        !h.tool.needs_approval(&args),
        "running server needs no approval"
    );
    // Calls that can never start a server need none either.
    assert!(
        !h.tool
            .needs_approval(&json!({"action": "hover", "path": "a.unknownext"}))
    );
    assert!(!h.tool.needs_approval(&json!({"action": "hover"})));
}

#[test]
fn read_only_context_uses_running_server_but_never_launches_it() {
    let h = Harness::new();
    h.write("a.fk", "x\n");
    let args = json!({"action": "hover", "path": "a.fk", "line": 1, "column": 1});
    let config = Config::default();
    let ctx = ToolContext {
        workspace: &h.ws,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    let refused = h.tool.call(&ctx, &args);
    assert!(refused.is_error, "{}", refused.text);
    assert!(refused.text.contains("execution-controller authorization"));
    assert_eq!(h.starts.load(Ordering::SeqCst), 0);

    let expected = h.ok(args.clone());
    let output = h.tool.call(&ctx, &args);
    assert!(!output.is_error, "{}", output.text);
    assert_eq!(output.text, expected);
    assert_eq!(h.starts.load(Ordering::SeqCst), 1);
}

#[test]
fn discovered_bin_is_used_for_start_reload_and_fork() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let bins = tempfile::tempdir().unwrap();
    let program = "dial-test-standard-lsp";
    let executable = bins.path().join(program);
    std::fs::write(&executable, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = fake_config(false);
    config.servers.get_mut("fake").unwrap().program = program.into();
    let logs = Arc::default();
    let tool = owner_tool(&config, &logs);
    // Model a bin discovered by the authorized package-manager query without mutating PATH.
    tool.discovered_bins
        .lock()
        .unwrap()
        .push(bins.path().to_owned());
    std::fs::write(ws.root().join("a.fk"), "x\n").unwrap();
    for action in ["hover", "reload", "hover"] {
        let output = run_as(
            &*tool,
            &ws,
            json!({"action": action, "path": "a.fk", "line": 1, "column": 1}),
        );
        assert!(!output.is_error, "{action}: {}", output.text);
    }
    let child = tool.fork_session().unwrap();
    let child_ws = Workspace::new(dir.path()).unwrap();
    let output = run_as(
        &*child,
        &child_ws,
        json!({"action": "hover", "path": "a.fk", "line": 1, "column": 1}),
    );
    assert!(!output.is_error, "{}", output.text);
}

#[test]
fn servers_start_lazily_once_and_restart_after_dying() {
    let h = Harness::new();
    h.write("a.fk", "x\n");
    h.write("b.fk", "y\n");
    assert_eq!(
        h.starts.load(Ordering::SeqCst),
        0,
        "nothing starts before the first call"
    );
    h.ok(json!({"action": "hover", "path": "a.fk", "line": 1, "column": 1}));
    h.ok(json!({"action": "hover", "path": "b.fk", "line": 1, "column": 1}));
    assert_eq!(
        h.starts.load(Ordering::SeqCst),
        1,
        "one server per language, shared by files"
    );

    let client = Arc::clone(h.tool.running.lock().unwrap().get("fake").unwrap());
    assert!(client.request("test/hangup", Value::Null).is_err());
    wait_until("server death", || !client.is_alive());
    drop(client);
    let args = json!({"action": "hover", "path": "a.fk", "line": 1, "column": 1});
    assert!(
        h.tool.needs_approval(&args),
        "a dead server must be approved again"
    );
    assert_eq!(h.ok(args), "hover!");
    assert_eq!(h.starts.load(Ordering::SeqCst), 2);
}

#[test]
fn bad_requests_fail_clearly_without_starting_a_server() {
    let h = Harness::new();
    h.write("a.fk", "one line\n");
    std::fs::create_dir(h.ws.root().join("dir")).unwrap();
    let cases = [
        (json!({"action": "fly", "path": "a.fk"}), "unknown action"),
        (json!({"path": "a.fk"}), "action"),
        (json!({"action": "hover"}), "path"),
        (
            json!({"action": "hover", "path": "a.fk", "column": 1}),
            "line",
        ),
        (
            json!({"action": "hover", "path": "a.fk", "line": 1}),
            "column",
        ),
        (
            json!({"action": "hover", "path": "a.fk", "line": 9, "column": 1}),
            "out of range",
        ),
        (
            json!({"action": "hover", "path": "a.fk", "line": 1, "symbol": "zzz"}),
            "not found on line 1",
        ),
        (
            json!({"action": "hover", "path": "../outside.fk", "line": 1, "column": 1}),
            "escapes the workspace",
        ),
        (
            json!({"action": "hover", "path": "/etc/hosts", "line": 1, "column": 1}),
            "outside the workspace",
        ),
        (
            json!({"action": "hover", "path": "dir", "line": 1, "column": 1}),
            "not a file",
        ),
        (
            json!({"action": "hover", "path": "missing.fk", "line": 1, "column": 1}),
            "not a file",
        ),
        (
            json!({"action": "workspace_symbols", "path": "a.fk"}),
            "query",
        ),
        (
            json!({"action": "rename_preview", "path": "a.fk", "line": 1, "column": 1}),
            "new_name",
        ),
    ];
    for (args, expected) in cases {
        let error = h.err(args.clone());
        assert!(error.contains(expected), "{args}: {error}");
    }
    h.write("a.unknownext", "x");
    assert!(
        h.err(json!({"action": "hover", "path": "a.unknownext", "line": 1, "column": 1}))
            .contains("no language server")
    );
    assert_eq!(h.starts.load(Ordering::SeqCst), 0);
}

#[test]
fn a_server_that_fails_to_start_is_reported_and_retried() {
    let h = Harness::with_launch_error(Some("exec format error"));
    h.write("a.fk", "x\n");
    let args = json!({"action": "hover", "path": "a.fk", "line": 1, "column": 1});
    let error = h.err(args.clone());
    assert!(
        error.contains("could not start the fake language server")
            && error.contains("exec format error"),
        "{error}"
    );
    h.err(args);
    assert_eq!(
        h.starts.load(Ordering::SeqCst),
        2,
        "failures are not cached"
    );
}

#[test]
fn spawning_a_missing_program_is_an_error_not_a_panic() {
    let (_dir, ws) = project();
    let error = Client::spawn(
        "ghost",
        Path::new("/definitely/not/here"),
        &[],
        ws.root(),
        fast(),
        ServerOptions::default(),
    )
    .err()
    .unwrap();
    assert!(
        error.to_string().contains("/definitely/not/here"),
        "{error}"
    );
}

#[test]
fn schema_lists_every_action_and_requires_action() {
    let tool = LspTool::new(&LspConfig::default());
    let schema = tool.schema();
    let function = &schema["function"];
    assert_eq!(function["name"], "lsp");
    assert_eq!(function["parameters"]["required"], json!(["action"]));
    let actions = function["parameters"]["properties"]["action"]["enum"]
        .as_array()
        .unwrap();
    assert_eq!(actions.len(), ACTIONS.len());
    assert!(
        function["description"]
            .as_str()
            .unwrap()
            .contains("approval")
    );
    assert_eq!(
        function["parameters"]["properties"]["direction"]["enum"],
        json!(["incoming", "outgoing"])
    );
}

#[test]
fn rename_pairs_reject_missing_identical_and_existing_destinations() {
    let (dir, ws) = project();
    let root = dir.path();
    let error = rename_pairs(&ws, &root.join("missing.fk"), &root.join("x.fk")).unwrap_err();
    assert!(error.starts_with("source path does not exist"), "{error}");
    std::fs::write(root.join("a.fk"), "a").unwrap();
    std::fs::write(root.join("b.fk"), "b").unwrap();
    let a = root.join("a.fk");
    assert_eq!(
        rename_pairs(&ws, &a, &a).unwrap_err(),
        "source and destination paths are identical"
    );
    assert!(
        rename_pairs(&ws, &a, &root.join("b.fk"))
            .unwrap_err()
            .starts_with("destination already exists")
    );
    assert_eq!(
        rename_pairs(&ws, &a, &root.join("c.fk")).unwrap(),
        (vec![(a.clone(), root.join("c.fk"))], None)
    );
}

#[test]
fn rename_directories_expand_to_files_and_reject_untracked_entries() {
    let (dir, ws) = project();
    let root = dir.path();
    let from = root.join("src");
    let to = root.join("lib");
    std::fs::create_dir_all(from.join("inner")).unwrap();
    std::fs::write(from.join("a.fk"), "a").unwrap();
    std::fs::write(from.join("inner/b.fk"), "b").unwrap();
    assert_eq!(
        rename_pairs(&ws, &from, &to).unwrap().0,
        vec![
            (from.join("a.fk"), to.join("a.fk")),
            (from.join("inner/b.fk"), to.join("inner/b.fk")),
        ]
    );
    for (name, expected) in [
        (".git", "Git internals"),
        ("empty", "empty directory"),
        ("link", "non-regular entry"),
    ] {
        let path = from.join(name);
        if name == "link" {
            std::os::unix::fs::symlink("a.fk", &path).unwrap();
        } else {
            std::fs::create_dir(&path).unwrap();
        }
        let error = rename_pairs(&ws, &from, &to).unwrap_err();
        assert!(error.contains(expected), "{error}");
        if name == "link" {
            std::fs::remove_file(path).unwrap();
        } else {
            std::fs::remove_dir(path).unwrap();
        }
    }
    assert!(
        rename_pairs(&ws, &root.join("src"), &root.join("src/nested"))
            .unwrap_err()
            .starts_with("destination is inside")
    );
}

/// Real framing with a deterministic mutation while willRenameFiles is outstanding.
fn rename_tool(
    format_on_write: bool,
    hook: impl Fn() -> Value + Send + Sync + 'static,
) -> Arc<LspTool> {
    let hook = Arc::new(hook);
    Arc::new_cyclic(|owner| {
        let mut tool = LspTool::with_launcher(
            &fake_config(format_on_write),
            Box::new(move |_, root, _| {
                let (ours, theirs) = UnixStream::pair().unwrap();
                let hook = Arc::clone(&hook);
                thread::spawn(move || serve_with_rename(theirs, Log::default(), || hook()));
                Client::connect(
                    "fake",
                    root,
                    Box::new(ours.try_clone().unwrap()),
                    Box::new(ours),
                    None,
                    fast(),
                    ServerOptions::default(),
                )
            }),
        );
        tool.write_owner = Some(owner.clone());
        tool
    })
}

fn reference_edit(path: &Path) -> Value {
    json!({"changes": {text::uri_from_path(path): [{
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 3}},
        "newText": "new"
    }]}})
}

#[test]
fn rename_file_refuses_sources_changed_during_will_rename_even_without_text_edits() {
    for edits in [false, true] {
        let (_dir, ws) = project();
        let source = ws.root().join("a.fk");
        let reference = ws.root().join("ref.fk");
        std::fs::write(&source, "old").unwrap();
        std::fs::write(&reference, "old").unwrap();
        let changed = source.clone();
        let edit = reference_edit(&reference);
        let tool = rename_tool(false, move || {
            std::fs::write(&changed, "external change").unwrap();
            if edits { edit.clone() } else { Value::Null }
        });
        let out = run_as(
            &*tool,
            &ws,
            json!({"action": "rename_file", "path": "a.fk", "new_name": "b.fk"}),
        );
        assert!(out.is_error, "{}", out.text);
        assert!(
            out.text.contains("changed since the server request"),
            "{}",
            out.text
        );
        assert_eq!(std::fs::read_to_string(&source).unwrap(), "external change");
        assert_eq!(std::fs::read_to_string(&reference).unwrap(), "old");
        assert!(!ws.root().join("b.fk").exists());
    }
}

#[test]
fn rename_file_refuses_cross_file_edits_changed_during_will_rename() {
    let (_dir, ws) = project();
    let source = ws.root().join("a.fk");
    let reference = ws.root().join("ref.fk");
    std::fs::write(&source, "source").unwrap();
    std::fs::write(&reference, "old").unwrap();
    let changed = reference.clone();
    let edit = reference_edit(&reference);
    let tool = rename_tool(false, move || {
        std::fs::write(&changed, "external reference change").unwrap();
        edit.clone()
    });
    let out = run_as(
        &*tool,
        &ws,
        json!({"action": "rename_file", "path": "a.fk", "new_name": "b.fk"}),
    );
    assert!(out.is_error, "{}", out.text);
    assert!(
        out.text.contains("changed since the server request"),
        "{}",
        out.text
    );
    assert_eq!(std::fs::read_to_string(source).unwrap(), "source");
    assert_eq!(
        std::fs::read_to_string(reference).unwrap(),
        "external reference change"
    );
    assert!(!ws.root().join("b.fk").exists());
}

#[test]
fn rename_directory_refuses_a_child_added_during_will_rename() {
    for apply in [false, true] {
        let (_dir, ws) = project();
        let source = ws.root().join("src");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("a.fk"), "old").unwrap();
        let added = source.join("added.fk");
        let changed = added.clone();
        let tool = rename_tool(false, move || {
            std::fs::write(&changed, "external").unwrap();
            Value::Null
        });
        let out = run_as(
            &*tool,
            &ws,
            json!({"action": "rename_file", "path": "src", "new_name": "lib", "apply": apply}),
        );
        assert!(out.is_error, "{}", out.text);
        assert_eq!(std::fs::read_to_string(source.join("a.fk")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(&added).unwrap(), "external");
        assert!(!ws.root().join("lib").exists());
    }
}

#[test]
fn rename_directory_rolls_back_if_a_text_edit_observer_adds_a_child() {
    struct AddChild {
        reference: PathBuf,
        child: PathBuf,
    }
    impl crate::tools::WriteObserver for AddChild {
        fn before_write(&self, path: &Path) -> anyhow::Result<()> {
            if path == self.reference && !self.child.exists() {
                std::fs::write(&self.child, "external")?;
            }
            Ok(())
        }
    }

    let (_dir, ws) = project();
    let source = ws.root().join("src");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("a.fk"), "source").unwrap();
    let child = source.join("added.fk");
    let reference = ws.root().join("ref.fk");
    std::fs::write(&reference, "old").unwrap();
    let edit = reference_edit(&reference);
    let tool = rename_tool(true, move || edit.clone());
    let ws = ws.with_observer(Arc::new(AddChild {
        reference: reference.clone(),
        child: child.clone(),
    }));
    let out = run_as(
        &*tool,
        &ws,
        json!({"action": "rename_file", "path": "src", "new_name": "lib"}),
    );
    assert!(out.is_error, "{}", out.text);
    assert!(
        out.text.contains("text edits were restored"),
        "{}",
        out.text
    );
    assert_eq!(std::fs::read_to_string(&reference).unwrap(), "old");
    assert_eq!(std::fs::read_to_string(&child).unwrap(), "external");
    assert_eq!(
        std::fs::read_to_string(source.join("a.fk")).unwrap(),
        "source"
    );
    assert!(!ws.root().join("lib").exists());
}

#[test]
fn rename_formats_edited_file_at_its_final_path() {
    for (from, to, original, moved) in [
        ("a.fk", "b.fk", "a.fk", "b.fk"),
        ("src", "lib", "src/inner/a.fk", "lib/inner/a.fk"),
    ] {
        let (_dir, ws) = project();
        let original = ws.root().join(original);
        std::fs::create_dir_all(original.parent().unwrap()).unwrap();
        std::fs::write(&original, "old").unwrap();
        let edit = reference_edit(&original);
        let tool = rename_tool(true, move || edit.clone());
        let out = run_as(
            &*tool,
            &ws,
            json!({"action": "rename_file", "path": from, "new_name": to}),
        );
        assert!(!out.is_error, "{}", out.text);
        assert!(!ws.root().join(from).exists());
        assert_eq!(
            std::fs::read_to_string(ws.root().join(moved)).unwrap(),
            "// formatted\nnew"
        );
    }
}

struct DestinationAppears(PathBuf);

impl crate::tools::WriteObserver for DestinationAppears {
    fn before_write(&self, path: &Path) -> anyhow::Result<()> {
        if path == self.0 {
            std::fs::write(path, "external destination")?;
        }
        Ok(())
    }
}

#[test]
fn rename_file_destination_appearing_at_install_preserves_both_and_reverts_edits() {
    let (_dir, ws) = project();
    let source = ws.root().join("a.fk");
    let target = ws.root().join("b.fk");
    let reference = ws.root().join("ref.fk");
    std::fs::write(&source, "source").unwrap();
    std::fs::write(&reference, "old").unwrap();
    let edit = reference_edit(&reference);
    let tool = rename_tool(true, move || edit.clone());
    let ws = ws.with_observer(Arc::new(DestinationAppears(target.clone())));
    let out = run_as(
        &*tool,
        &ws,
        json!({"action": "rename_file", "path": "a.fk", "new_name": "b.fk"}),
    );
    assert!(out.is_error, "{}", out.text);
    assert!(
        out.text.contains("text edits were restored"),
        "{}",
        out.text
    );
    assert_eq!(std::fs::read_to_string(source).unwrap(), "source");
    assert_eq!(
        std::fs::read_to_string(target).unwrap(),
        "external destination"
    );
    assert_eq!(std::fs::read_to_string(reference).unwrap(), "old");
}

#[test]
fn rename_moves_reverse_completed_units_without_replacing_external_destinations() {
    let (_dir, ws) = project();
    let a = ws.root().join("a");
    let b = ws.root().join("b");
    let c = ws.root().join("c");
    let d = ws.root().join("d");
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&c, "c").unwrap();
    std::fs::write(&d, "external").unwrap();
    let error = move_units(&[(a.clone(), b.clone()), (c.clone(), d.clone())]).unwrap_err();
    assert!(error.contains("moved files were restored"), "{error}");
    assert_eq!(std::fs::read_to_string(a).unwrap(), "a");
    assert!(!b.exists());
    assert_eq!(std::fs::read_to_string(c).unwrap(), "c");
    assert_eq!(std::fs::read_to_string(d).unwrap(), "external");
}

#[test]
fn merged_workspace_edits_keep_every_server_edit_in_one_document_list() {
    assert_eq!(merge_workspace_edits(&[Value::Null]).unwrap(), Value::Null);
    let merged = merge_workspace_edits(&[
        json!({"changes": {"file:///a.fk": [{"newText": "x"}]}}),
        json!({"documentChanges": [{"textDocument": {"uri": "file:///b.fk", "version": 3}, "edits": []}]}),
    ])
    .unwrap();
    let entries = merged["documentChanges"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["textDocument"]["uri"], "file:///a.fk");
    assert_eq!(entries[1]["textDocument"]["version"], 3);
    assert!(merged.get("changes").is_none());
    assert!(merge_workspace_edits(&[json!({"changes": []})]).is_err());
}

// ---- write-through ownership and format-on-write ----

type Launcher = Box<
    dyn Fn(&super::servers::Resolved, &Path, &dyn Fn() -> bool) -> anyhow::Result<Client>
        + Send
        + Sync,
>;

/// Starts every server with a fake transport and keeps each server's transcript, in start order.
fn recording_launcher(logs: &Arc<Mutex<Vec<Log>>>) -> Launcher {
    let collected = Arc::clone(logs);
    Box::new(move |_server, root, _cancel| {
        let (client, log) = fake_client(root, fast());
        collected.lock().push(log);
        Ok(client)
    })
}

fn fake_config(format_on_write: bool) -> LspConfig {
    LspConfig {
        format_on_write,
        servers: BTreeMap::from([(
            "fake".to_string(),
            LspServerConfig {
                program: PathBuf::from("/bin/sh"),
                args: Some(vec![]),
                extensions: Some(vec!["fk".into()]),
                ..LspServerConfig::default()
            },
        )]),
        ..LspConfig::default()
    }
}

/// A tool that registers itself as the write-through owner, as the registered `lsp` tool does.
fn owner_tool(config: &LspConfig, logs: &Arc<Mutex<Vec<Log>>>) -> Arc<LspTool> {
    Arc::new_cyclic(|owner| {
        let mut tool = LspTool::with_launcher(config, recording_launcher(logs));
        tool.write_owner = Some(owner.clone());
        tool
    })
}

/// Runs `tool` against `ws` with approval granted for every mutation it asks about.
fn run_as(tool: &dyn Tool, ws: &Workspace, args: Value) -> ToolOutput {
    let config = Config::default();
    let authorize = |_: &str, _: &[PathBuf], _: bool| -> Result<(), String> { Ok(()) };
    tool.call(
        &ToolContext {
            workspace: ws,
            config: &config,
            mutation_authorizer: Some(&authorize),
            confirm: None,
        },
        &args,
    )
}

fn notices(log: &Log) -> usize {
    methods(log)
        .iter()
        .filter(|method| method.as_str() == "workspace/didChangeWatchedFiles")
        .count()
}

#[test]
fn forks_share_one_server_and_each_edit_reaches_it_once() {
    let dir = tempfile::tempdir().unwrap();
    let parent_ws = Workspace::new(dir.path()).unwrap();
    // A forked session over the same project has its own workspace instance but joins the
    // parent's server instead of indexing the project a second time.
    let child_ws = Workspace::new(dir.path()).unwrap();
    let logs: Arc<Mutex<Vec<Log>>> = Arc::default();
    let parent = owner_tool(&fake_config(false), &logs);
    let child = parent.fork_session().unwrap();
    let file = parent_ws.root().join("a.fk");
    std::fs::write(&file, "one\n").unwrap();
    let symbols = json!({"action": "document_symbols", "path": "a.fk"});
    assert!(!run_as(&*parent, &parent_ws, symbols.clone()).is_error);
    assert!(!run_as(&*child, &child_ws, symbols.clone()).is_error);
    assert_eq!(logs.lock().len(), 1, "the fork started a second server");
    let shared_log = Arc::clone(&logs.lock()[0]);

    // Each session publishes its own edits once; the shared server sees each edit once.
    std::fs::write(&file, "one\ntwo\n").unwrap();
    writethrough(&parent_ws, &[(file.clone(), 2)], WriteOrigin::Edit);
    wait_until("server notified of the parent edit", || {
        notices(&shared_log) == 1
    });
    writethrough(&child_ws, &[(file.clone(), 2)], WriteOrigin::Edit);
    wait_until("server notified of the fork edit", || {
        notices(&shared_log) == 2
    });

    // Dropping the fork releases only its binding; the parent keeps the server and its edits.
    drop(child);
    writethrough(&parent_ws, &[(file.clone(), 2)], WriteOrigin::Edit);
    wait_until("parent still notified after the fork is dropped", || {
        notices(&shared_log) == 3
    });
    assert_eq!(logs.lock().len(), 1);

    // Another root never receives this server.
    let other = tempfile::tempdir().unwrap();
    let other_ws = Workspace::new(other.path()).unwrap();
    std::fs::write(other_ws.root().join("a.fk"), "one\n").unwrap();
    let elsewhere = parent.fork_session().unwrap();
    assert!(!run_as(&*elsewhere, &other_ws, symbols).is_error);
    assert_eq!(
        logs.lock().len(),
        2,
        "another root reused this root's server"
    );
}

#[test]
fn cancelling_one_session_leaves_a_shared_servers_other_requests_running() {
    let (_dir, ws) = project();
    let (client, log) = fake_client(ws.root(), fast());
    let client = Arc::new(client);
    thread::scope(|scope| {
        let waiting = {
            let client = Arc::clone(&client);
            scope.spawn(move || client::with_owner(7, || client.request("test/never", json!({}))))
        };
        let cancelled = {
            let client = Arc::clone(&client);
            scope.spawn(move || client::with_owner(8, || client.request("test/never", json!({}))))
        };
        wait_until("both requests reached the server", || {
            methods(&log).iter().filter(|m| *m == "test/never").count() == 2
        });
        client.cancel_pending_requests(8);
        let error = cancelled.join().unwrap().unwrap_err();
        assert!(format!("{error:#}").contains("cancelled"), "{error:#}");
        assert!(
            !waiting.is_finished(),
            "another session's request was cancelled"
        );
        client.cancel_pending_requests(7);
        assert!(waiting.join().unwrap().is_err());
    });
}

#[test]
fn format_on_write_formats_once_and_observes_its_own_commit() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let logs: Arc<Mutex<Vec<Log>>> = Arc::default();
    let tool = owner_tool(&fake_config(true), &logs);
    let file = ws.root().join("a.fk");
    std::fs::write(&file, "one\n").unwrap();
    assert!(
        !run_as(
            &*tool,
            &ws,
            json!({"action": "document_symbols", "path": "a.fk"})
        )
        .is_error
    );
    std::fs::write(&file, "one\ntwo\n").unwrap();

    let notes = writethrough(&ws, &[(file.clone(), 2)], WriteOrigin::Edit);
    let log = Arc::clone(&logs.lock()[0]);
    let formats = methods(&log)
        .iter()
        .filter(|method| method.as_str() == "textDocument/formatting")
        .count();
    assert_eq!(
        formats, 1,
        "the formatter's own commit formatted again: {notes}"
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "// formatted\none\ntwo\n"
    );
    assert!(!notes.contains("[LSP format"), "{notes}");
    // The formatted commit was still observed: the server was synchronized to the final text.
    wait_until("server sees the formatted text", || {
        log.lock().iter().any(|m| {
            m["method"] == "textDocument/didChange"
                && m["params"]["contentChanges"][0]["text"] == "// formatted\none\ntwo\n"
        })
    });
}

/// A formatter runs after the commit, so results must describe the text it saved, and lines the
/// model never saw must not become editable.
#[test]
fn results_after_format_on_write_describe_the_saved_text() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let logs: Arc<Mutex<Vec<Log>>> = Arc::default();
    let tool = owner_tool(&fake_config(true), &logs);
    let file = ws.root().join("a.fk");
    std::fs::write(&file, "one\n").unwrap();
    let symbols = json!({"action": "document_symbols", "path": "a.fk"});
    assert!(!run_as(&*tool, &ws, symbols).is_error);
    std::fs::remove_file(&file).unwrap();
    let check = |output: &ToolOutput, saved: &str| {
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
        let hash = dial_core::sha256_hex(saved.as_bytes());
        assert!(output.text.contains(&hash), "{}", output.text);
        let tag = crate::tools::edit::hashline::tag_of(saved);
        assert!(
            output.text.contains(&format!("[a.fk#{tag}]")),
            "{}",
            output.text
        );
        assert!(
            !output.text.contains("no need to read it back"),
            "{}",
            output.text
        );
        let flags = ws.store().witness_flags(&file, saved);
        assert!(!flags[0], "the formatter's line was never shown");
        assert!(flags[1], "an untouched authored line stays editable");
        tag
    };

    let written =
        crate::tools::testkit::run(&ws, "write", json!({"path":"a.fk","content":"one\ntwo\n"}));
    let saved = "// formatted\none\ntwo\n";
    check(&written, saved);
    let receipt = &written.data.as_ref().unwrap()["files"][0];
    assert_eq!(receipt["bytes"], saved.len());
    assert_eq!(receipt["formatted"], true);
    assert!(written.text.contains("+// formatted"), "{}", written.text);

    // The fake formatter adds its header only to a file without one.
    std::fs::write(&file, "one\ntwo\n").unwrap();
    assert!(!crate::tools::testkit::run(&ws, "read", json!({"path":"a.fk"})).is_error);
    let tag = crate::tools::edit::hashline::tag_of("one\ntwo\n");
    let edited = crate::tools::testkit::run(
        &ws,
        "edit",
        json!({"input": format!("[a.fk#{tag}]\nPUT 1.=1:\n+ONE\n")}),
    );
    check(&edited, "// formatted\nONE\ntwo\n");
}

#[test]
fn format_on_write_leaves_exact_files_alone() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let logs: Arc<Mutex<Vec<Log>>> = Arc::default();
    let tool = owner_tool(&fake_config(true), &logs);
    let file = ws.root().join("a.fk");
    std::fs::write(&file, "one\n").unwrap();
    let symbols = json!({"action": "document_symbols", "path": "a.fk"});
    assert!(!run_as(&*tool, &ws, symbols).is_error);
    let paths = [(file.clone(), 2)];
    let exact = publish_commit(&ws, &paths, std::slice::from_ref(&file), WriteOrigin::Edit);
    assert!(exact.formatted.is_empty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\n");
    let formatted = publish_commit(&ws, &paths, &[], WriteOrigin::Edit).formatted;
    assert_eq!(formatted, [(file, "// formatted\none\n".to_owned())]);
}

#[test]
fn edit_results_list_only_errors_the_edit_introduced() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let logs: Arc<Mutex<Vec<Log>>> = Arc::default();
    let tool = owner_tool(&fake_config(false), &logs);
    let file = ws.root().join("a.fk");
    std::fs::write(&file, "ERROR one\nfine\n").unwrap();
    let symbols = json!({"action": "document_symbols", "path": "a.fk"});
    assert!(!run_as(&*tool, &ws, symbols).is_error);
    let client = lock(&tool.running).values().next().cloned().unwrap();
    wait_until("the pre-edit publish", || {
        client.diagnostics_mark(&file) > 0
    });

    std::fs::write(&file, "ERROR one\nfine\nERROR three\n").unwrap();
    let notes = writethrough(&ws, &[(file.clone(), 2)], WriteOrigin::Edit);
    assert!(
        notes.contains(
            "[LSP advisory, not verification] 1 new error(s) after this edit:\na.fk:3:1: found ERROR (quick fix: Remove ERROR; Delete line)\n"
        ),
        "{notes}"
    );
    assert!(
        !notes.contains("a.fk:1:1"),
        "a pre-existing error was reported: {notes}"
    );
    let requests: Vec<Value> = logs.lock()[0]
        .lock()
        .iter()
        .filter(|message| message["method"] == "textDocument/codeAction")
        .cloned()
        .collect();
    assert_eq!(requests.len(), 1, "one lookup per new error");
    assert_eq!(
        requests[0]["params"]["context"]["only"],
        json!(["quickfix"])
    );

    // Fewer errors than before: nothing new, and the fix is counted.
    std::fs::write(&file, "fine\nERROR one\n").unwrap();
    let notes = writethrough(&ws, &[(file.clone(), 2)], WriteOrigin::Edit);
    assert!(!notes.contains("new error"), "{notes}");
    assert!(
        notes.contains("[LSP advisory, not verification] 1 error(s) resolved by this edit\n"),
        "{notes}"
    );
    assert_eq!(super::new_errors_in(&notes), None, "{notes}");

    // Unchanged errors are neither new nor resolved.
    std::fs::write(&file, "ERROR one\nfine\n").unwrap();
    let notes = writethrough(&ws, &[(file.clone(), 2)], WriteOrigin::Edit);
    assert!(!notes.contains("LSP advisory"), "{notes}");

    // Many new errors are capped, and only the first few get quick-fix lookups.
    let many: String = (0..11).map(|n| format!("ERROR {n}\n")).collect();
    std::fs::write(&file, many).unwrap();
    let notes = writethrough(&ws, &[(file.clone(), 2)], WriteOrigin::Edit);
    assert!(notes.contains("10 new error(s)"), "{notes}");
    assert_eq!(notes.matches(": found ERROR").count(), 8, "{notes}");
    assert_eq!(notes.matches("(quick fix: ").count(), 3, "{notes}");
    assert!(notes.contains("... 2 more"), "{notes}");
    // The card and `dial watch` read the same block back.
    let (count, listed) = super::new_errors_in(&notes).unwrap();
    assert_eq!((count, listed.len()), (10, 8), "{notes}");
    assert!(listed.iter().all(|line| line.contains(": found ERROR")));
}

#[test]
fn new_errors_in_reads_back_the_advisory_block() {
    let note = super::new_errors_note(&["a.rs:1:2: bad".to_owned()], 2, true);
    assert!(
        note.contains("1 new error(s) after this edit (file had no earlier diagnostics; some may predate the edit); 2 resolved:\n"),
        "{note}"
    );
    let text = format!("Edited a.rs\n{note}\nmore output");
    assert_eq!(
        super::new_errors_in(&text),
        Some((1, vec!["a.rs:1:2: bad"]))
    );
    assert_eq!(super::new_errors_in("Edited a.rs\n"), None);
}

#[test]
fn edits_without_a_live_language_server_never_wait_for_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let logs: Arc<Mutex<Vec<Log>>> = Arc::default();
    let tool = owner_tool(&fake_config(false), &logs);
    // `status` binds the write-through owner without starting a server.
    assert!(!run_as(&*tool, &ws, json!({"action": "status"})).is_error);
    let file = ws.root().join("a.fk");
    std::fs::write(&file, "ERROR\n").unwrap();
    let started = Instant::now();
    let notes = writethrough(&ws, &[(file.clone(), 2)], WriteOrigin::Edit);
    assert!(notes.is_empty(), "{notes}");
    assert!(started.elapsed() < Duration::from_millis(500));
    assert!(logs.lock().is_empty(), "an edit started a language server");
}

#[test]
fn bounded_diagnostics_give_up_within_their_budget() {
    let (_dir, ws) = project();
    let (client, _log) = fake_client(ws.root(), fast());
    // Never synchronized, so the server never publishes for it.
    let path = ws.root().join("silent.fk");
    let started = Instant::now();
    let items = client.diagnostics_bounded(&path, 0, true, Duration::from_millis(200));
    assert!(items.is_none(), "{items:?}");
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn rename_and_code_action_apply_need_approval() {
    let tool = LspTool::new(&LspConfig::default());
    assert!(tool.needs_approval(&json!({"action": "rename"})));
    assert!(tool.needs_approval(&json!({"action": "code_action_apply"})));
}

#[test]
fn rename_move_rollback_does_not_replace_a_recreated_source() {
    let (_dir, ws) = project();
    let source = ws.root().join("source");
    let target = ws.root().join("target");
    std::fs::write(&source, "original").unwrap();
    // The failed second move creates a parent at the first source name, simulating another
    // writer recreating that name after it was moved. Rollback must not replace even an empty dir.
    let error = move_units(&[
        (source.clone(), target.clone()),
        (ws.root().join("missing"), source.join("nested")),
    ])
    .unwrap_err();
    assert!(error.contains("could not restore"), "{error}");
    assert!(source.is_dir());
    assert_eq!(std::fs::read_to_string(target).unwrap(), "original");
}

/// The range the fake server reports for call sites: the second line, first four characters.
fn call_site() -> Value {
    json!({"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 4}})
}

/// A server that advertises no optional capability, so first-class requests must refuse.
fn bare_launcher(logs: &Arc<Mutex<Vec<Log>>>) -> Launcher {
    let collected = Arc::clone(logs);
    Box::new(move |_server, root, _cancel| {
        let options = ServerOptions {
            init_options: json!({"bare": true}),
            ..ServerOptions::default()
        };
        let (client, log) = fake_client_with(root, fast(), options);
        collected.lock().push(log);
        Ok(client)
    })
}

#[test]
fn first_class_requests_refuse_servers_that_do_not_advertise_them() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    std::fs::write(ws.root().join("a.fk"), "alpha beta\n").unwrap();
    let logs: Arc<Mutex<Vec<Log>>> = Arc::default();
    let tool = LspTool::with_launcher(&fake_config(false), bare_launcher(&logs));
    let cases = [
        (
            json!({"action": "format", "path": "a.fk"}),
            "textDocument/formatting",
        ),
        (
            json!({"action": "completion", "path": "a.fk", "line": 1, "column": 1}),
            "textDocument/completion",
        ),
        (
            json!({"action": "signature_help", "path": "a.fk", "line": 1, "column": 1}),
            "textDocument/signatureHelp",
        ),
        (
            json!({"action": "call_hierarchy", "path": "a.fk", "line": 1, "column": 1}),
            "textDocument/prepareCallHierarchy",
        ),
    ];
    for (args, method) in cases.clone() {
        let out = run_as(&tool, &ws, args.clone());
        assert!(out.is_error, "{args} unexpectedly succeeded: {}", out.text);
        assert!(
            out.text.contains(&format!("does not advertise {method}")),
            "{}",
            out.text
        );
    }
    // The refusal happens before anything is sent: no first-class method reached the server.
    let sent = methods(&logs.lock()[0]);
    for (_, method) in cases {
        assert!(!sent.iter().any(|sent| sent == method), "{method} was sent");
    }
}

#[test]
fn completion_and_signature_help_send_the_cursor_and_render_the_answer() {
    let h = Harness::new();
    h.write("a.fk", "alpha beta\n");
    let completions = h.ok(json!({"action": "completion", "path": "a.fk", "line": 1, "column": 7}));
    assert_eq!(
        completions,
        "2 completions\nalpha  function  fn alpha()\nbeta"
    );
    let signature =
        h.ok(json!({"action": "signature_help", "path": "a.fk", "line": 1, "symbol": "beta"}));
    assert_eq!(
        signature,
        "2 signatures\n* f(a, b)\n    adds\n    active parameter: 1\n  f(a)"
    );
    // Columns reach the server as zero-based UTF-16 positions, for both forms of the cursor.
    let log = h.log();
    let sent = |method: &str| {
        log.lock()
            .iter()
            .rev()
            .find(|message| message["method"] == method)
            .map(|message| message["params"].clone())
            .unwrap_or_else(|| panic!("{method} was not sent"))
    };
    assert_eq!(
        sent("textDocument/completion")["position"],
        json!({"line": 0, "character": 6})
    );
    assert_eq!(
        sent("textDocument/signatureHelp")["position"],
        json!({"line": 0, "character": 6})
    );
}

#[test]
fn call_hierarchy_lists_callers_or_callees_of_the_prepared_item() {
    let h = Harness::new();
    h.write("a.fk", "alpha beta\ncall it\n");
    let incoming =
        h.ok(json!({"action": "call_hierarchy", "path": "a.fk", "line": 1, "column": 1}));
    assert_eq!(
        incoming,
        "1 caller of target\ncaller  call at a.fk:2:1  call it"
    );
    let outgoing = h.ok(json!({"action": "call_hierarchy", "path": "a.fk", "line": 1, "column": 1, "direction": "outgoing"}));
    assert_eq!(
        outgoing,
        "1 callee of target\nhelper  call at a.fk:1:1  alpha beta"
    );
    let log = h.log();
    let item_sent = |method: &str| {
        log.lock()
            .iter()
            .rev()
            .find(|message| message["method"] == method)
            .map(|message| message["params"]["item"]["name"].clone())
            .unwrap_or_else(|| panic!("{method} was not sent"))
    };
    assert_eq!(item_sent("callHierarchy/incomingCalls"), "target");
    assert_eq!(item_sent("callHierarchy/outgoingCalls"), "target");
}

#[test]
fn symbol_neighborhood_prepares_once_and_shows_both_directions() {
    let h = Harness::new();
    h.write("a.fk", "alpha beta\ncall it\n");
    let result =
        h.ok(json!({"action": "symbol_neighborhood", "path": "a.fk", "line": 1, "column": 1}));
    assert_eq!(
        result,
        "definition  a.fk:1:1  alpha beta\n\n1 caller of target\ncaller  call at a.fk:2:1  call it\n\n1 callee of target\nhelper  call at a.fk:1:1  alpha beta\n\n1 type definition\na.fk:1:1  alpha beta"
    );
    let log = h.log();
    let log = log.lock();
    let calls: Vec<_> = log
        .iter()
        .filter_map(|message| {
            let method = message["method"].as_str()?;
            (method == "textDocument/prepareCallHierarchy" || method.starts_with("callHierarchy/"))
                .then_some((method, &message["params"]["item"]))
        })
        .collect();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].0, "textDocument/prepareCallHierarchy");
    assert_eq!(calls[1].0, "callHierarchy/incomingCalls");
    assert_eq!(calls[2].0, "callHierarchy/outgoingCalls");
    assert_eq!(calls[1].1, calls[2].1);
}

#[test]
fn symbol_neighborhood_lists_test_callers_apart_from_other_callers() {
    let h = Harness::new();
    h.write("covered.fk", "alpha beta\ncall it\n");
    std::fs::create_dir(h.ws.root().join("tests")).unwrap();
    h.write("tests/covered.fk", "setup\ncheck it\n");
    let at = |action| json!({"action": action, "path": "covered.fk", "line": 1, "column": 1});
    let result = h.ok(at("symbol_neighborhood"));
    assert!(
        result.contains(
            "1 caller of target\ncaller  call at covered.fk:2:1  call it\n\n1 test caller of target\nchecks_target  call at tests/covered.fk:2:1  check it\n\n"
        ),
        "{result}"
    );
    // The single-direction query keeps one combined list.
    assert!(
        h.ok(at("call_hierarchy"))
            .starts_with("2 callers of target\n")
    );
}

#[test]
fn format_applies_the_server_edit_as_one_transaction_and_previews_without_writing() {
    let h = Harness::new();
    h.write("a.fk", "one\n");
    let file = h.ws.root().join("a.fk");
    let preview = h.ok(json!({"action": "format", "path": "a.fk", "apply": false}));
    assert!(
        preview.starts_with("Format preview (nothing written) for a.fk:"),
        "{preview}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\n");
    let applied = h.ok(json!({"action": "format", "path": "a.fk"}));
    assert!(applied.starts_with("Formatted a.fk:"), "{applied}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "// formatted\none\n"
    );
    let again = h.ok(json!({"action": "format", "path": "a.fk"}));
    assert!(again.contains("already formatted"), "{again}");
}

#[test]
fn format_needs_approval_unless_it_only_previews() {
    let h = Harness::new();
    h.write("a.fk", "one\n");
    assert!(
        h.tool
            .needs_approval(&json!({"action": "format", "path": "a.fk"}))
    );
    assert!(
        h.tool
            .needs_approval(&json!({"action": "format", "path": "a.fk", "apply": true}))
    );
    // The preview needs only the start approval, which the running server has already received.
    h.ok(json!({"action": "document_symbols", "path": "a.fk"}));
    assert!(
        !h.tool
            .needs_approval(&json!({"action": "format", "path": "a.fk", "apply": false}))
    );
}

#[test]
fn first_class_arguments_are_checked_before_any_server_starts() {
    let h = Harness::new();
    h.write("a.fk", "one\n");
    for (args, expected) in [
        (
            json!({"action": "completion", "path": "a.fk"}),
            "needs `line`",
        ),
        (
            json!({"action": "format", "path": "a.fk", "apply": "yes"}),
            "must be a boolean",
        ),
        (
            json!({"action": "call_hierarchy", "path": "a.fk", "line": 1, "column": 1, "direction": 3}),
            "must be a string",
        ),
        (
            json!({"action": "call_hierarchy", "path": "a.fk", "line": 1, "column": 1, "direction": "up"}),
            "direction must be",
        ),
    ] {
        let text = h.err(args.clone());
        assert!(text.contains(expected), "{args}: {text}");
    }
    assert_eq!(
        h.starts.load(Ordering::SeqCst),
        0,
        "validation started a server"
    );
}
