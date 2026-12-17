//! Output reserves and tool offers under different context limits.
use super::*;

#[test]
fn servers_without_a_native_context_api_keep_the_configured_window() {
    let server = serve(vec![Reply::Text("hi")]);
    let e = env(&server.url, "auto");
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    a.turn("hello", &mut Recorder::default()).unwrap();
    assert_eq!(a.context_window(), 131_072);
    // A 404 on the metadata probe must not have been mistaken for a chat reply.
    assert_eq!(server.requests.lock().len(), 1);
}

#[test]
fn automatic_output_ceiling_fits_the_request_window() {
    let mut script = vec![
        Reply::Say((0..1500).map(|i| format!("detail{i} ")).collect()),
        Reply::Text("done"),
        Reply::Text("third answer"),
    ];
    script.extend((0..64).map(|_| Reply::Text("SUMMARY: retained the original goal")));
    let server = serve(script);
    let mut e = env(&server.url, "auto");
    e.config.harness.max_tokens = 0;
    e.config.context_window = 32768;
    e.config.compaction.keep_recent_tokens = 100;
    e.config.compaction.enabled = false;
    e.config.compaction.mid_turn_enabled = false;
    let backend =
        make_backend(&e.config)
            .unwrap()
            .with_metadata(dial::llm::catalog::ModelMetadata {
                max_output_tokens: Some(128000),
                ..Default::default()
            });
    assert_eq!(backend.output_budget(0), 128000);
    let session = Session::create(
        &e.layout,
        SessionMeta {
            model: "scripted".into(),
        },
    )
    .unwrap();
    let mut a = Agent::interactive(
        &e.config,
        backend,
        e.layout.clone(),
        session,
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    a.turn("hello", &mut Recorder::default()).unwrap();
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    // A local host with an unset operator limit chooses its own output allowance; Dial's
    // automatic ceiling stays an internal planning budget and is not sent on the wire.
    assert!(
        request.get("max_completion_tokens").is_none() && request.get("max_tokens").is_none(),
        "{request}"
    );
    assert_eq!(
        e.config.harness.max_tokens, 0,
        "operator configuration remains unchanged"
    );
    drop(requests);
    a.turn("second", &mut Recorder::default()).unwrap();
    a.turn("third", &mut Recorder::default()).unwrap();
    a.compact(&mut Recorder::default())
        .expect("automatic output also leaves room for explicit compaction");
    assert!(a.session().messages().iter().any(|message| {
        message["content"]
            .as_str()
            .is_some_and(|text| text.contains("SUMMARY"))
    }));
}

#[test]
fn small_window_completes_first_turn_with_on_demand_tools() {
    let server = serve(vec![Reply::Text("done")]);
    let mut e = env(&server.url, "auto");
    e.config.assistance.compact_tools = true;
    e.config.context_window = 8192;
    // Unlike the delegation fixture helper, a fresh session has no explicitly pinned task schema.
    let session = Session::create(
        &e.layout,
        SessionMeta {
            model: "scripted".into(),
        },
    )
    .unwrap();
    let mut a = Agent::interactive(
        &e.config,
        make_backend(&e.config).unwrap(),
        e.layout.clone(),
        session,
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let mut ui = Recorder::default();
    let report = a.turn("hello", &mut ui).unwrap();
    assert_eq!(report.text, "done");
    // A fresh on-demand catalog leaves response headroom without removing required primitives.
    let names = tool_names(&server.requests.lock()[0]);
    for tool in ["read", "edit", "plan", "tools"] {
        assert!(names.iter().any(|n| n == tool), "{tool} missing: {names:?}");
    }
}

#[test]
fn small_window_refuses_to_spend_response_reserve_or_drop_a_pinned_tool() {
    let server = serve(vec![Reply::Text("must not be requested")]);
    let mut e = env(&server.url, "auto");
    e.config.assistance.compact_tools = true;
    e.config.context_window = 8192;
    e.config
        .harness
        .system_prompt
        .push_str(&"immutable project requirement ".repeat(600));
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None); // Explicitly pins task for delegation.
    let error = a
        .turn("hello", &mut Recorder::default())
        .expect_err("response reserve must be preserved");
    assert!(
        error.to_string().contains("reserved for a useful response"),
        "{error:#}"
    );
    assert!(server.requests.lock().is_empty());
    assert_eq!(
        a.session().control_state()["enabled_tools"],
        json!(["task"])
    );
    assert_eq!(a.session().control_state()["current_instruction"], "hello");
}

#[test]
fn window_too_small_for_the_full_set_offers_a_lean_tool_set() {
    let server = serve(vec![Reply::Text("baseline"), Reply::Text("done")]);
    let mut e = env(&server.url, "auto");
    e.config.assistance.compact_tools = true;
    // `agent_with` seeds enabled_tools=["task"] whenever the harness selects task (delegation
    // tests). A fresh session starts with nothing on demand, which is the lean set under test.
    e.config
        .harness
        .tools
        .retain(|tool| tool.as_str() != "task");
    // Removing task pins this harness. Explicitly include the optional tool whose
    // removal under context pressure is being exercised.
    e.config.harness.tools.push("find".into());
    // Sandbox instructions and path lengths differ by platform. Measure the full request
    // instead of assuming that a fixed window overflows on every supported host.
    let full_tokens = {
        let mut backend = make_backend(&e.config).unwrap();
        let mut a = agent(&e, &mut backend, None);
        assert_eq!(
            a.turn("hello", &mut Recorder::default()).unwrap().text,
            "baseline"
        );
        let requests = server.requests.lock();
        let request = &requests[0];
        assert!(offers_action(request, "search", "ranked"));
        // Budgeting uses the controller's estimate, not the final provider JSON after
        // grouping and protocol framing.
        a.last_request_breakdown().unwrap().total_tokens()
    };
    // The usable prompt budget is the window minus the response reserve. Choose the smallest
    // window whose budget is 256 tokens short of the full request, so the full set overflows
    // while the lean set (a fraction of the full schemas) still fits on every host.
    let target = full_tokens.checked_sub(256).unwrap();
    let mut window = u32::try_from(target).unwrap();
    while u64::from(window - e.config.compaction.reserve(window)) < target {
        window += 1;
    }
    e.config.context_window = window;
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    let report = a.turn("hello", &mut ui).unwrap();
    assert_eq!(report.text, "done");
    assert!(
        ui.notices
            .iter()
            .any(|notice| notice.contains("needs response headroom")),
        "{:?}",
        ui.notices
    );
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 2);
    assert!(!offers_action(&requests[1], "search", "ranked"));
    assert!(offers_action(&requests[1], "search", "paths"));
    assert!(offers_action(&requests[1], "search", "text"));
    let names = tool_names(&requests[1]);
    for tool in ["read", "write", "edit", "shell", "plan", "tools"] {
        assert!(names.iter().any(|n| n == tool), "{tool} missing: {names:?}");
    }
    for tool in ["agent", "skill"] {
        assert!(
            !names.iter().any(|n| n == tool),
            "{tool} offered: {names:?}"
        );
    }
}

#[test]
fn too_small_window_for_even_the_lean_set_fails_actionably() {
    let server = serve(vec![Reply::Text("unreached")]);
    let mut e = env(&server.url, "auto");
    e.config.assistance.compact_tools = true;
    e.config.context_window = 1024;
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    let error = match a.turn("hello", &mut ui) {
        Err(error) => format!("{error:#}"),
        Ok(report) => panic!("expected an overflow error, got {:?}", report.text),
    };
    assert!(
        error.contains("1024-token context window")
            && error.contains("even with the lean tool set")
            && error.contains("larger-window model"),
        "{error}"
    );
    assert!(server.requests.lock().is_empty(), "nothing may be sent");
}

#[test]
fn roomy_window_keeps_the_full_tool_set_without_notice() {
    let server = serve(vec![Reply::Text("done")]);
    let mut e = env(&server.url, "auto");
    e.config.assistance.compact_tools = true;
    e.config.context_window = 32768;
    let mut backend = make_backend(&e.config).unwrap();
    let mut a = agent(&e, &mut backend, None);
    let mut ui = Recorder::default();
    a.turn("hello", &mut ui).unwrap();
    assert!(
        !ui.notices.iter().any(|n| n.contains("lean tool set")),
        "{:?}",
        ui.notices
    );
    let names = tool_names(&server.requests.lock()[0]);
    for tool in ["agent", "read", "tools"] {
        assert!(names.iter().any(|n| n == tool), "{tool} missing: {names:?}");
    }
}
