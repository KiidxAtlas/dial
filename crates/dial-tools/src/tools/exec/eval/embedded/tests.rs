use super::{completion_source, serve};

#[test]
fn portable_helpers_work_without_node_or_python_and_keep_partial_batch_receipts() {
    let frames = drive(&[
        json!({"id":0,"code":include_str!("../portable.js")}),
        json!({"id":1,"code":"Array.from(await dial.readBytes('input.bin'))"}),
        json!({"callback_id":1,"operation_id":1,"result":{"is_error":false,"text":"receipt","data":{"content":"AP8NCg=="}}}),
        json!({"id":2,"code":"await dial.batch([{name:'read'}]); await dial.writeText('unstarted','bad')"}),
        json!({"callback_id":2,"operation_id":2,"result":{"is_error":false,"text":"batch","data":[{"is_error":true,"text":"denied","status":"blocked","effects":"none"}]}}),
    ]);
    let results: Vec<_> = frames
        .iter()
        .filter_map(|frame| frame.get("result"))
        .collect();
    assert_eq!(results[0]["error"], Value::Null);
    assert!(
        results[1]["value"]
            .as_str()
            .unwrap()
            .contains("0, 255, 13, 10"),
        "{results:?}"
    );
    assert!(
        results[2]["error"]
            .as_str()
            .unwrap()
            .contains("prerequisites failed")
    );
    assert_eq!(
        frames
            .iter()
            .filter(|frame| frame.get("callback").is_some())
            .count(),
        2
    );
}

#[test]
fn a_throwing_microtask_does_not_strand_the_jobs_queued_after_it() {
    let frames = drive(&[
        json!({"id":1,"code":"var ran = []; queueMicrotask(() => { throw new Error('boom'); }); queueMicrotask(() => ran.push('later')); await null; ran.length"}),
        json!({"id":2,"code":"ran.join()"}),
    ]);
    let last = &frames.last().unwrap()["result"];
    assert_eq!(last["error"], Value::Null, "{frames:?}");
    assert!(
        last["value"].as_str().unwrap().contains("later"),
        "{frames:?}"
    );
}

#[test]
fn embedded_checks_forward_compact_read_receipts() {
    let source = json!({"path":"source.txt","sha256":"a".repeat(64)});
    let mut receipt = source.clone();
    receipt["encoding"] = json!("text");
    receipt["bytes"] = json!(1);
    receipt["content"] = json!("x");
    let frames = drive(&[
        json!({"id":0,"code":include_str!("../portable.js")}),
        json!({"id":1,"code":"await dial.check('saved', true, await dial.read('source.txt'))"}),
        json!({"callback_id":1,"operation_id":1,"result":{"is_error":false,"data":receipt}}),
        json!({"callback_id":2,"operation_id":1,"result":{"is_error":false,"data":null}}),
    ]);
    let check = frames
        .iter()
        .find(|frame| frame["callback"] == "check")
        .unwrap();
    assert_eq!(check["source"], source);
    assert_eq!(frames.last().unwrap()["result"]["error"], Value::Null);
}

#[test]
fn embedded_contrast_requires_rejection_of_a_distinct_near_miss() {
    for (predicate, passed) in [("s => s === 'AB'", true), ("s => s.length === 2", false)] {
        let frames = drive(&[
            json!({"id":0,"code":include_str!("../portable.js")}),
            json!({"id":1,"code":format!("await dial.contrast('order','out', {predicate}, 'BA')")}),
            json!({"callback_id":1,"operation_id":1,"result":{"is_error":false,"data":{"path":"out","sha256":"a".repeat(64),"encoding":"text","content":"AB","bytes":2}}}),
            json!({"callback_id":2,"operation_id":1,"result":{"is_error":!passed,"text":"check failed"}}),
        ]);
        let check = frames.iter().find(|f| f["callback"] == "check").unwrap();
        assert_eq!(check["passed"], passed);
        let outcome = if passed { "rejected" } else { "not_rejected" };
        assert_eq!(
            check["observation"],
            json!({"kind":"contrast","outcome":outcome})
        );
        assert_eq!(check["source"]["path"], "out");
    }
}

#[test]
fn embedded_cases_reuse_examples_after_a_failed_check() {
    let frames = drive(&[
        json!({"id":0,"code":include_str!("../portable.js")}),
        json!({"id":1,"code":"var yes = ['ab'], no = ['abc']; await dial.cases('prefix', s => /^ab/.test(s), yes, no)"}),
        json!({"callback_id":1,"operation_id":1,"result":{"is_error":true,"text":"check failed"}}),
        json!({"id":2,"code":"await dial.cases('exact', s => /^ab$/.test(s), yes, no)"}),
        json!({"callback_id":2,"operation_id":2,"result":{"is_error":false,"data":null}}),
    ]);
    let checks: Vec<_> = frames.iter().filter(|f| f["callback"] == "check").collect();
    assert_eq!(checks.len(), 2, "{frames:?}");
    assert_eq!(checks[0]["passed"], false);
    assert_eq!(checks[1]["passed"], true);
    assert_eq!(
        checks[0]["observation"],
        json!({"kind":"cases","positive":1,"negative":1,"failed":1})
    );
    assert_eq!(frames.last().unwrap()["result"]["value"], "2");
}

#[test]
fn embedded_binary_helpers_preserve_endian_and_full_width_integers() {
    let source = format!(
        "{}\n{}\ndial.unpack('>Qh', dial.pack('>Qh', [18446744073709551615n, -2])).map(String).join(',')",
        include_str!("../binary.js"),
        include_str!("../portable.js")
    );
    let result = cell(&source);
    assert_eq!(result["error"], Value::Null, "{result}");
    assert!(
        result["value"]
            .as_str()
            .unwrap()
            .contains("18446744073709551615,-2"),
        "{result}"
    );
}

#[test]
fn embedded_property_search_shrinks_and_compares_without_node() {
    let source = format!(
        "{}\nconst r = await dial.search(xs => xs.reduce((a, b) => a + b, 0) < 50, {{gen: dial.gen.array(dial.gen.int(0, 100))}});\n\
         const c = await dial.compare(s => /^a/.test(s), s => s.startsWith('a'), {{gen: dial.gen.string({{alphabet: 'ab'}})}});\n\
         const d = await dial.compare(x => Math.abs(x), x => x, {{gen: dial.gen.int()}});\n\
         JSON.stringify([r.passed, r.counterexample, c.passed, d.passed, d.counterexample])",
        include_str!("../portable.js")
    );
    let result = cell(&source);
    assert_eq!(result["error"], Value::Null, "{result}");
    assert_eq!(
        result["value"],
        json!("'[false,[50],true,false,-1]'"),
        "{result}"
    );
}
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::io::{self, Cursor, Write};
use std::sync::Arc;

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Feeds newline-delimited controller frames and returns every frame the worker wrote.
fn drive(frames: &[Value]) -> Vec<Value> {
    let mut input = String::new();
    for frame in frames {
        input.push_str(&frame.to_string());
        input.push('\n');
    }
    let sink = Sink::default();
    serve(
        Box::new(Cursor::new(input.into_bytes())),
        Box::new(sink.clone()),
    )
    .expect("serve");
    let bytes = sink.0.lock().clone();
    String::from_utf8(bytes)
        .expect("utf8 frames")
        .lines()
        .map(|line| serde_json::from_str(line).expect("json frame"))
        .collect()
}

/// Runs one cell with no callbacks and returns its result object.
fn cell(code: &str) -> Value {
    let frames = drive(&[json!({"id": 1, "code": code})]);
    frames
        .iter()
        .find(|frame| frame.get("id") == Some(&json!(1)) && frame.get("result").is_some())
        .expect("result frame")["result"]
        .clone()
}

#[test]
fn bigint_arithmetic_is_exact() {
    let result = cell(
        "(2n ** 200n).toString() === '1606938044258990275541962092341162602522202993782792835301376'",
    );
    assert_eq!(result["value"], json!("true"), "{result}");
}

#[test]
fn probe_cell_returns_zero() {
    let result = cell("0");
    assert_eq!(result["value"], json!("0"));
    assert_eq!(result["error"], Value::Null);
}

#[test]
fn state_persists_across_cells() {
    let frames = drive(&[
        json!({"id": 1, "code": "let counter = 40;"}),
        json!({"id": 2, "code": "counter + 2"}),
    ]);
    let second = frames
        .iter()
        .find(|frame| frame.get("id") == Some(&json!(2)))
        .expect("second result")["result"]
        .clone();
    assert_eq!(second["value"], json!("42"));
}

#[test]
fn async_cell_reports_await_completion_value() {
    let result = cell("let x = await Promise.resolve(7); x * 2");
    assert_eq!(result["value"], json!("14"));
    assert_eq!(result["error"], Value::Null);
}

#[test]
fn async_cell_timer_resolves_before_completion() {
    let result = cell("await new Promise(resolve => setTimeout(resolve, 5)); 'done'");
    assert_eq!(result["value"], json!("'done'"));
}

#[test]
fn stuck_top_level_await_reports_error() {
    let result = cell("await new Promise(() => {})");
    assert!(
        result["error"]
            .as_str()
            .is_some_and(|text| text.contains("top-level await never settled")),
        "{result}"
    );
}

#[test]
fn console_output_is_captured() {
    let result = cell("console.log('hello', 3); console.error('oops');");
    assert_eq!(result["stdout"], json!("hello 3\n"));
    assert_eq!(result["stderr"], json!("oops\n"));
}

#[test]
fn thrown_error_is_reported_with_name_and_message() {
    let result = cell("throw new TypeError('x')");
    assert_eq!(result["diagnostic"], "TypeError: x");
    assert!(
        result["error"]
            .as_str()
            .is_some_and(|text| text.starts_with("TypeError: x")),
        "{result}"
    );
}

#[test]
fn edited_cells_redeclare_top_level_names_after_rewriting() {
    let cells = crate::tools::exec::eval::tests::REDECLARED_CELLS;
    let frames = drive(
        &cells
            .iter()
            .enumerate()
            .map(|(id, code)| {
                json!({"id": id, "code": crate::tools::exec::eval::cells::redeclarable(code)})
            })
            .collect::<Vec<_>>(),
    );
    let result = |id: usize| {
        frames
            .iter()
            .find(|frame| frame.get("id") == Some(&json!(id)) && frame.get("result").is_some())
            .expect("result frame")["result"]
            .clone()
    };
    assert_eq!(result(0)["error"], Value::Null, "{}", result(0));
    assert!(result(1)["error"].as_str().is_some());
    assert_eq!(result(2)["error"], Value::Null, "{}", result(2));
    assert_eq!(result(2)["value"], json!("17"));
}

#[test]
fn redeclaration_without_rewriting_gets_hint() {
    let frames = drive(&[
        json!({"id": 1, "code": "let dup = 1;"}),
        json!({"id": 2, "code": "let dup = 2;"}),
    ]);
    let second = frames
        .iter()
        .find(|frame| frame.get("id") == Some(&json!(2)))
        .expect("second result")["result"]
        .clone();
    assert!(
        second["error"]
            .as_str()
            .is_some_and(|text| text.contains("dup")),
        "{second}"
    );
}

#[test]
fn embedded_missing_globals_do_not_recommend_unavailable_node_imports() {
    let result = cell("require('http')");
    assert_eq!(result["backend"], "quickjs");
    let error = result["error"].as_str().unwrap();
    assert!(error.contains("Node modules are unavailable"), "{error}");
    assert!(error.contains("tool.read"), "{error}");
    assert!(!error.contains("await import('node:"), "{error}");
    let result = cell("Buffer.from([1, 2])");
    let error = result["error"].as_str().unwrap();
    assert!(error.contains("Uint8Array and DataView"), "{error}");
}

#[test]
fn embedded_path_and_fs_shims_work_via_tool_callbacks() {
    let path_result = cell("const path = require('path'); path.join('a/b', '../c', 'd.txt')");
    assert!(path_result["error"].is_null(), "{path_result}");
    assert_eq!(path_result["value"], "'a/c/d.txt'");

    let frames = drive(&[
        json!({"id": 1, "code": "const fs = require('fs'); fs.readFileSync('a.txt', 'utf8')"}),
        json!({"callback_id": 1, "operation_id": 1,
               "result": {"is_error": false, "text": "ok", "data": {"content": "hello world"}}}),
    ]);
    let reply = frames.iter().find(|frame| frame["id"] == 1).unwrap();
    assert!(reply["result"]["error"].is_null(), "{reply}");
    assert_eq!(reply["result"]["value"], "'hello world'");
}

#[test]
fn embedded_fs_binary_writes_are_explicit_and_create_only() {
    let frames = drive(&[
        json!({"id":1,"code":"const fs = require('fs'); await fs.promises.writeFile('a', 'AP8=', 'base64')"}),
        json!({"callback_id":1,"operation_id":1,"result":{"is_error":false,"data":{"created":true}}}),
        json!({"id":2,"code":"fs.writeFileSync('a', new Uint16Array([255]))"}),
        json!({"id":3,"code":"fs.writeFileSync('a', 'AP8=', {encoding:'base64', expectedSha256:'a'.repeat(64)})"}),
    ]);
    assert_eq!(frames.len(), 4, "{frames:?}");
    assert_eq!(frames[0]["name"], "write");
    assert_eq!(
        frames[0]["arguments"],
        json!({"path":"a","content":"AP8=","encoding":"base64"})
    );
    assert!(frames[1]["result"]["error"].is_null());
    for frame in &frames[2..] {
        assert!(frame["result"]["error"].is_string());
    }
}

#[test]
fn embedded_fs_binary_reads_never_decode_as_utf8_or_substitute_a_receipt() {
    for (expression, expected) in [
        ("fs.existsSync('a')", "true"),
        ("fs.readFileSync('a', 'base64')", "'AP8='"),
        (
            "await fs.promises.readFile('a', {encoding:'hex'})",
            "'00ff'",
        ),
        ("Array.from(fs.readFileSync('a')).join(',')", "'0,255'"),
    ] {
        let frames = drive(&[
            json!({"id":1,"code":format!("const fs = require('fs'); {expression}")}),
            json!({"callback_id":1,"operation_id":1,"result":{"is_error":false,"text":"receipt","data":{"content":"AP8="}}}),
        ]);
        assert_eq!(frames[0]["arguments"]["format"], "base64");
        assert_eq!(frames[1]["result"]["value"], expected, "{frames:?}");
    }
    let frames = drive(&[
        json!({"id":1,"code":"require('fs').readFileSync('a')"}),
        json!({"callback_id":1,"operation_id":1,"result":{"is_error":false,"text":"receipt","data":null}}),
    ]);
    assert!(frames[1]["result"]["error"].is_string());
}

#[test]
fn tool_callback_round_trip_returns_data() {
    let frames = drive(&[
        json!({"id": 1, "code": "(await tool.read({path: 'a.txt'})).text"}),
        json!({"callback_id": 1, "operation_id": 1,
               "result": {"is_error": false, "text": "file body", "data": null}}),
    ]);
    let callback = frames
        .iter()
        .find(|frame| frame.get("callback").is_some())
        .expect("callback request");
    assert_eq!(callback["callback"], json!("tool"));
    assert_eq!(callback["name"], json!("read"));
    assert_eq!(callback["arguments"]["path"], json!("a.txt"));
    let result = frames
        .iter()
        .find(|frame| frame.get("id") == Some(&json!(1)) && frame.get("result").is_some())
        .expect("result frame")["result"]
        .clone();
    assert_eq!(result["value"], json!("'file body'"));
}

#[test]
fn completion_source_rewrites_trailing_expression() {
    assert_eq!(
        completion_source("let x = 1; x + 1"),
        "let x = 1; __dial_completion__ = (x + 1)"
    );
}

#[test]
fn completion_source_leaves_statements_and_parse_errors_alone() {
    assert_eq!(completion_source("let x = 1;"), "let x = 1;");
    assert_eq!(completion_source("let x = ;"), "let x = ;");
}
