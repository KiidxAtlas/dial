use super::*;
use crate::agent::Agent;
use crate::agent::run::intent::{Kind, record};
use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
use crate::agent::workers::task_packet::PacketCache;
use crate::agent::workflow::evidence::Supersession;

const CORRECTION: &str = "No, fix the application in private\\ work, not the example.";
const EFFICIENCY_OFF: &str = "[efficiency]\ntask_packet=false";
const LEAN_LOCAL: &str = "[assistance]\nlean_local=true";

/// The request tail is an older plan, then a user correction, then the assistant's tool round.
fn history_after_correction() -> Vec<Value> {
    vec![
        json!({"role":"user","content":"Build the sample editor app."}),
        json!({"role":"assistant","content":"","tool_calls":[{"id":"old","function":{"name":"read","arguments":"{}"}}]}),
        json!({"role":"tool","tool_call_id":"old","content":"app/src/main.rs contents"}),
        json!({"role":"user","content":CORRECTION}),
        json!({"role":"assistant","content":"","tool_calls":[{"id":"next","function":{"name":"read","arguments":"{}"}}]}),
        json!({"role":"tool","tool_call_id":"next","content":"private work/src/app.rs contents"}),
    ]
}

fn project(agent: &mut Agent<'_>, messages: &mut Vec<Value>) {
    let mut packet = PacketCache::default();
    let mut superseded = Supersession::default();
    agent
        .project_history(messages, &[], 0, &mut packet, &mut superseded, None)
        .unwrap();
}

fn task_context(messages: &[Value]) -> &Value {
    let last = messages.last().unwrap();
    assert_eq!(
        last["role"], "user",
        "task context must be the request tail"
    );
    assert_eq!(last["dial_task_context"], true);
    last
}

/// The intent payload is the JSON object at the end of the note; the prose before it is not parsed.
fn intent_payload(content: &str) -> Option<Value> {
    content.match_indices('{').find_map(|(index, _)| {
        serde_json::Deserializer::from_str(&content[index..])
            .into_iter::<Value>()
            .next()
            .and_then(Result::ok)
            .filter(|value| value.get("entry_id").is_some())
    })
}

fn set_control(agent: &mut Agent<'_>, control: Value) {
    agent.session.set_control_state(control).unwrap();
}

#[test]
fn a_visible_single_request_is_not_reissued_after_each_tool_round() {
    with_agent("", |agent| {
        let request = "Write summary.csv from the logs and verify its counts.";
        let mut control = json!({});
        let admitted = agent
            .session
            .append(json!({"role":"user","content":request,"dial_context_request":true}))
            .unwrap();
        record(&mut control, request, json!(admitted), Kind::Turn);
        set_control(agent, control);
        let mut history = Vec::new();
        agent.session.extend_model_history(&mut history);
        history.extend([
            json!({"role":"assistant","content":"","tool_calls":[{"id":"verify","function":{"name":"bash","arguments":"{}"}}]}),
            json!({"role":"tool","tool_call_id":"verify","content":"All requested counts match."}),
        ]);
        for _ in 0..2 {
            let mut messages = history.clone();
            project(agent, &mut messages);
            assert!(
                messages.iter().all(|message| {
                    message["dial_task_context"] != true
                        || intent_payload(message["content"].as_str().unwrap_or_default()).is_none()
                }),
                "the already visible request must not look like a new instruction after verification: {messages:#?}"
            );
            assert_eq!(messages[0]["content"], request);
        }

        // The journal entry is still active, but the supplied projection has omitted it.
        let mut shortened = history[1..].to_vec();
        project(agent, &mut shortened);
        let payload =
            intent_payload(task_context(&shortened)["content"].as_str().unwrap()).unwrap();
        assert_eq!(payload["entry_id"], admitted);
        assert_eq!(payload["text"], request);
    });
}

#[test]
fn workspace_scope_precedes_recovered_task_and_later_steering() {
    with_agent(EFFICIENCY_OFF, |agent| {
        let extra = tempfile::tempdir().unwrap();
        let root = extra.path().canonicalize().unwrap();
        agent
            .add_workspace_roots(std::slice::from_ref(&root))
            .unwrap();
        let mut control = json!({});
        for (kind, id, text) in [
            (Kind::Turn, "task", "Fix the parser."),
            (Kind::Steering, "correction", CORRECTION),
        ] {
            record(&mut control, text, json!(id), kind);
            set_control(agent, control.clone());
            let mut messages = history_after_correction().split_off(4);
            project(agent, &mut messages);
            let mode = messages
                .iter()
                .find(|m| m["dial_mode_notice"] == true)
                .unwrap();
            assert_eq!(mode["dial_transient"], true);
            assert!(
                mode["content"]
                    .as_str()
                    .unwrap()
                    .contains(&root.display().to_string())
            );
            let payload =
                intent_payload(task_context(&messages)["content"].as_str().unwrap()).unwrap();
            assert_eq!(payload["entry_id"], id);
            assert_eq!(payload["text"], text);
        }
    });
}

#[test]
fn fixed_projection_does_not_budget_the_missing_user_request() {
    with_agent(EFFICIENCY_OFF, |agent| {
        let mut control = json!({});
        record(
            &mut control,
            CORRECTION,
            json!("entry-correction"),
            Kind::Steering,
        );
        set_control(agent, control);
        let live = agent.projected_request(&[], None).unwrap();
        let fixed = agent.projected_fixed_request(Some(&live)).unwrap();
        let contains_intent = |request: &Chat| {
            request.messages.iter().any(|message| {
                message["dial_task_context"] == true
                    && intent_payload(message["content"].as_str().unwrap_or_default()).is_some()
            })
        };
        assert!(contains_intent(&live));
        assert!(!contains_intent(&fixed));
        assert!(agent.projected_tokens(&fixed) < agent.projected_tokens(&live));
    });
}

#[test]
fn matching_tool_text_does_not_suppress_the_admitted_request() {
    with_agent("", |agent| {
        let request = "Fix the requested application.";
        let mut control = json!({});
        record(&mut control, request, json!("entry-request"), Kind::Turn);
        set_control(agent, control);
        let mut messages =
            vec![json!({"role":"tool","content":request,"dial_context_request":true})];
        project(agent, &mut messages);
        let payload = intent_payload(task_context(&messages)["content"].as_str().unwrap()).unwrap();
        assert_eq!(payload["text"], request);
    });
}

#[test]
fn identical_visible_text_under_another_entry_does_not_suppress_the_admitted_request() {
    with_agent("", |agent| {
        let request = "Fix the requested application.";
        // The same text is visible, but as a different journal entry than the admitted one.
        agent
            .session
            .append(json!({"role":"user","content":request,"dial_context_request":true}))
            .unwrap();
        let mut control = json!({});
        record(&mut control, request, json!("entry-admitted"), Kind::Turn);
        set_control(agent, control);
        let mut messages =
            vec![json!({"role":"user","content":request,"dial_context_request":true})];
        project(agent, &mut messages);
        let payload = intent_payload(task_context(&messages)["content"].as_str().unwrap()).unwrap();
        assert_eq!(payload["entry_id"], "entry-admitted");
        assert_eq!(payload["text"], request);
    });
}

#[test]
fn a_visible_latest_turn_is_not_reissued_even_after_earlier_turns() {
    with_agent("", |agent| {
        let mut control = json!({});
        record(
            &mut control,
            "Build the sample editor app.",
            json!("entry-old"),
            Kind::Turn,
        );
        let correction = agent
            .session
            .append(json!({"role":"user","content":CORRECTION,"dial_context_request":true}))
            .unwrap();
        record(&mut control, CORRECTION, json!(correction), Kind::Turn);
        set_control(agent, control);
        let mut visible = Vec::new();
        agent.session.extend_model_history(&mut visible);
        let mut messages = history_after_correction();
        messages[3] = visible.pop().unwrap();
        project(agent, &mut messages);
        assert!(
            messages.iter().all(|message| {
                message["dial_task_context"] != true
                    || intent_payload(message["content"].as_str().unwrap_or_default()).is_none()
            }),
            "{messages:#?}"
        );
        // Once compaction removes the admitted entry from the active view, the reminder returns.
        let mut compacted_control = json!({});
        record(
            &mut compacted_control,
            CORRECTION,
            json!("entry-compacted-away"),
            Kind::Turn,
        );
        set_control(agent, compacted_control);
        let mut compacted = vec![json!({"role":"user","content":"Earlier work was summarized."})];
        project(agent, &mut compacted);
        let payload =
            intent_payload(task_context(&compacted)["content"].as_str().unwrap()).unwrap();
        assert_eq!(payload["text"], CORRECTION);
    });
}

#[test]
fn ordinary_correction_after_tools_is_the_explicit_request_tail() {
    with_agent("", |agent| {
        let mut control = json!({
            "original_goal":"Build the sample editor app.",
            "current_instruction":"Build the sample editor app.",
            "steering_active":false,
        });
        record(
            &mut control,
            "Build the sample editor app.",
            json!("entry-old"),
            Kind::Turn,
        );
        record(
            &mut control,
            CORRECTION,
            json!("entry-correction"),
            Kind::Turn,
        );
        set_control(agent, control);

        let mut messages = history_after_correction();
        project(agent, &mut messages);
        let tail = task_context(&messages);
        let payload = intent_payload(tail["content"].as_str().unwrap())
            .expect("the admitted correction must be projected as a JSON payload");
        assert_eq!(payload["entry_id"], "entry-correction");
        assert_eq!(payload["kind"], "user_turn");
        assert_eq!(payload["text"], CORRECTION);
        assert_eq!(payload["text_truncated"], false);
        assert!(
            !tail["content"].as_str().unwrap().contains("entry-old"),
            "an older admitted request must not be promoted over the correction"
        );
    });
}

#[test]
fn task_context_note_is_request_only_and_not_persisted_to_the_session() {
    with_agent("", |agent| {
        let mut control = json!({});
        record(
            &mut control,
            CORRECTION,
            json!("entry-correction"),
            Kind::Turn,
        );
        set_control(agent, control);
        let persisted_before = agent.session.messages().len();

        let mut messages = history_after_correction();
        project(agent, &mut messages);
        task_context(&messages);
        assert_eq!(
            agent.session.messages().len(),
            persisted_before,
            "the projected note must not be appended to the durable session"
        );
    });
}

#[test]
fn projected_note_survives_task_packet_and_profile_variants() {
    for overlay in ["", EFFICIENCY_OFF, LEAN_LOCAL] {
        with_agent(overlay, |agent| {
            let mut control = json!({});
            record(
                &mut control,
                CORRECTION,
                json!("entry-correction"),
                Kind::Turn,
            );
            set_control(agent, control);

            let mut messages = history_after_correction();
            project(agent, &mut messages);
            let payload = intent_payload(task_context(&messages)["content"].as_str().unwrap())
                .unwrap_or_else(|| panic!("no intent payload for overlay {overlay:?}"));
            assert_eq!(
                payload["entry_id"], "entry-correction",
                "overlay {overlay:?}"
            );
            assert_eq!(payload["text"], CORRECTION, "overlay {overlay:?}");
        });
    }
}

#[test]
fn no_admitted_user_provenance_yields_no_fabricated_latest_context() {
    with_agent("", |agent| {
        // Legacy effective instruction without an admitted user record must not become "latest".
        set_control(
            agent,
            json!({"current_instruction":"legacy drafted prompt","current_instruction_entry_id":"legacy"}),
        );
        let mut messages = history_after_correction();
        project(agent, &mut messages);
        let mentions_payload = messages.iter().any(|message| {
            message["dial_task_context"] == true
                && intent_payload(message["content"].as_str().unwrap_or_default()).is_some()
        });
        assert!(
            !mentions_payload,
            "no admitted provenance, no intent payload"
        );
    });
}

#[test]
fn steering_supersedes_an_older_admitted_user_message() {
    with_agent("", |agent| {
        let mut control = json!({});
        record(
            &mut control,
            "Build the example.",
            json!("entry-old"),
            Kind::Turn,
        );
        let steering = agent
            .session
            .append(json!({"role":"user","content":CORRECTION}))
            .unwrap();
        record(&mut control, CORRECTION, json!(steering), Kind::Steering);
        set_control(agent, control);
        let mut admitted = Vec::new();
        agent.session.extend_model_history(&mut admitted);
        let mut visible = history_after_correction();
        visible[3] = admitted.pop().unwrap();
        project(agent, &mut visible);
        assert_eq!(
            visible
                .iter()
                .filter(|m| m["content"] == CORRECTION)
                .count(),
            1
        );
        assert!(visible.iter().all(|m| m["dial_task_context"] != true));
        let mut messages = history_after_correction();
        project(agent, &mut messages);
        let content = task_context(&messages)["content"]
            .as_str()
            .unwrap()
            .to_owned();
        let payload = intent_payload(&content).expect("steering payload");
        assert_eq!(payload["entry_id"], steering);
        assert_eq!(payload["kind"], "user_steering");
        assert_eq!(payload["text"], CORRECTION);
        assert!(!content.contains("entry-old"));
    });
}

#[test]
fn long_unicode_request_is_utf8_safe_with_explicit_truncation() {
    with_agent("", |agent| {
        let head = "前置✓🚀";
        let long = format!("{}{}END-SUFFIX", head, "ü字".repeat(4000));
        let mut control = json!({});
        record(&mut control, &long, json!("entry-long"), Kind::Turn);
        set_control(agent, control);

        let mut messages = history_after_correction();
        project(agent, &mut messages);
        let content = task_context(&messages)["content"]
            .as_str()
            .unwrap()
            .to_owned();
        let payload = intent_payload(&content).expect("long request payload");
        let text = payload["text"].as_str().unwrap();
        assert_eq!(payload["text_truncated"], true);
        assert!(text.len() <= 4096, "excerpt is {} bytes", text.len());
        assert!(text.starts_with(head), "head preserved: {text:?}");
        assert!(
            text.ends_with("END-SUFFIX"),
            "raw suffix preserved: {text:?}"
        );
    });
}

#[test]
fn short_unicode_request_is_exact_and_not_marked_truncated() {
    with_agent("", |agent| {
        let short = "fix \"parser\"\n\tuse \\ path 🚀 ünïcode";
        let mut control = json!({});
        record(&mut control, short, json!("entry-short"), Kind::Turn);
        set_control(agent, control);

        let mut messages = history_after_correction();
        project(agent, &mut messages);
        let payload = intent_payload(task_context(&messages)["content"].as_str().unwrap()).unwrap();
        assert_eq!(payload["text"], short);
        assert_eq!(payload["text_truncated"], false);
    });
}

#[test]
fn correction_survives_failure_cap_without_repeating_todo_focus() {
    with_agent(EFFICIENCY_OFF, |agent| {
        let mut control = json!({});
        record(
            &mut control,
            CORRECTION,
            json!("entry-correction"),
            Kind::Turn,
        );
        set_control(agent, control);
        let set = agent.todo.call(&json!({"op":"set","tasks":[
            {"content":"Inspect the parser","status":"in_progress"},
            {"content":"Patch the parser","status":"pending"}
        ]}));
        assert!(!set.is_error, "todo setup failed: {}", set.text);

        let mut messages = history_after_correction();
        project(agent, &mut messages);
        let tool_end = messages.iter().rposition(|m| m["role"] == "tool").unwrap();
        assert!(messages.iter().all(|m| m["dial_guidance"] != "todo"));
        let mut failure =
            json!({"role":"user","content":"Recover from the failed edit.","dial_transient":true});
        crate::agent::run::guidance::tag(
            &mut failure,
            crate::agent::run::guidance::Priority::Failure,
        );
        messages.push(failure);
        let dropped = crate::agent::run::guidance::cap(&mut messages);
        assert!(
            dropped
                .iter()
                .all(|m| { intent_payload(m["content"].as_str().unwrap_or_default()).is_none() }),
            "the user-correction note must never be dropped by the advice cap"
        );
        let survivor_index = messages
            .iter()
            .rposition(|m| {
                m["dial_task_context"] == true
                    && intent_payload(m["content"].as_str().unwrap_or_default()).is_some()
            })
            .expect("correction context must survive the cap");
        assert!(
            survivor_index > tool_end,
            "correction must remain after the tool round"
        );
        let payload =
            intent_payload(messages[survivor_index]["content"].as_str().unwrap()).unwrap();
        assert_eq!(payload["entry_id"], "entry-correction");
        assert_eq!(payload["text"], CORRECTION);
        assert!(
            messages
                .iter()
                .any(|m| m["content"] == "Recover from the failed edit."),
            "the higher-priority failure note must survive"
        );
    });
}

#[test]
fn hermetic_requests_inject_no_user_request_context() {
    with_agent("", |agent| {
        let mut control = json!({});
        record(
            &mut control,
            CORRECTION,
            json!("entry-correction"),
            Kind::Turn,
        );
        set_control(agent, control);
        agent.hermetic = true;

        let mut messages = history_after_correction();
        project(agent, &mut messages);
        assert!(
            messages
                .iter()
                .all(|message| message["dial_task_context"] != true
                    || intent_payload(message["content"].as_str().unwrap_or_default()).is_none()),
            "a hermetic request must not carry admitted user provenance"
        );
    });
}

#[test]
fn empty_or_non_user_latest_records_yield_no_request_context() {
    let cases = [
        json!({"latest":{"text":"   ","entry_id":"e","kind":"user_turn"}}),
        json!({"latest":{"text":"peer note","entry_id":"e","kind":"peer_message"}}),
        json!({"latest":{"text":"draft","entry_id":"e","kind":"effective_instruction"}}),
        json!({"latest":{"text":"no kind","entry_id":"e"}}),
    ];
    for intent in cases {
        with_agent("", |agent| {
            set_control(agent, json!({"user_intent": intent}));
            let mut messages = history_after_correction();
            project(agent, &mut messages);
            assert!(
                messages
                    .iter()
                    .all(|message| message["dial_task_context"] != true
                        || intent_payload(message["content"].as_str().unwrap_or_default())
                            .is_none()),
                "non-admitted latest record must not be projected: {intent}"
            );
        });
    }
}

#[test]
fn turn_optimizer_keeps_raw_provenance_out_of_the_request_tail() {
    with_agent("[experimental]\nturn_optimizer=true", |agent| {
        let mut control = json!({"current_instruction":"Reviewed parser task"});
        record(&mut control, CORRECTION, json!("entry-drafted"), Kind::Turn);
        set_control(agent, control);
        let mut messages = vec![json!({"role":"user","content":"Reviewed parser task"})];

        project(agent, &mut messages);

        assert!(messages.iter().all(|message| {
            message["dial_task_context"] != true
                || intent_payload(message["content"].as_str().unwrap_or_default()).is_none()
        }));
        assert_eq!(
            agent.session.control_state()["user_intent"]["latest"]["text"],
            CORRECTION
        );
        assert!(
            messages
                .iter()
                .any(|message| message["content"] == "Reviewed parser task")
        );
    });
}

/// Plan mode travels as a request-tail notice restated from current state, so toggling it leaves
/// the cached system messages byte-identical.
#[test]
fn plan_mode_is_a_tail_notice_not_a_system_prompt_rewrite() {
    with_agent("", |agent| {
        let in_system = |agent: &Agent<'_>| {
            agent
                .system_messages()
                .iter()
                .any(|message| message.to_string().contains("Plan mode"))
        };
        agent.set_plan_mode(true);
        assert!(
            !in_system(agent),
            "plan mode text stays out of the system band"
        );
        let mut messages = vec![json!({"role":"user","content":"plan the change"})];
        project(agent, &mut messages);
        let notice = messages.last().unwrap();
        assert_eq!(notice["dial_mode_notice"], true);
        assert_eq!(notice["dial_transient"], true);
        let text = notice["content"].as_str().unwrap();
        assert!(
            text.starts_with("<dial-notice kind=\"session_mode\">"),
            "{text}"
        );
        assert!(text.contains("Plan mode is on"), "{text}");
        agent.set_plan_mode(false);
        let mut messages = vec![json!({"role":"user","content":"do it"})];
        project(agent, &mut messages);
        assert!(
            messages
                .iter()
                .all(|message| message["dial_mode_notice"] != true)
        );
        assert!(!in_system(agent));
    });
}

fn observation(id: &str, text: &str) -> Value {
    json!({"role":"tool","tool_call_id":id,"content":text,
        "dial_evidence":{"observation":"src/a.rs:1-40","artifact":format!("artifact://{id}")}})
}

/// Two requests of one tool loop: the second re-reads a resource the first already returned.
/// Under pressure with `supersede_reads`/`drop_useless`, the projection would replace the older
/// read with a placeholder, which rewrites a sent turn.
fn rewrite_prone_requests(
    identity: crate::config::compaction::CompactionIdentity<'_>,
) -> (Chat, Chat) {
    let policy = sent_history_policy(
        crate::agent::workflow::evidence::Policy {
            warm_tokens: 10_000,
            pressure: true,
            protect_tokens: 0,
            supersede_reads: true,
            drop_useless: true,
        },
        identity,
    );
    let mut memo = Supersession::default();
    let call = |id: &str| json!({"role":"assistant","content":"","tool_calls":[{"id":id,"type":"function","function":{"name":"read","arguments":"{}"}}]});
    let first = vec![
        json!({"role":"user","content":"fix a.rs"}),
        call("1"),
        observation("1", &"old body ".repeat(4_000)),
    ];
    let mut second = first.clone();
    second.extend([call("2"), observation("2", "new body")]);
    let mut project = |mut messages: Vec<Value>| {
        crate::agent::workflow::evidence::project(&mut messages, &mut memo, &policy);
        Chat {
            messages,
            tools: vec![],
            temperature: 0.0,
            max_tokens: 64,
            seed: None,
        }
    };
    (project(first), project(second))
}

#[test]
fn preserved_thinking_models_never_rewrite_sent_history() {
    use crate::agent::window::request_prefix::Tracker;
    use crate::config::compaction::CompactionIdentity;
    let identity = |model| CompactionIdentity {
        provider: "anthropic",
        model,
        agent: None,
    };
    for model in [
        "claude-opus-5-5",
        "us.anthropic.claude-sonnet-5-5",
        "claude-fable-5-1@default",
    ] {
        assert!(identity(model).preserved_thinking(), "{model}");
        let (first, second) = rewrite_prone_requests(identity(model));
        let mut tracker = Tracker::default();
        tracker.assert_appends_only(model, &first);
        tracker.assert_appends_only(model, &second);
    }
    // Elsewhere the same configuration still supersedes the older read.
    let (first, second) = rewrite_prone_requests(identity("claude-opus-5"));
    assert!(!identity("claude-opus-5").preserved_thinking());
    let mut tracker = Tracker::default();
    tracker.observe("claude-opus-5", &first);
    assert!(!tracker.observe("claude-opus-5", &second).appends_only());
    assert!(
        second.messages[2]["content"]
            .as_str()
            .unwrap()
            .starts_with("[Superseded")
    );
}

#[test]
fn efficiency_projects_new_exact_repeats_before_pressure_but_preserves_opt_outs() {
    for (enabled, hermetic, preserved) in [
        (true, false, false),
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let routing = if preserved {
            "provider='anthropic'\nmodel='claude-opus-5-5'\n"
        } else {
            ""
        };
        with_agent(
            &format!("{routing}[efficiency]\nenabled={enabled}"),
            |agent| {
                agent.hermetic = hermetic;
                let pair = |id: &str| {
                    vec![
                        json!({"role":"assistant","tool_calls":[{"id":id,"function":{"name":"grep","arguments":"{\"pattern\":\"needle\"}"}}]}),
                        json!({"role":"tool","tool_call_id":id,"content":"needle: matching row\n".repeat(400),"dial_evidence":{"artifact":format!("artifact://{id}"),"is_error":false}}),
                    ]
                };
                let mut history = pair("first");
                let mut memo = Supersession::default();
                let mut packet = PacketCache::default();
                let mut first = history.clone();
                agent
                    .project_history(&mut first, &[], 0, &mut packet, &mut memo, None)
                    .unwrap();
                history.extend(pair("repeat"));
                let mut second = history.clone();
                agent
                    .project_history(&mut second, &[], 0, &mut packet, &mut memo, None)
                    .unwrap();
                assert_eq!(&second[..2], &first[..2], "already-sent prefix");
                assert_eq!(
                    second[3]["content"]
                        .as_str()
                        .unwrap()
                        .starts_with("[Exact repeat"),
                    enabled && !hermetic && !preserved,
                    "enabled={enabled}, hermetic={hermetic}, preserved={preserved}"
                );
                assert_eq!(second[2]["tool_calls"], history[2]["tool_calls"]);
            },
        );
    }
}

#[test]
fn efficiency_folds_only_superseded_plain_write_bodies() {
    for mode in [
        "on",
        "off",
        "hermetic",
        "preserved",
        "native",
        "failed",
        "pending",
        "ambiguous",
        "other path",
        "small",
    ] {
        let routing = if mode == "preserved" {
            "provider='anthropic'\nmodel='claude-opus-5-5'\n"
        } else {
            "provider='anthropic'\nmodel='claude-opus-5'\nmodel_profile='nocache'\n[model_profiles.nocache]\nprovider='anthropic'\nmodel='claude-opus-5'\nprompt_cache=false\n"
        };
        with_agent(
            &format!("{routing}[efficiency]\nenabled={}", mode != "off"),
            |agent| {
                agent.hermetic = mode == "hermetic";
                let args = json!({"path":"pattern.txt", "content":"β".repeat(if mode == "small" {511} else {512})});
                let path = if mode == "other path" {
                    "dir/pattern.txt"
                } else {
                    "pattern.txt"
                };
                let mut history = vec![
                    json!({"role":"assistant","tool_calls":[{"id":"old","function":{"name":"write","arguments":args.to_string()}}]}),
                    json!({"role":"tool","tool_call_id":"old","content":"old receipt","is_error":false}),
                    json!({"role":"assistant","tool_calls":[{"id":"new","function":{"name":"write","arguments":{"path":path,"content":"short"}}}]}),
                    json!({"role":"tool","tool_call_id":"new","content":"new receipt","is_error":mode == "failed"}),
                ];
                match mode {
                    "native" => {
                        history[0]["dial_provider_content"] =
                            json!([{"type":"thinking","signature":"signed"}])
                    }
                    "pending" => {
                        history.pop();
                    }
                    "ambiguous" => history.push(history[3].clone()),
                    _ => {}
                }
                let mut projected = history.clone();
                project(agent, &mut projected);
                if mode == "on" {
                    let raw = projected[0]["tool_calls"][0]["function"]["arguments"]
                        .as_str()
                        .unwrap();
                    let pointer: Value = serde_json::from_str(raw).unwrap();
                    assert_eq!(pointer["path"], args["path"]);
                    assert!(raw.len() < args.to_string().len());
                    let uri = pointer["content"]
                        .as_str()
                        .unwrap()
                        .split_whitespace()
                        .find(|part| part.starts_with("artifact://"))
                        .unwrap()
                        .trim_end_matches('.');
                    let retained = agent
                        .workspace
                        .artifacts()
                        .unwrap()
                        .read_text(uri, 4096)
                        .unwrap()
                        .unwrap();
                    assert_eq!(serde_json::from_str::<Value>(&retained).unwrap(), args);
                    projected[0]["tool_calls"][0]["function"]["arguments"] =
                        json!(args.to_string());
                }
                assert_eq!(projected[..history.len()], history, "{mode}");
            },
        );
    }
}

#[test]
fn history_projection_mode_append_only_disables_all_sent_history_rewrites() {
    let base = crate::agent::workflow::evidence::Policy {
        warm_tokens: 4096,
        pressure: true,
        protect_tokens: 2048,
        supersede_reads: true,
        drop_useless: true,
    };
    let locked = HistoryProjectionMode::AppendOnly.apply(base);
    assert!(!HistoryProjectionMode::AppendOnly.allows_history_rewrite());
    assert_eq!(locked.warm_tokens, 0);
    assert!(!locked.pressure);
    assert!(!locked.supersede_reads);
    assert!(!locked.drop_useless);
    assert_eq!(locked.protect_tokens, 2048);

    let rewritable = HistoryProjectionMode::Rewritable.apply(base);
    assert!(HistoryProjectionMode::Rewritable.allows_history_rewrite());
    assert_eq!(rewritable.warm_tokens, 4096);
    assert!(rewritable.pressure);
    assert!(rewritable.supersede_reads);
    assert!(rewritable.drop_useless);
}

#[test]
fn strip_local_reasoning_drops_prior_turns_and_oversized_active_turn_reasoning() {
    let mut messages = vec![
        json!({"role":"user","content":"Turn 1"}),
        json!({"role":"assistant","content":"Done 1","reasoning_content":"Old turn 1 thought"}),
        json!({"role":"user","content":"Turn 2"}),
        json!({"role":"assistant","content":"","reasoning_content":"Step 1 thought","tool_calls":[{"id":"c1","function":{"name":"read","arguments":"{}"}}]}),
        json!({"role":"tool","tool_call_id":"c1","content":"file"}),
        json!({"role":"assistant","content":"","reasoning_content":"Latest step thought","tool_calls":[{"id":"c2","function":{"name":"edit","arguments":"{}"}}]}),
    ];
    strip_local_reasoning(&mut messages);
    assert!(messages[1].get("reasoning_content").is_none());
    assert_eq!(messages[3]["reasoning_content"], "Step 1 thought");
    assert_eq!(messages[5]["reasoning_content"], "Latest step thought");

    // When earlier active-turn reasoning exceeds the cap, older active steps drop too while the
    // immediately preceding assistant step stays intact.
    let big = "pondering ".repeat(2000);
    messages[3]["reasoning_content"] = json!(big);
    strip_local_reasoning(&mut messages);
    assert!(messages[3].get("reasoning_content").is_none());
    assert_eq!(messages[5]["reasoning_content"], "Latest step thought");

    // Provider-signed thinking blocks are never touched.
    let mut signed = vec![
        json!({"role":"user","content":"Turn 1"}),
        json!({"role":"assistant","content":"ok","reasoning_content":"keep","dial_provider_content":[{"type":"thinking","thinking":"keep"}]}),
        json!({"role":"user","content":"Turn 2"}),
    ];
    strip_local_reasoning(&mut signed);
    assert_eq!(signed[1]["reasoning_content"], "keep");
}

#[test]
fn local_route_preserves_prefix_before_pressure_and_strips_prior_turn_reasoning() {
    with_agent(
        "provider='local'\nmodel='local-test'\n[compaction]\nsupersede_reads=true\n",
        |agent| {
            let mut messages = vec![
                json!({"role":"user","content":"First turn"}),
                json!({"role":"assistant","content":"Done","reasoning_content":"Stale prior reasoning"}),
                json!({"role":"user","content":"Second turn"}),
                json!({"role":"assistant","tool_calls":[{"id":"r1","function":{"name":"read","arguments":"{\"path\":\"a.rs\"}"}}]}),
                json!({"role":"tool","tool_call_id":"r1","content":"fn main() {}\n".repeat(120),"dial_evidence":{"artifact":"artifact://r1","is_error":false,"observation":"read:a.rs"}}),
                json!({"role":"assistant","tool_calls":[{"id":"r2","function":{"name":"read","arguments":"{\"path\":\"a.rs\"}"}}]}),
                json!({"role":"tool","tool_call_id":"r2","content":"fn main() {}\n".repeat(120),"dial_evidence":{"artifact":"artifact://r2","is_error":false,"observation":"read:a.rs"}}),
            ];
            project(agent, &mut messages);
            assert!(
                messages[1].get("reasoning_content").is_none(),
                "prior turn reasoning_content must be stripped on local routes"
            );
            assert!(
                !messages[4]["content"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with("[Superseded"),
                "local routes keep earlier reads intact before pressure to preserve KV cache"
            );
        },
    );
}

#[test]
fn a_template_that_keeps_thinking_gets_the_history_unstripped() {
    with_agent("provider='local'\nmodel='local-test'", |agent| {
        for keeps in [false, true] {
            agent.local_session.facts.preserves_thinking = keeps;
            let mut messages = vec![
                json!({"role":"user","content":"First turn"}),
                json!({"role":"assistant","content":"Done","reasoning_content":"Prior thought"}),
                json!({"role":"user","content":"Second turn"}),
            ];
            project(agent, &mut messages);
            assert_eq!(
                messages[1].get("reasoning_content").is_some(),
                keeps,
                "keeps={keeps}"
            );
        }
    });
}

#[test]
fn cached_cloud_route_preserves_prefix_before_pressure_unless_cache_disabled() {
    with_agent(
        "provider='anthropic'\nmodel='claude-opus-5'\n[compaction]\npreserve_prefix=false\nsupersede_reads=true\n[efficiency]\nenabled=false\n",
        |agent| {
            let mut messages = vec![
                json!({"role":"user","content":"Inspect a.rs"}),
                json!({"role":"assistant","tool_calls":[{"id":"r1","function":{"name":"read","arguments":"{\"path\":\"a.rs\"}"}}]}),
                json!({"role":"tool","tool_call_id":"r1","content":"fn main() {}\n".repeat(120),"dial_evidence":{"artifact":"artifact://r1","is_error":false,"observation":"read:a.rs"}}),
                json!({"role":"assistant","tool_calls":[{"id":"r2","function":{"name":"read","arguments":"{\"path\":\"a.rs\"}"}}]}),
                json!({"role":"tool","tool_call_id":"r2","content":"fn main() {}\n".repeat(120),"dial_evidence":{"artifact":"artifact://r2","is_error":false,"observation":"read:a.rs"}}),
            ];
            project(agent, &mut messages);
            assert!(
                !messages[2]["content"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with("[Superseded"),
                "cached cloud routes should keep earlier reads intact before pressure to preserve prompt cache"
            );
        },
    );
    with_agent(
        "provider='anthropic'\nmodel='claude-opus-5'\nmodel_profile='nocache'\n[model_profiles.nocache]\nprovider='anthropic'\nmodel='claude-opus-5'\nprompt_cache=false\n[compaction]\npreserve_prefix=false\nsupersede_reads=true\n[efficiency]\nenabled=false\n",
        |agent| {
            let mut messages = vec![
                json!({"role":"user","content":"Inspect a.rs"}),
                json!({"role":"assistant","tool_calls":[{"id":"r1","function":{"name":"read","arguments":"{\"path\":\"a.rs\"}"}}]}),
                json!({"role":"tool","tool_call_id":"r1","content":"fn main() {}\n".repeat(120),"dial_evidence":{"artifact":"artifact://r1","is_error":false,"observation":"read:a.rs"}}),
                json!({"role":"assistant","tool_calls":[{"id":"r2","function":{"name":"read","arguments":"{\"path\":\"a.rs\"}"}}]}),
                json!({"role":"tool","tool_call_id":"r2","content":"fn main() {}\n".repeat(120),"dial_evidence":{"artifact":"artifact://r2","is_error":false,"observation":"read:a.rs"}}),
            ];
            project(agent, &mut messages);
            assert!(
                messages[2]["content"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with("[Superseded"),
                "explicit prompt_cache=false should still allow mid-turn read supersession"
            );
        },
    );
}

#[test]
fn worker_and_main_requests_share_the_history_policy() {
    let config = |model: &str| {
        toml::from_str::<crate::config::Config>(&format!(
            "{model}\n[compaction]\nsupersede_reads=true\ndrop_useless=true\n"
        ))
        .unwrap()
    };
    let hosted = config("provider='gemini'\nmodel='gemini-2.5-pro'");
    let uncached = config(
        "provider='gemini'\nmodel='gemini-2.5-pro'\nmodel_profile='nocache'\n[model_profiles.nocache]\nprovider='gemini'\nmodel='gemini-2.5-pro'\nprompt_cache=false\n",
    );
    for agent in [None, Some("explore")] {
        for (name, config, local_route, estimate, preserved) in [
            ("cached, room left", &hosted, false, 1_000, true),
            ("cached, under pressure", &hosted, false, 99_000, false),
            ("uncached", &uncached, false, 1_000, false),
            ("local, room left", &uncached, true, 1_000, true),
            ("local, under pressure", &uncached, true, 99_000, false),
        ] {
            let selection = config.selection();
            let policy = history_policy(
                config,
                crate::config::compaction::CompactionIdentity {
                    provider: &selection.provider,
                    model: &selection.model,
                    agent,
                },
                HistoryRequest {
                    window: 100_000,
                    estimate,
                    local_route,
                    economy: true,
                    replay_only: false,
                },
            )
            .unwrap();
            assert_eq!(policy.prefix_preserve, preserved, "{name} {agent:?}");
            assert_eq!(policy.evidence.supersede_reads, !preserved, "{name}");
            assert_eq!(policy.evidence.drop_useless, !preserved, "{name}");
            assert_eq!(policy.evidence.pressure, estimate == 99_000, "{name}");
        }
    }
}

#[test]
fn readonly_approval_and_client_context_stay_out_of_system_band_and_project_transiently() {
    with_agent("", |agent| {
        agent.set_approval(crate::config::types::Approval::Readonly);
        agent.set_client_context(Some(crate::agent::ClientContext {
            voice_mode: true,
            voice_instructions: None,
            collab_mode: true,
            active_panel: Some("files".into()),
            active_file: Some(crate::agent::ClientFileFocus {
                path: "src/lib.rs".into(),
                lines: Some((1, 20)),
                selection: None,
                dirty: Some(false),
            }),
            browser: Some(crate::agent::ClientBrowserFocus {
                url: "http://localhost:1420".into(),
                title: Some("Dial".into()),
                visible: Some(true),
            }),
        }));
        let system_text: String = agent
            .system_messages()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(!system_text.contains("Readonly approval"));
        assert!(!system_text.contains("Voice reply"));
        let mut messages = vec![json!({"role":"user","content":"check this"})];
        let mut control = agent.session.control_state();
        control["current_instruction"] = json!("check this");
        agent.session.set_control_state(control).unwrap();
        project(agent, &mut messages);
        let mode = messages
            .iter()
            .find(|m| m["dial_mode_notice"] == true)
            .expect("readonly mode notice");
        assert!(
            mode["content"]
                .as_str()
                .unwrap()
                .contains("Readonly approval")
        );
        let client = messages
            .iter()
            .find(|m| m["dial_client_context"] == true)
            .expect("client context notice");
        let text = client["content"].as_str().unwrap();
        assert!(text.contains("kind=\"client_context\""));
        assert!(text.contains("Voice reply"));
        assert!(text.contains("Collab partner"));
        assert!(text.contains("src/lib.rs"));
        assert!(text.contains("http://localhost:1420"));

        // Approval remains transient. Unattended delivery belongs to the turn's stable prefix.
        agent.set_approval(crate::config::types::Approval::Ask);
        agent.set_shared_unattended(true);
        agent.rebuild_system();
        let mode_text = agent.mode_notice().expect("ask notice");
        assert!(mode_text.contains("Ask approval"));
        let delivery = crate::agent::prompts::system::UNATTENDED_DELIVERY.trim();
        assert!(!mode_text.contains(delivery));
        assert!(agent.system_messages().iter().any(|m| {
            m["content"]
                .as_str()
                .is_some_and(|text| text.contains(delivery))
        }));

        // Ephemeral orientation deduplication caches clear on context rewrite/compaction.
        agent.last_vcs_notice = Some("vcs".into());
        agent.background.last_notice = Some("jobs".into());
        agent.last_route_notice = Some("route".into());
        agent.reset_ephemeral_orientation();
        assert!(agent.last_vcs_notice.is_none());
        assert!(agent.background.last_notice.is_none());
        assert!(agent.last_route_notice.is_none());

        // Unattended alone must not add a transient message.
        agent.set_approval(crate::config::types::Approval::Auto);
        agent.set_client_context(None);
        let mut messages = vec![json!({"role":"user","content":"next"})];
        project(agent, &mut messages);
        assert!(
            messages
                .iter()
                .all(|m| m["dial_mode_notice"] != true && m["dial_client_context"] != true)
        );
        agent.set_shared_unattended(false);
        agent.rebuild_system();
        assert!(agent.system_messages().iter().all(|m| {
            !m["content"]
                .as_str()
                .is_some_and(|text| text.contains(delivery))
        }));
    });
}

#[test]
fn assembled_observation_request_sizes() {
    with_agent(
        "context_window=128000\n[efficiency]\nenabled=true\ntask_packet=false\n[harness]\ntools=['read','grep']",
        |agent| {
            let size = |chat: &Chat| {
                serde_json::to_vec(&json!({"messages":chat.messages,"tools":chat.tools}))
                    .unwrap()
                    .len()
            };
            let overhead = size(&agent.projected_fixed_request(None).unwrap());
            for case in ["unique", "read", "rows", "changed", "medium"] {
                let read = matches!(case, "read" | "changed");
                let mut history = vec![
                    json!({"role":"user","content":"Inspect the input and confirm the result."}),
                ];
                for round in 0..2 {
                    let id = format!("call-{round}");
                    let (name, args) = if read {
                        ("read", json!({"path":"report.txt"}))
                    } else {
                        ("grep", json!({"pattern":"total"}))
                    };
                    let mut text = String::new();
                    if read {
                        text.push_str("[report.txt#ABCD]\n");
                    }
                    for n in 1..=if case == "medium" { 40 } else { 180 } {
                        let changed =
                            case == "unique" || (matches!(case, "rows" | "changed") && n == 90);
                        let value = if changed { round + 10 } else { 10 };
                        let path = if read { "" } else { "report.txt:" };
                        text.push_str(&format!("{path}{n}:total amount for row {n}: {value}\n"));
                    }
                    let mut evidence =
                        json!({"artifact":format!("artifact://{round:064}"),"is_error":false});
                    if read {
                        evidence["observation"] = json!(args.to_string());
                        evidence["source"] = json!({"path":"report.txt","sha":format!("{:064}",if case == "changed" {round} else {0})});
                    }
                    history.push(json!({"role":"assistant","tool_calls":[{"id":id,"function":{"name":name,"arguments":args.to_string()}}]}));
                    history.push(json!({"role":"tool","tool_call_id":id,"content":text,"dial_evidence":evidence}));
                }
                let request = agent.projected_request(&history, None).unwrap();
                let bytes = size(&request);
                // Same assembled request, restoring only the full tool payload. This
                // paired control cancels unrelated prompt/schema changes between runs.
                let mut full = request.clone();
                let repeat = full
                    .messages
                    .iter_mut()
                    .find(|m| m["tool_call_id"] == "call-1")
                    .unwrap();
                repeat["content"] = history[4]["content"].clone();
                let before = size(&full);
                eprintln!(
                    "{case}: full={before}, request={bytes}, fixed={overhead}, history={}",
                    bytes - overhead
                );
                let result = request
                    .messages
                    .iter()
                    .find(|m| m["tool_call_id"] == "call-1")
                    .unwrap();
                let visible = result["content"].as_str().unwrap();
                if matches!(case, "unique" | "changed") {
                    assert_eq!(bytes, before);
                    assert_eq!(result["content"], history[4]["content"]);
                } else {
                    assert!(bytes + 1024 < before);
                    assert!(visible.contains(&format!("artifact://{:064}", 1)), "{case}");
                    assert!(visible.len() < history[4]["content"].as_str().unwrap().len() / 2);
                    if case == "rows" {
                        assert!(visible.contains("report.txt:90:total amount for row 90: 11\n"));
                    }
                }
                assert_eq!(
                    request
                        .messages
                        .iter()
                        .find(|m| m["tool_call_id"] == "call-0")
                        .unwrap()["content"],
                    history[2]["content"]
                );
            }
        },
    );
}

#[test]
fn repeated_local_tools_keep_the_new_witness_and_search_coverage() {
    with_agent("[efficiency]\nenabled=true\ntask_packet=false", |agent| {
        let root = agent.workspace.root();
        let source = "total amount from the daily input\n".repeat(60);
        std::fs::write(root.join("a.txt"), source).unwrap();
        for (tool, args) in [
            ("read", json!({"path":"a.txt"})),
            ("grep", json!({"pattern":"total", "limit":150})),
        ] {
            let mut history = Vec::new();
            for round in 0..2 {
                std::fs::write(
                    root.join("b.txt"),
                    format!("total {round}\ntotal retained row\n"),
                )
                .unwrap();
                let output = crate::tools::execute(&agent.workspace, tool, &args, 5);
                assert!(!output.is_error, "{}", output.text);
                let mut evidence =
                    json!({"artifact":format!("artifact://{round:064}"),"is_error":false});
                if tool == "read" {
                    evidence["observation"] = json!(args.to_string());
                    evidence["source"] = json!({"path":"a.txt","sha":output.data.as_ref().unwrap()["read_coverage"]["source_sha256"]});
                }
                let id = format!("call-{round}");
                let mut result = crate::tools::surface::outcome::message(&id, &output);
                result["dial_evidence"] = evidence;
                history.push(json!({"role":"assistant","tool_calls":[{"id":id,"function":{"name":tool,"arguments":args.to_string()}}]}));
                history.push(result);
            }
            let mut memo = Supersession::default();
            let mut packet = PacketCache::default();
            let mut send = |history: &[Value]| {
                let mut request = history.to_vec();
                agent
                    .project_history(&mut request, &[], 0, &mut packet, &mut memo, None)
                    .unwrap();
                request
            };
            let visible = send(&history);
            assert_eq!(send(&history), visible);
            let text = visible[3]["content"].as_str().unwrap();
            let original = history[3]["content"].as_str().unwrap();
            assert!(text.len() < original.len() / 2, "{tool}: {text}");
            if tool == "grep" {
                assert!(
                    text.contains("b.txt:1:total 1\nb.txt:2:total retained row\n"),
                    "{text}"
                );
                for line in original.lines().filter(|line| line.starts_with('[')) {
                    assert!(text.contains(line), "{line} missing in {text}");
                }
            }
            assert_eq!(send(&history[2..])[1]["content"], original);
        }
    });
}

#[test]
fn cached_cloud_route_preserves_write_arguments_before_pressure_and_replays_frozen_ones() {
    with_agent(
        "provider='anthropic'\nmodel='claude-opus-5'\n[efficiency]\nenabled=true\n",
        |agent| {
            let args = json!({"path":"pattern.txt", "content":"β".repeat(600)});
            let history = vec![
                json!({"role":"assistant","tool_calls":[{"id":"old","function":{"name":"write","arguments":args.to_string()}}]}),
                json!({"role":"tool","tool_call_id":"old","content":"old receipt","is_error":false}),
                json!({"role":"assistant","tool_calls":[{"id":"new","function":{"name":"write","arguments":{"path":"pattern.txt","content":"short"}}}]}),
                json!({"role":"tool","tool_call_id":"new","content":"new receipt","is_error":false}),
            ];
            let mut memo = Supersession::default();
            let mut packet = PacketCache::default();
            let mut first = history.clone();
            agent
                .project_history(&mut first, &[], 0, &mut packet, &mut memo, None)
                .unwrap();
            assert_eq!(
                first[0]["tool_calls"][0]["function"]["arguments"],
                history[0]["tool_calls"][0]["function"]["arguments"],
                "cached cloud routes must not rewrite earlier write arguments before pressure"
            );

            // Once an argument projection is frozen (e.g. under pressure), replay keeps it stable.
            let artifacts = agent.workspace.artifacts().unwrap();
            let mut seed = history.clone();
            crate::agent::workflow::evidence::project_arguments(
                &mut seed, &mut memo, artifacts, 0, 0, true,
            );
            let mut replayed = history.clone();
            agent
                .project_history(&mut replayed, &[], 0, &mut packet, &mut memo, None)
                .unwrap();
            assert_eq!(
                replayed[0]["tool_calls"][0]["function"]["arguments"],
                seed[0]["tool_calls"][0]["function"]["arguments"],
                "already-frozen argument projection must remain byte-stable while prefix is preserved"
            );
        },
    );
}

#[test]
fn projected_request_preserving_prefix_does_not_add_new_prunings_under_pressure() {
    with_agent(
        "provider='openai'\nmodel='gpt-5'\n[compaction]\nsupersede_reads=true\ndrop_useless=true\n[efficiency]\nenabled=true\n",
        |agent| {
            agent.context_cap = Some(8_192);
            let mut history = Vec::new();
            for i in 0..8 {
                let id = format!("c{i}");
                history.push(json!({"role":"assistant","tool_calls":[{"id":id,"function":{"name":"read","arguments":"{\"path\":\"a.rs\"}"}}]}));
                history.push(json!({"role":"tool","tool_call_id":id,"content":"x".repeat(6_000),"dial_evidence":{"artifact":format!("artifact://{id}"),"is_error":false,"observation":"read:a.rs"}}));
            }
            let preserved = agent
                .projected_request_preserving_prefix(&history, None)
                .unwrap();
            let first_preserved = preserved
                .messages
                .iter()
                .find(|m| m["tool_call_id"] == "c0")
                .unwrap()["content"]
                .as_str()
                .unwrap();
            assert!(
                !first_preserved.starts_with("[Superseded")
                    && !first_preserved.starts_with("[Older "),
                "prefix-preserving projection must not add new rewrites under pressure: {first_preserved}"
            );

            let normal = agent.projected_request(&history, None).unwrap();
            let first_normal = normal
                .messages
                .iter()
                .find(|m| m["tool_call_id"] == "c0")
                .unwrap()["content"]
                .as_str()
                .unwrap();
            assert!(
                first_normal.starts_with("[Superseded") || first_normal.starts_with("[Older "),
                "normal projection under pressure still rewrites stale observations: {first_normal}"
            );
        },
    );
}

#[test]
fn early_compaction_can_reclaim_obsolete_reads_before_summarizing() {
    with_agent(
        "provider='openai'\nmodel='gpt-5'\n[compaction]\nthreshold_tokens=16000\n",
        |agent| {
            agent.context_cap = Some(128_000);
            agent.hermetic = true;
            let call = |id: &str| json!({"role":"assistant","tool_calls":[{"id":id,"function":{"name":"read","arguments":"{}"}}]});
            let mut history = vec![
                call("old"),
                observation("old", &"obsolete line\n".repeat(5000)),
                call("failed"),
                observation("failed", "diagnostic"),
                call("new"),
                observation("new", &"current line\n".repeat(2000)),
            ];
            history[3]["dial_evidence"]["is_error"] = json!(true);
            let mut request = history.clone();
            project(agent, &mut request);
            assert!(
                request[1]["content"]
                    .as_str()
                    .unwrap()
                    .contains("artifact://old")
            );
            for i in [3, 5] {
                assert_eq!(request[i]["content"], history[i]["content"]);
            }
        },
    );
}
