//! Automatic and manual summaries, preserved state and insufficient savings.
use super::*;

#[test]
fn compaction_keeps_recent_turns_and_replaces_older_ones_with_a_summary() {
    // Summarizer windows are answered by content: a large fixed prompt on a 32k window can split the
    // summary into several calls, and each must receive the same summary.
    let chat = Mutex::new(std::collections::VecDeque::from([
        Reply::Say(format!(
            "first answer {}",
            (0..1500).map(|i| format!("detail{i} ")).collect::<String>()
        )),
        Reply::Text("second answer"),
        Reply::Text("third answer"),
    ]));
    let server = serve_fn(
        Arc::new(move |request: &Value| {
            let summarizing = request["messages"]
                .as_array()
                .and_then(|messages| messages.last())
                .and_then(|message| message["content"].as_str())
                .is_some_and(|text| text.starts_with("<conversation>"));
            if summarizing {
                return Reply::Text("SUMMARY: the user asked three things");
            }
            chat.lock()
                .pop_front()
                .unwrap_or(Reply::Text("(script exhausted)"))
        }),
        None,
        None,
    );
    let mut e = env(&server.url, "auto");
    // The first answer alone exceeds this budget, while the newest two turns fit.
    e.config.compaction.keep_recent_tokens = 100;
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    for q in ["one?", "two?", "three?"] {
        a.turn(q, &mut ui).unwrap();
    }
    a.compact(&mut ui).unwrap();
    let usage = a.usage().0;
    assert_eq!(
        usage.by_purpose[&dial::llm::usage::Purpose::Agent].requests,
        3
    );
    assert!(usage.by_purpose[&dial::llm::usage::Purpose::Compaction].requests > 0);
    assert_eq!(
        usage.by_purpose[&dial::llm::usage::Purpose::Compaction].requests,
        usage.workers.requests
    );
    let messages = a.session().messages();
    assert_portable_compaction_prefix(&messages, "SUMMARY");
    let rendered = messages
        .iter()
        .map(|m| m["content"].as_str().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("|");
    assert!(
        rendered.contains("two?") && rendered.contains("three?"),
        "recent turns stay verbatim: {rendered}"
    );
    let carried = messages
        .iter()
        .find(|m| m["dial_compaction_critical"] == true)
        .unwrap();
    assert_eq!(
        carried["dial_critical_state"]["runtime_user_request"]["original_goal"],
        "one?"
    );
    assert_eq!(
        carried["dial_critical_state"]["runtime_user_request"]["current_instruction"],
        "three?"
    );
    assert!(
        !rendered.contains("first answer"),
        "old assistant conversation is folded into the summary"
    );
    assert!(
        !messages
            .iter()
            .skip(1)
            .any(|m| m["role"] == "user" && m["content"] == "one?"),
        "the oldest standalone turn is removed from active context"
    );
}

#[test]
fn calibrated_compaction_reports_a_reduction_and_continues_below_the_trigger() {
    use dial::config::compaction::{CompactionMethod, CompactionOptions};

    let mut recovered_tokens = None;
    for (auto_continue, suppress, at_trigger) in [
        (true, false, false),
        (true, false, false),
        (false, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let normal = AtomicUsize::new(0);
        let server = serve_fn(
            Arc::new(move |request: &Value| {
                // Exercise the real tool-free summary route, rejecting the reported bad shape.
                if !request.get("tools").is_some_and(Value::is_array) {
                    return Reply::Http(400, "tools: Input should be a valid array");
                }
                if request["tools"].as_array().unwrap().is_empty() {
                    return Reply::Text(
                        "SUMMARY: preserve the task and continue the unfinished work.",
                    );
                }
                let text = if normal.fetch_add(1, Ordering::SeqCst) == 0 {
                    (0..1500)
                        .map(|i| format!("Inspected item {i}: recorded its current state.\n"))
                        .collect()
                } else {
                    "Recent answer.".into()
                };
                // Provider tokenization is deliberately much larger than bytes/4. Comparing
                // the raw prepared estimate to the calibrated replacement used to show growth.
                Reply::MeasuredSay(text, 70_000)
            }),
            None,
            None,
        );
        let mut e = env(&server.url, "auto");
        e.config.context_window = 200_000;
        e.config.compaction.enabled = false;
        e.config.compaction.mid_turn_enabled = false;
        e.config.compaction.keep_recent_tokens = 100;
        e.config.compaction.auto_continue = auto_continue;
        if let Some(tokens) = recovered_tokens {
            e.config.compaction.threshold_tokens = Some(if at_trigger {
                tokens - 128
            } else {
                tokens + 128
            });
        }
        let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
        let mut ui = Recorder::default();
        a.turn("Inspect the project", &mut ui).unwrap();
        a.turn("Continue the work", &mut ui).unwrap();
        let outcome = a
            .compact_with_options(
                &mut ui,
                CompactionOptions {
                    method: Some(CompactionMethod::Soft),
                    suppress_continuation: suppress,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(outcome.tokens_before > outcome.tokens_after, "{outcome:?}");
        assert_eq!(
            outcome.continue_allowed,
            auto_continue && !suppress && !at_trigger,
            "safe foreground compaction must not pause merely for missing the recovery band: {outcome:?}"
        );
        recovered_tokens.get_or_insert(outcome.tokens_after);
    }
}

#[test]
fn a_single_long_turn_can_be_compacted_instead_of_failing_with_nothing_to_compact() {
    // One user request followed by many large tool results has no earlier user message to cut at.
    // Each page is about 10 KiB; six of them plus the prompt fit the 32k window without filling it.
    let mut script: Vec<Reply> = (0..6)
        .map(|i| {
            Reply::Call(
                "read",
                json!({"path": format!("big.txt:{}-{}", i * 200 + 1, (i + 1) * 200)}),
            )
        })
        .collect();
    script.push(Reply::Text("all read"));
    // Summarizer input is window-budgeted and may use several chunks. This fixture proves the
    // manual cut's result rather than pinning a particular chunk count or role output reserve.
    script.extend((0..64).map(|_| Reply::Text("SUMMARY: read the whole big file")));
    let server = serve(script);
    let mut e = env(&server.url, "auto");
    // Keep only a small recent tail so this single 32k-window turn is eligible for a manual cut.
    e.config.compaction.keep_recent_tokens = 1000;
    // This fixture exercises the explicit manual boundary, independent of automatic trigger timing.
    e.config.compaction.enabled = false;
    // The scripted endpoint is local, where compaction tries zero-inference Shake first. This fixture
    // exercises the summary path that a single long turn needs when no earlier user message can be cut.
    e.config.compaction.method_order = vec![dial::config::compaction::CompactionMethod::Soft];
    e.config.compaction.mid_turn_enabled = false;
    let body: String = (0..1200)
        .map(|n| format!("line {n:04} {}\n", "x".repeat(36)))
        .collect();
    std::fs::write(e.project.path().join("big.txt"), body).unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn("read the whole file", &mut ui).unwrap();
    let before = a.session().messages().len();
    a.compact(&mut ui)
        .expect("one long turn must be compactable");
    let after = a.session().messages();
    assert_portable_compaction_prefix(&after, "SUMMARY");
    assert!(
        after.len() < before,
        "history shrank: {before} -> {}",
        after.len()
    );
    assert!(
        after.get(2).is_none_or(|m| m["role"] != "tool"),
        "no orphaned tool result at the cut"
    );
    assert_eq!(a.metrics().compactions, 1);
}

#[test]
fn manual_compaction_with_nothing_to_cut_is_a_successful_no_op() {
    let server = serve(vec![Reply::Text("hello back")]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn("hi", &mut ui).unwrap();
    let before = a.session().messages();
    let outcome = a
        .compact_with_options(
            &mut ui,
            dial::config::compaction::CompactionOptions::default(),
        )
        .expect("manual compaction with nothing to cut must succeed");
    assert_eq!(
        outcome.kind,
        dial::agent::compaction::CompactionOutcomeKind::Unchanged
    );
    assert_eq!(a.session().messages(), before, "history is untouched");
    assert_eq!(a.metrics().compactions, 0);
    assert!(
        !a.usage()
            .0
            .by_purpose
            .contains_key(&dial::llm::usage::Purpose::Compaction)
    );
    assert!(
        ui.notices
            .iter()
            .any(|n| n.contains("nothing to compact yet")),
        "user is told why nothing happened: {:?}",
        ui.notices
    );
}

#[test]
fn automatic_compaction_uses_the_selected_role_during_a_live_turn() {
    let main = serve(vec![
        Reply::Text("first"),
        Reply::Say(
            (0..4000)
                .map(|i| format!("{i:04} -- result {i:04}\n"))
                .collect(),
        ),
        Reply::Text("third"),
    ]);
    // The summarizer may split a large transcript into several bounded windows; each gets one reply.
    let side = serve(
        (0..16)
            .map(|_| Reply::Text("summary of earlier project work"))
            .collect(),
    );
    let mut e = env(&main.url, "auto");
    // Turn two's large reply leaves the estimate above the 65% threshold (~21.3k of a pinned 32k window).
    e.config.context_window = 32768;
    e.config.compaction.threshold_percent = Some(65.0);
    e.config.model_roles.insert(
        "small".into(),
        dial::llm::model_config::ModelSelection {
            provider: "summary".into(),
            model: "summary-model".into(),
            base_url: Some(side.url.clone()),
            ..Default::default()
        },
    );
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    a.turn("one?", &mut ui).unwrap();
    a.turn("two?", &mut ui).unwrap();
    assert_eq!(a.turn("three?", &mut ui).unwrap().text, "third");
    assert_eq!(side.requests.lock()[0]["model"], "summary-model");
    let usage = a.usage().0;
    assert_eq!(
        usage.by_purpose[&dial::llm::usage::Purpose::Agent].requests,
        3
    );
    assert_eq!(
        usage.by_purpose[&dial::llm::usage::Purpose::Compaction].requests,
        side.requests.lock().len() as u64
    );
    assert_portable_compaction_prefix(&a.session().messages(), "summary of earlier");
    assert!(
        ui.notices
            .iter()
            .any(|notice| notice.contains("Context compacted") && notice.contains("messages"))
    );
}

#[test]
fn lm_studio_loaded_context_overrides_the_configured_window_and_drives_compaction() {
    // The server's loaded window is smaller than Dial's automatic fallback.
    let server = serve_with(
        vec![
            Reply::Text("first"),
            Reply::Say(
                (0..600)
                    .map(|i| format!("{i:04} -- result {i:04}\n"))
                    .collect(),
            ),
            Reply::Text("third"),
        ],
        None,
        Some(16384),
    );
    let mut e = env(&server.url, "auto");
    e.config.harness.tools = vec!["read".into()];
    e.config.compaction.threshold_percent = Some(35.0);
    // The default 20k keep-recent budget exceeds this 16k window, so nothing would be older than the tail.
    e.config.compaction.keep_recent_tokens = 1000;
    // Handoff folds the transcript into several windows; every window gets the same summary.
    let side = serve_fn(
        Arc::new(|_| Reply::Text("SUMMARY of the first two turns")),
        None,
        None,
    );
    e.config.model_roles.insert(
        "small".into(),
        dial::llm::model_config::ModelSelection {
            provider: "summary".into(),
            model: "summary-model".into(),
            base_url: Some(side.url.clone()),
            ..Default::default()
        },
    );
    assert_eq!(e.config.context_window, 131_072);
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    a.turn("one?", &mut ui).unwrap();
    a.turn("two?", &mut ui).unwrap();
    assert_eq!(
        a.context_window(),
        16384,
        "the loaded size, not the configured one, is the budget"
    );
    let third = a.turn("three?", &mut ui).unwrap().text;
    // A compaction that reduced the request no longer pauses the turn.
    assert!(!third.contains("paused by compaction policy"), "{third}");
    assert_eq!(third, "third");
    assert_portable_compaction_prefix(&a.session().messages(), "SUMMARY");
}

#[test]
fn local_context_auto_follows_loaded_capacity_and_manual_caps_still_apply() {
    use dial::config::types::ContextWindow;
    for (mode, expected) in [
        (ContextWindow::Auto, 65536),
        (ContextWindow::Tokens(8192), 8192),
    ] {
        let server = serve_with(vec![Reply::Text("first")], None, Some(65536));
        let mut e = env(&server.url, "auto");
        e.config.harness.tools = vec!["read".into()];
        e.config.local_context_window = mode;
        // A stale catalog window must not pin Auto to 32768 after probing.
        e.config.context_window = 32768;
        let mut backend = make_backend(&e.config).unwrap();
        let mut a = agent(&e, &mut backend, None);
        a.turn("one?", &mut Recorder::default()).unwrap();
        assert_eq!(a.context_window(), expected);
    }
}

fn assert_portable_compaction_prefix(messages: &[Value], summary: &str) {
    assert_eq!(
        messages[0]["dial_compaction_critical"], true,
        "exact carry leads portable compaction"
    );
    assert!(
        Session::compaction_summary_text(&messages[1]).is_some_and(|text| text.contains(summary)),
        "expected the summary immediately after exact carry: {:?}",
        messages.get(1).map(|message| &message["content"]),
    );
}

fn is_summary_request(request: &Value) -> bool {
    request["messages"][0]["content"]
        .as_str()
        .is_some_and(|content| content.starts_with("Summarize coding-assistant history"))
}

fn summary_requests(server: &Scripted) -> usize {
    server
        .requests
        .lock()
        .iter()
        .filter(|r| is_summary_request(r))
        .count()
}

#[test]
fn compaction_that_frees_too_little_pauses_for_an_explicit_resume() {
    // LM Studio loaded 16384 tokens. Turn two is large (~4k tokens), so the request after it is over the
    // 35% threshold (~5.7k of a 16k window, band ~4.6k). One summary pass over turn one frees little: the fixed prompt (~4.8k) keeps the
    // next request above 80% of the threshold, so the turn pauses instead of continuing unattended.
    let server = serve_with(
        vec![
            Reply::Say(
                (0..40)
                    .map(|i| format!("line {i:02} of the first answer\n"))
                    .collect(),
            ),
            Reply::Say(
                (0..1000)
                    .map(|i| format!("{i:04} -- result {i:04}\n"))
                    .collect(),
            ),
            Reply::Text("third"),
        ],
        None,
        Some(16384),
    );
    let mut e = env(&server.url, "auto");
    e.config.harness.tools = vec!["read".into()];
    e.config.compaction.threshold_percent = Some(35.0);
    e.config.compaction.keep_recent_tokens = 1000;
    let side = serve(vec![Reply::Text("SUMMARY ONE"), Reply::Text("SUMMARY TWO")]);
    e.config.model_roles.insert(
        "small".into(),
        dial::llm::model_config::ModelSelection {
            provider: "summary".into(),
            model: "summary-model".into(),
            base_url: Some(side.url.clone()),
            ..Default::default()
        },
    );
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    a.turn("one?", &mut ui).unwrap();
    a.turn("two?", &mut ui).unwrap();
    let third = a.turn("three?", &mut ui).unwrap().text;
    // A compaction that reduced the request no longer pauses the turn.
    assert!(!third.contains("paused by compaction policy"), "{third}");
    assert_eq!(
        a.metrics().compactions,
        1,
        "one pass; no unattended retry loop"
    );
    // The admitted pass is preserved; the pause must not silently run another summary cycle.
    let head = a
        .session()
        .messages()
        .iter()
        .take(3)
        .map(|m| m.to_string())
        .collect::<Vec<_>>();
    assert!(
        head.iter().any(|m| m.contains("SUMMARY ONE")),
        "{head:?} {:?}",
        ui.notices
    );
    assert_eq!(a.session().control_state()["current_instruction"], "three?");
}

#[test]
fn compaction_that_cannot_help_says_why_instead_of_summarising_again_and_again() {
    // Give the fixture enough immutable context to exceed half the served window independently of
    // the default prompt's wording. No history summary can repair the output-reserve deficit.
    let server = serve_with(
        vec![
            Reply::Text("first"),
            Reply::Text("second"),
            Reply::Text("third"),
        ],
        None,
        Some(8192),
    );
    let mut e = env(&server.url, "auto");
    e.config.harness.tools = vec!["read".into()];
    e.config.harness.max_tokens = 4096;
    e.config
        .harness
        .system_prompt
        .push_str(&"fixed immutable context ".repeat(600));
    let side = serve(vec![Reply::Text("SUMMARY")]);
    e.config.model_roles.insert(
        "small".into(),
        dial::llm::model_config::ModelSelection {
            provider: "summary".into(),
            model: "summary-model".into(),
            base_url: Some(side.url.clone()),
            ..Default::default()
        },
    );
    // The immutable context must exceed the 50% threshold before any summary is attempted.
    e.config.compaction.threshold_percent = Some(50.0);
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    for instruction in ["one?", "two?", "three?"] {
        let error = a
            .turn(instruction, &mut ui)
            .expect_err("immutable context cannot leave the requested response reserve");
        assert!(
            error.to_string().contains("reserved for a useful response"),
            "{error:#}"
        );
    }
    assert!(
        server.requests.lock().is_empty(),
        "must refuse before inference"
    );
    assert_eq!(a.session().control_state()["current_instruction"], "three?");
    assert_eq!(
        summary_requests(&side),
        0,
        "a fixed prompt that cannot fit is refused before any summary"
    );
    let notice = ui
        .notices
        .iter()
        .find(|n| n.contains("could not make enough room"))
        .unwrap_or_else(|| panic!("{:?}", ui.notices));
    assert!(
        notice.contains("immutable system/tool/transient context")
            && notice.contains("history compaction cannot fix this"),
        "{notice}"
    );
}

#[test]
fn working_state_and_read_evidence_survive_compaction_without_mutation_loss() {
    let server = serve(vec![
        Reply::Call(
            "plan",
            json!({"action":"update","op":"state_update","state":{"goal":"preserve exact goal","decisions":["keep public API"],"open_work":["finish regression tests"]}}),
        ),
        Reply::Call("read", json!({"path":"evidence.txt"})),
        Reply::Call(
            "write",
            json!({"path":"evidence.txt","content":"new evidence\n"}),
        ),
        Reply::Call("read", json!({"path":"evidence.txt"})),
        // Distinct details survive repetition detection and provide enough removable history
        // to offset exact state/evidence carry even with long runner-dependent paths.
        Reply::Say(format!(
            "first done {}",
            (0..400)
                .map(|i| format!("Historical observation {i}: value {}. ", i * 17))
                .collect::<String>()
        )),
        Reply::Text("second done"),
        Reply::Text("third done"),
        Reply::Text("compact summary"),
        Reply::Text("continued"),
    ]);
    let mut e = env(&server.url, "ask");
    // The default 20k keep-recent budget covers this whole short history; keep only the newest group.
    e.config.compaction.keep_recent_tokens = 100;
    std::fs::write(e.project.path().join("evidence.txt"), "old evidence\n").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder::default();
    a.turn("first goal", &mut ui).unwrap();
    let before = server.requests.lock()[4]["messages"].to_string();
    assert!(before.contains("old evidence") && !before.contains("Superseded observation"));
    assert!(before.contains("new evidence"));
    assert!(a.session().messages().iter().any(|m| {
        m["content"]
            .as_str()
            .is_some_and(|s| s.contains("old evidence"))
    }));
    assert!(
        a.session().messages().iter().any(|m| {
            m["content"]
                .as_str()
                .is_some_and(|s| s.contains("Historical observation 399:"))
        }),
        "the compressible history must survive response repetition detection"
    );
    a.turn("second goal", &mut ui).unwrap();
    a.turn("third goal", &mut ui).unwrap();
    a.compact(&mut ui).unwrap();
    a.turn("continue", &mut ui).unwrap();
    let last = server.requests.lock().last().unwrap()["messages"].to_string();
    assert!(last.contains("preserve exact goal") && last.contains("finish regression tests"));
    assert_eq!(a.metrics().compactions, 1);
}

#[test]
fn a_big_tool_result_triggers_compaction_before_the_request_it_would_overflow() {
    // Pin the offer so unrelated action families cannot change this fixture's budget.
    // The large answer fits on its own; the next prompt crosses the threshold only
    // because the answer is still in context. After compaction the prompt fits again.
    let chat = Mutex::new(std::collections::VecDeque::from([
        Reply::Text("one-answer"),
        Reply::Say(
            (0..2000)
                .map(|i| format!("{i:04} -- result {i:04}\n"))
                .collect(),
        ),
        Reply::Text("three-answer"),
        Reply::Text("third"),
    ]));
    // The summarizer folds a large transcript into several windows; every window gets the same summary.
    let server = serve_fn(
        Arc::new(move |request: &Value| {
            if is_summary_request(request) {
                return Reply::Text("SUMMARY");
            }
            chat.lock()
                .pop_front()
                .unwrap_or(Reply::Text("(script exhausted)"))
        }),
        None,
        Some(32768),
    );
    let mut e = env(&server.url, "auto");
    e.config.harness.tools = vec!["read".into()];
    e.config.compaction.threshold_percent = Some(55.0);
    e.config.compaction.keep_recent_tokens = 1000;
    e.config.compaction.reserve_tokens = Some(4096);
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    a.turn("one?", &mut ui).unwrap();
    a.turn("two?", &mut ui).unwrap();
    assert_eq!(a.turn("three?", &mut ui).unwrap().text, "three-answer");
    assert_eq!(
        summary_requests(&server),
        0,
        "the large answer alone must fit"
    );
    let report = a.turn(&"c".repeat(22_000), &mut ui).unwrap();
    assert_eq!(report.text, "third", "{:?}", ui.notices);
    assert!(
        summary_requests(&server) >= 1,
        "compacted first, from the estimate, not from a stale report"
    );
    assert_eq!(a.metrics().compactions, 1);
    let messages = a.session().messages();
    assert_portable_compaction_prefix(&messages, "SUMMARY");
}
