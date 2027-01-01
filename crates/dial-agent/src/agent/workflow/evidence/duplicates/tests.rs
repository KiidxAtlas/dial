use super::*;

fn exchange(id: &str, tool: &str) -> Vec<Value> {
    vec![
        json!({"role":"assistant","tool_calls":[{"id":id,"function":{"name":tool,"arguments":"{\"pattern\":\"needle\"}"}}]}),
        json!({"role":"tool","tool_call_id":id,"content":"needle: original evidence\n".repeat(400),"dial_evidence":{"artifact":format!("artifact://{id}"),"is_error":false}}),
    ]
}

fn calm() -> Policy {
    Policy {
        warm_tokens: 0,
        pressure: false,
        protect_tokens: usize::MAX,
        supersede_reads: false,
        drop_useless: false,
    }
}

fn project_early(messages: &[Value], memo: &mut Supersession) -> Vec<Value> {
    let mut projected = messages.to_vec();
    project_request(&mut projected, memo, &calm(), true);
    projected
}

#[test]
fn retained_failure_keeps_diagnostic_context_and_freezes_only_new_previews() {
    let suffix = "context\nTraceback (most recent call last):\n  File x.py\nValueError: bad input\n[exit code: 1]\n[elapsed 0.4s]";
    let original = json!({
        "role":"tool", "tool_call_id":"failed", "is_error":true,
        "content":format!("start\n{}{suffix}", "🐚progress\n".repeat(800)),
        "dial_effects":"known", "dial_execution_status":"error",
        "dial_evidence":{"artifact":"artifact://full","error_class":"nonzero_exit","is_error":true},
        "dial_recovery":{"retry":"after_correction","status":"error","committed_paths":0,"effects":"known"},
        "dial_execution":{"effects":"known","changed_paths":[],
            "output":{"capture":"complete","retention":"complete","presentation":"complete"},
            "process":{"started":true,"exit_code":1,"timed_out":false,"cancelled":false,"output_complete":true}}
    });
    let history = [original.clone()];
    let mut memo = Supersession::default();
    let preview = project_early(&history, &mut memo);
    let text = preview[0]["content"].as_str().unwrap();
    assert!(text.starts_with("start\n") && text.ends_with(suffix));
    assert!(text.contains("artifact://full") && text.len() < 2500);
    assert!(
        text.len() < 1100,
        "keep a bounded lead-in: {} bytes",
        text.len()
    );
    assert!(!memo.holds_full("failed"));
    let mut replay = history.clone();
    project_request(&mut replay, &mut memo, &calm(), false);
    assert_eq!(preview, replay);
    let mut disabled = Supersession::default();
    project_request(&mut history.clone(), &mut disabled, &calm(), false);
    assert_eq!(
        project_early(&history, &mut disabled)[0]["content"],
        original["content"]
    );
    for (path, value) in [
        ("/dial_execution/output/retention", json!("partial")),
        ("/dial_execution/output/presentation", json!("partial")),
        ("/dial_execution/process/timed_out", json!(true)),
        ("/dial_execution/changed_paths", json!(["file"])),
        ("/dial_evidence/artifact", Value::Null),
        ("/dial_effects", json!("unknown")),
        ("/content", json!("no diagnostic\n".repeat(500))),
    ] {
        let mut changed = original.clone();
        *changed.pointer_mut(path).unwrap() = value;
        let actual = project_early(&[changed.clone()], &mut Supersession::default());
        assert_eq!(actual[0]["content"], changed["content"], "{path}");
    }
}

#[test]
fn timing_only_repeat_keeps_new_elapsed_and_changed_output_stays_visible() {
    let mut history = exchange("first", "grep");
    history.extend(exchange("repeat", "grep"));
    for (i, elapsed) in [(1, "0.3"), (3, "0.5")] {
        history[i]["content"] = json!(format!("{}\n[elapsed {elapsed}s]", "result".repeat(200)));
    }
    let distinct = project_early(&history, &mut Supersession::default());
    assert_eq!(distinct[3]["content"], history[3]["content"]);
    history[3]["dial_evidence"]["artifact"] = json!("artifact://first");
    let projected = project_early(&history, &mut Supersession::default());
    let result = projected[3]["content"].as_str().unwrap();
    assert!(result.contains("Exact repeat of first") && result.ends_with("[elapsed 0.5s]"));
    history[3]["content"] = json!(format!("{}changed\n[elapsed 0.5s]", "result".repeat(200)));
    assert_eq!(
        project_early(&history, &mut Supersession::default())[3]["content"],
        history[3]["content"]
    );
}

#[test]
fn repeated_command_coaching_shrinks_only_for_new_typed_failures() {
    use crate::agent::{behavior::failure_guidance, run::engine::RETRY_BARRIER_NOTICE};
    let failure = |id: &str| {
        let call = crate::llm::ToolCall {
            id: id.into(),
            name: "bash".into(),
            arguments: json!({"command":format!("cat {id}")}),
            malformed_arguments: false,
        };
        let mut output = crate::runtime::tool_output::ToolOutput::err(format!("missing {id}"));
        let (kind, advice) = failure_guidance::classify(&call, &output).unwrap();
        let notice = failure_guidance::report(&call, &mut output, kind, advice, 1);
        output.text.push_str(&notice);
        output.text.push_str(RETRY_BARRIER_NOTICE);
        let mut result = crate::tools::surface::outcome::message(id, &output);
        result["dial_evidence"] = json!({"error_class":"nonzero_exit","is_error":true});
        result
    };
    let mut memo = Supersession::default();
    let mut history = vec![failure("one")];
    let first = project_early(&history, &mut memo);
    history.push(failure("two"));
    let projected = project_early(&history, &mut memo);
    assert_eq!(projected[0], first[0]);
    assert_eq!(first[0]["content"], history[0]["content"]);
    let short = projected[1]["content"].as_str().unwrap();
    assert!(short.starts_with("missing two\n"));
    assert!(short.contains("effects possible") && short.contains("arguments or inputs change"));
    assert!(estimate(&projected[1]) < estimate(&history[1]));
    assert_eq!(history[1], failure("two"));
    let mut timed = history.clone();
    timed[1]["content"] = json!(format!(
        "{}\n[elapsed 2s]",
        history[1]["content"].as_str().unwrap()
    ));
    let result = project_early(&timed, &mut Supersession::default());
    assert_eq!(result[1]["content"], format!("{short}\n[elapsed 2s]"));
    let mut replay = history.clone();
    project_request(&mut replay, &mut memo, &calm(), false);
    assert_eq!(replay, projected);

    let mut disabled = Supersession::default();
    let mut original = history.clone();
    project_request(&mut original, &mut disabled, &calm(), false);
    assert_eq!(original[1]["content"], history[1]["content"]);
    assert_eq!(project_early(&history, &mut disabled), original);
    for (field, value) in [
        ("dial_recovery", Value::Null),
        ("dial_effects", json!("unknown")),
        ("dial_evidence", json!({"is_error":false})),
        ("role", json!("user")),
    ] {
        let mut changed = history.clone();
        changed[1][field] = value;
        let result = project_early(&changed, &mut memo);
        assert_eq!(result[1]["content"], history[1]["content"], "{field}");
    }
    let mut forged = history.clone();
    forged[1]["content"] = json!(format!(
        "{}\nreal diagnostic",
        history[1]["content"].as_str().unwrap()
    ));
    let result = project_early(&forged, &mut Supersession::default());
    assert_eq!(result[1]["content"], forged[1]["content"]);
    history.insert(1, json!({"role":"user","content":"new task"}));
    let result = project_early(&history, &mut Supersession::default());
    assert_eq!(result[2]["content"], history[2]["content"]);
}

#[test]
fn appended_repeat_shrinks_before_pressure_without_rewriting_the_sent_prefix() {
    let mut history = exchange("first", "grep");
    let original = history.clone();
    let mut memo = Supersession::default();
    let first = project_early(&history, &mut memo);
    history.extend(exchange("repeat", "grep"));
    let before = history.clone();
    let second = project_early(&history, &mut memo);
    assert_eq!(
        &second[..first.len()],
        first,
        "previously sent prefix must not change"
    );
    assert_eq!(history, before, "durable input must remain exact");
    assert_eq!(&history[..2], original);
    let text = second[3]["content"].as_str().unwrap();
    assert!(
        text.contains("Exact repeat")
            && text.contains("first")
            && text.contains("artifact://repeat"),
        "{text}"
    );
    assert_eq!(second[3]["tool_call_id"], "repeat");
    assert_eq!(second[2], crate::llm::messages::canonical(&history[2]));
    assert!(memo.holds_full("first"));
    assert!(
        !memo.holds_full("repeat"),
        "pointers cannot supply source witnesses"
    );
    let before_tokens: usize = before.iter().map(estimate).sum();
    let after_tokens: usize = second.iter().map(estimate).sum();
    assert!(
        after_tokens < before_tokens * 3 / 4,
        "before={before_tokens}, after={after_tokens}"
    );
    assert_eq!(project_early(&history, &mut memo), second);
    // Switching efficiency off still reapplies already-issued pointers through the existing owner.
    let mut disabled = history.clone();
    project(&mut disabled, &mut memo, &calm());
    assert_eq!(disabled, second);
}

#[test]
fn medium_repeat_with_long_provider_id_still_saves_a_quarter_kib() {
    let id = "a".repeat(64);
    let mut history = exchange(&id, "grep");
    history.extend(exchange("repeat", "grep"));
    let uri = format!("artifact://{}", "b".repeat(64));
    for index in [1, 3] {
        history[index]["content"] = json!("x".repeat(512));
        history[index]["dial_evidence"]["artifact"] = json!(uri);
    }
    let projected = project_early(&history, &mut Supersession::default());
    let pointer = projected[3]["content"].as_str().unwrap();
    assert!(pointer.len() <= 256 && pointer.contains(&id) && pointer.contains(&uri));
    assert!(pointer.contains("not verification"));
    assert!(pointer.len() <= 192);
}

#[test]
fn medium_exact_repeats_must_pay_for_the_pointer() {
    for (bytes, extra, folded) in [(511, 0, false), (512, 0, true), (512, 300, false)] {
        let mut history = exchange("first", "grep");
        history.extend(exchange("repeat", "grep"));
        for index in [1, 3] {
            history[index]["content"] = json!("x".repeat(bytes));
        }
        history[3]["dial_evidence"]["artifact"] =
            json!(format!("artifact://repeat{}", "a".repeat(extra)));
        let projected = project_early(&history, &mut Supersession::default());
        assert_eq!(projected[1], crate::llm::messages::canonical(&history[1]));
        if folded {
            assert!(estimate(&projected[3]) < estimate(&history[3]));
            assert!(
                projected[3]["content"]
                    .as_str()
                    .unwrap()
                    .contains("artifact://repeat")
            );
        } else {
            assert_eq!(projected[3], crate::llm::messages::canonical(&history[3]));
        }
    }
}

#[test]
fn growing_grep_page_preserves_new_witnesses_and_trailing_rows() {
    let mut history = exchange("first", "grep");
    history.extend(exchange("repeat", "grep"));
    let common = format!("[a#ABCD]\na:1:{}\n", "needle".repeat(300));
    let added = format!(
        "[b#FFFF]\nb:2:needle\nc:3:{}\n[coverage: complete]",
        "new".repeat(1500)
    );
    history[1]["content"] = json!(format!(
        "{common}[b#1234]\nb:2:needle\n[coverage: complete]"
    ));
    history[3]["content"] = json!(format!("{common}{added}"));
    let mut memo = Supersession::default();
    let projected = project_early(&history, &mut memo);
    let delta = projected[3]["content"].as_str().unwrap();
    assert!(
        delta.ends_with(&format!("[a#ABCD]\n[1 unchanged rows]\n{added}")),
        "{delta}"
    );
    assert!(delta.contains("artifact://repeat"));
    assert!(delta.len() + 1600 < history[3]["content"].as_str().unwrap().len());
    assert!(estimate(&projected[3]) < estimate(&history[3]));
    assert_eq!(project_early(&history, &mut memo), projected);
    let restored = project_early(&history[2..], &mut memo);
    assert_eq!(restored[1], crate::llm::messages::canonical(&history[3]));

    history.rotate_left(2);
    let shorter = project_early(&history, &mut Supersession::default());
    assert_eq!(shorter[3], crate::llm::messages::canonical(&history[3]));
}

#[test]
fn successive_grep_deltas_share_the_full_anchor_without_chaining() {
    let mut history = Vec::new();
    let mut memo = Supersession::default();
    let mut sent = Vec::new();
    for id in ["first", "second", "third"] {
        let mut pair = exchange(id, "grep");
        let fresh = format!("[b#{id}]\nb:2:{id}\n[coverage: complete]");
        pair[1]["content"] = json!(format!("[a#ABCD]\na:1:{}\n{fresh}", "needle".repeat(1000)));
        history.extend(pair);
        let projected = project_early(&history, &mut memo);
        assert_eq!(&projected[..sent.len()], sent);
        if id != "first" {
            let text = projected.last().unwrap()["content"].as_str().unwrap();
            assert!(
                text.starts_with("[Same grep as first;"),
                "{id}: {} bytes",
                text.len()
            );
            assert!(text.contains(&format!("artifact://{id}")) && text.ends_with(&fresh));
            let full = history.last().unwrap()["content"].as_str().unwrap().len();
            eprintln!("{id} grep: {full} -> {} bytes", text.len());
            assert!(text.len() + 5800 < full);
        }
        assert_eq!(project_early(&history, &mut memo), projected);
        sent = projected;
    }
}

#[test]
fn only_exact_successful_plain_read_only_pairs_are_eligible() {
    for case in [
        "arguments",
        "content",
        "error",
        "unknown",
        "status",
        "missing_success",
        "artifact",
        "image",
        "replay",
        "assistant_replay",
        "mutation",
        "unpaired",
        "small",
        "retrieval",
        "retrieval_many",
        "tagged",
    ] {
        let tool = if case == "mutation" { "edit" } else { "grep" };
        let mut history = exchange("first", tool);
        history.extend(exchange("repeat", tool));
        match case {
            "arguments" => {
                history[2]["tool_calls"][0]["function"]["arguments"] =
                    json!("{\"pattern\":\"different\"}")
            }
            "content" => history[3]["content"] = json!("different".repeat(1500)),
            "error" => history[3]["is_error"] = json!(true),
            "unknown" => history[3]["dial_execution"] = json!({"effects":"unknown"}),
            "status" => history[3]["dial_execution_status"] = json!("blocked"),
            "missing_success" => {
                history[3]["dial_evidence"]
                    .as_object_mut()
                    .unwrap()
                    .remove("is_error");
            }
            "artifact" => {
                history[3]["dial_evidence"]
                    .as_object_mut()
                    .unwrap()
                    .remove("artifact");
            }
            "image" => history[3]["dial_images"] = json!([{"path":"frame.png"}]),
            "replay" => history[3]["dial_provider_content"] = json!([]),
            "assistant_replay" => history[2]["dial_provider_content"] = json!([]),
            "unpaired" => history[2]["tool_calls"] = json!([]),
            "small" => {
                history[1]["content"] = json!("tiny");
                history[3]["content"] = json!("tiny");
            }
            "retrieval" => {
                for index in [0, 2] {
                    history[index]["tool_calls"][0]["function"] =
                        json!({"name":"read","arguments":"{\"path\":\"artifact://original\"}"});
                }
            }
            "retrieval_many" => {
                for index in [0, 2] {
                    history[index]["tool_calls"][0]["function"] = json!({
                        "name":"read",
                        "arguments":{"paths":["src/a.rs", "artifact://original"]}
                    });
                }
            }
            "tagged" => {
                history[1]["dial_evidence"]["observation"] = json!("resource");
                history[3]["dial_evidence"]["observation"] = json!("resource");
            }
            _ => {}
        }
        let projected = project_early(&history, &mut Supersession::default());
        let expected: Vec<_> = history
            .iter()
            .map(crate::llm::messages::canonical)
            .collect();
        assert_eq!(projected, expected, "must preserve {case}");
    }
}

#[test]
fn frozen_pointers_survive_pressure_and_anchor_removal_without_reclassifying_old_results() {
    let mut history = exchange("first", "grep");
    history.extend(exchange("repeat", "grep"));
    // Large enough to cross the opt-in prune batch threshold on its own.
    for index in [1, 3] {
        history[index]["content"] = json!("unchanged evidence\n".repeat(3000));
    }
    let mut memo = Supersession::default();
    let early = project_early(&history, &mut memo);
    let mut pressure = history.clone();
    project(
        &mut pressure,
        &mut memo,
        &Policy {
            pressure: true,
            protect_tokens: 0,
            drop_useless: true,
            supersede_reads: true,
            ..calm()
        },
    );
    assert_eq!(
        pressure[1], early[1],
        "the repeated observation still needs its anchor"
    );
    assert_eq!(
        pressure[3], early[3],
        "pressure must not rewrite a frozen repeat pointer"
    );
    let restored = project_early(&history[2..], &mut memo);
    assert_eq!(
        restored[1], early[3],
        "pointer remains retrievable without its anchor in view"
    );
    let mut seen = Supersession::default();
    let second_alone = project_early(&history[2..], &mut seen);
    let later = project_early(&history, &mut seen);
    assert_eq!(
        later[3], second_alone[1],
        "do not rewrite an already-seen full result"
    );
}

#[test]
fn frozen_repeat_never_hides_a_different_record_reusing_the_id() {
    for case in [
        "anchor",
        "result",
        "error",
        "call",
        "duplicate_id",
        "signed",
        "media",
    ] {
        let mut history = exchange("first", "grep");
        history.extend(exchange("repeat", "grep"));
        let mut memo = Supersession::default();
        project_early(&history, &mut memo);
        assert!(!memo.holds_full("repeat"));
        match case {
            "anchor" => history[1]["content"] = json!("changed anchor"),
            "result" => history[3]["content"] = json!("different"),
            "error" => history[3]["is_error"] = json!(true),
            "call" => history[2]["tool_calls"][0]["function"]["name"] = json!("edit"),
            "duplicate_id" => history.extend(exchange("repeat", "grep")),
            "signed" => history[2]["dial_provider_content"] = json!([]),
            "media" => history[3]["dial_media"] = json!(["media"]),
            _ => unreachable!(),
        }
        let expected: Vec<_> = history
            .iter()
            .map(crate::llm::messages::canonical)
            .collect();
        project(&mut history, &mut memo, &calm());
        assert_eq!(history, expected, "{case}");
        assert!(memo.holds_full("repeat"));
    }
}

#[test]
fn same_text_does_not_replace_a_new_read_witness_or_a_previously_sent_result() {
    for case in [
        "changed_sha",
        "edit",
        "fresh",
        "unstamped",
        "seen",
        "synthetic",
        "partial",
    ] {
        let mut history = Vec::new();
        for id in ["first", "repeat"] {
            if case == "edit" && id == "repeat" {
                history.extend(exchange("write", "write"));
            }
            let mut pair = exchange(id, "read");
            pair[0]["tool_calls"][0]["function"]["arguments"] =
                json!({"path":"file","fresh":case=="fresh"});
            pair[1]["dial_evidence"]["observation"] = json!("file");
            if case != "unstamped" {
                let sha = if case == "changed_sha" && id == "repeat" {
                    "1"
                } else {
                    "0"
                };
                pair[1]["dial_evidence"]["source"] = json!({"path":"file","sha":sha.repeat(64)});
            }
            if case == "synthetic" {
                pair[1]["dial_result_origin"] = json!("skipped");
            }
            if case == "partial" {
                pair[1]["dial_execution"] = json!({"output":{"presentation":"partial"}});
            }
            history.extend(pair);
        }
        let mut memo = Supersession::default();
        if case == "seen" {
            project(&mut history.clone(), &mut memo, &calm());
        }
        let expected: Vec<_> = history
            .iter()
            .map(crate::llm::messages::canonical)
            .collect();
        assert_eq!(project_early(&history, &mut memo), expected, "{case}");
    }
}

#[test]
fn paired_replay_charges_recovery_and_stops_refolding_the_requested_artifact() {
    let tokens = |messages: &[Value]| messages.iter().map(estimate).sum::<usize>();
    for (args, requested) in [
        (
            Value::String(json!({"path":"artifact://repeat"}).to_string()),
            true,
        ),
        (json!({"paths":["file", "artifact://repeat:1-2"]}), true),
        (json!({"path":"artifact://repeat2"}), false),
    ] {
        let mut history = exchange("first", "grep");
        history.extend(exchange("repeat", "grep"));
        let mut control = history.clone();
        project(&mut control, &mut Supersession::default(), &calm());
        let mut memo = Supersession::default();
        let cut = project_early(&history, &mut memo);
        let gross = tokens(&control) - tokens(&cut);
        assert!(gross > 0);
        history.push(json!({"role":"assistant","tool_calls":[{"id":"fetch","function":{"name":"read","arguments":args}}]}));
        history.push(json!({"role":"tool","tool_call_id":"fetch","content":history[3]["content"]}));
        let fetched = project_early(&history, &mut memo);
        assert_eq!(&fetched[..cut.len()], cut);
        let cost = tokens(&fetched[cut.len()..]);
        assert!(
            cost > gross,
            "full recovery costs more than the original saving"
        );
        for id in ["next", "again"] {
            history.extend(exchange(id, "grep"));
            history.last_mut().unwrap()["dial_evidence"]["artifact"] = json!("artifact://repeat");
        }
        let replay = project_early(&history, &mut memo);
        assert_eq!(memo.holds_full("again"), requested);
        assert_eq!(&replay[..fetched.len()], fetched);
        history.push(json!({"role":"user","content":"new task"}));
        history.extend(exchange("new", "grep"));
        history.extend(exchange("new-repeat", "grep"));
        history.last_mut().unwrap()["dial_evidence"]["artifact"] = json!("artifact://repeat");
        project_early(&history, &mut memo);
        assert!(!memo.holds_full("new-repeat"));
    }
}
