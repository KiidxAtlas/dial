use super::*;
use serde_json::{Value, json};

fn call(id: usize, name: &str) -> ToolCall {
    ToolCall {
        id: format!("read-{id}"),
        name: name.into(),
        arguments: json!({"path":format!("source-{id}.rs")}),
        malformed_arguments: false,
    }
}

#[test]
fn research_search_limits_apply_to_direct_attempts_and_not_local_work() {
    assert!(SearchBudget::requested("ordinary chat").is_none());
    for (mode, count) in [
        ("Quick", 1),
        ("Deep Research", 4),
        ("Research & Build", 3),
        ("Follow", 1),
    ] {
        let mut budget = SearchBudget::requested(&format!("[Dial Research: {mode}] task")).unwrap();
        let mut search = call(1, "web_search");
        if count == 1 {
            for args in [
                json!({"intent":"research"}),
                json!({"per_domain":true}),
                json!({"fetch_top":1}),
            ] {
                search.arguments = args;
                assert!(budget.refuse(&search).is_some());
            }
            assert!(budget.refuse(&call(2, "web_fetch")).is_some());
        }
        search.arguments = json!({"query":"docs"});
        for _ in 0..count {
            assert!(budget.refuse(&search).is_none());
        }
        assert!(budget.refuse(&search).is_some());
        assert!(budget.refuse(&call(3, "read")).is_none());
    }
}

fn observations(research: &mut Research, rounds: u32, batch: usize) {
    let start = research.rounds;
    for round in start..start + rounds {
        for index in 0..batch {
            research.observe(
                &call(round as usize * batch + index, "read"),
                &ToolOutput::ok(format!("new evidence {round}/{index}")),
                false,
            );
        }
        research.round();
    }
}
#[test]
fn slow_observation_cue_is_advisory_on_both_routes_and_resets_on_progress() {
    for capped in [false, true] {
        let mut research = Research::default();
        let read = call(0, "read");
        let evidence = ToolOutput::ok("evidence".into());
        // Time on a failed or bookkeeping-only round is not observation time.
        research.note_reply(&[], Duration::from_secs(600));
        research.observe(&read, &ToolOutput::err("missing file"), false);
        research.round();

        for seconds in [30, 29] {
            research.note_reply(&[], Duration::from_secs(seconds));
            research.observe(&read, &evidence, false);
            research.round();
            assert!(research.cue(capped).is_none());
        }
        research.note_reply(&[], Duration::from_secs(1));
        research.observe(&read, &evidence, false);
        research.round();
        let cue = research.cue(capped).expect("slow observation advisory");
        research.note_reply(&[cue], Duration::from_secs(90));
        research.observe(&read, &evidence, false);
        research.round();
        assert!(research.cue(capped).is_none());

        research.note_reply(&[], Duration::from_secs(300));
        research.observe(&call(1, "edit"), &evidence, true);
        research.observe(&read, &evidence, false);
        research.round();
        observations(&mut research, 2, 1);
        assert!(research.cue(capped).is_none());
    }
}

#[test]
fn one_slow_round_and_superseded_reply_timing_do_not_trigger_the_cue() {
    let mut research = Research::default();
    research.note_reply(&[], Duration::from_secs(120));
    observations(&mut research, 1, 1);
    assert!(research.cue(false).is_none());

    let mut research = Research::default();
    research.note_reply(&[], Duration::from_secs(120));
    research.note_reply(&[], Duration::from_secs(1));
    observations(&mut research, 2, 1);
    assert!(research.cue(false).is_none());
}

#[test]
fn bookkeeping_failures_and_no_op_edits_do_not_reset_observations() {
    let mut research = Research::default();
    observations(&mut research, LEAN_CUE_ROUNDS, 1);
    for name in ["todo", "working_state", "edit", "tool_load", "bg"] {
        research.observe(&call(100, name), &ToolOutput::ok("ok".into()), false);
        research.observe(&call(100, "read"), &ToolOutput::err("missing file"), false);
        research.round();
    }
    assert_eq!(research.rounds, LEAN_CUE_ROUNDS);
    // A real milestone resets the window; other reads in the same batch do not count a round.
    research.observe(
        &call(101, "edit"),
        &ToolOutput::ok("committed".into()),
        true,
    );
    research.observe(
        &call(102, "read"),
        &ToolOutput::ok("verification input".into()),
        false,
    );
    research.round();
    assert_eq!(research.rounds, 0);
    observations(&mut research, LEAN_CUE_ROUNDS - 1, 1);
    assert!(research.cue(true).is_none());
}

fn lookup(id: usize, name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: format!("lookup-{id}"),
        name: name.into(),
        arguments,
        malformed_arguments: false,
    }
}

#[test]
fn web_synthesis_follows_success_once_without_consuming_observation_pacing() {
    let mut research = Research::default();
    for intent in ["research", "debug", "recent", "similar"] {
        let search = lookup(1, "web_search", json!({"intent": intent}));
        research.observe(&search, &ToolOutput::err("offline"), false);
        assert!(research.web_cue(|| true).is_none());
        research.observe(&search, &ToolOutput::ok("evidence".into()), false);
        let cue = research.web_cue(|| false).unwrap();
        assert_ne!(cue, research.web_cue(|| true).unwrap());
        research.confirm_cue(&[]);
        assert!(research.web_cue(|| false).is_some());
        research.confirm_cue(&[cue]);
        research.observe(&search, &ToolOutput::ok("more evidence".into()), false);
        assert!(research.web_cue(|| true).is_none());
        observations(&mut research, LEAN_CUE_ROUNDS, 1);
        assert!(research.cue(true).is_some());
        research.observe(&call(2, "edit"), &ToolOutput::ok("applied".into()), true);
        research.round();
    }
}

#[test]
fn web_depth_uses_structured_excerpts_without_repeating_untrusted_data() {
    let search = lookup(1, "web_search", json!({"intent":"research"}));
    for (other, snippet, narrow) in [
        ("https://www.first.example/b", "excerpt", true),
        ("https://second.example", "  ", true),
        ("file:///tmp/input", "excerpt", true),
        ("https://second.example", "excerpt", false),
    ] {
        let mut research = Research::default();
        let receipt = ToolOutput::structured(json!({"results":[
            {"url":"https://first.example/a", "snippet":"untrusted-marker"},
            {"url":other, "snippet":snippet}
        ]}));
        research.observe(&search, &receipt, false);
        let cue = research.web_cue(|| true).unwrap();
        assert_eq!(
            cue != research.web_cue(|| false).unwrap(),
            narrow,
            "{other}"
        );
        assert!(!cue.to_string().contains("untrusted-marker"));
    }
}

#[test]
fn project_guidance_survives_batched_searches_without_echoing_packages() {
    let mut research = Research::default();
    let output = ToolOutput::structured(json!({"results":[]}));
    let quick = lookup(1, "web_search", json!({"intent":"quick"}));
    research.observe(&quick, &output, false);
    assert!(research.web_cue(|| true).is_none());
    let docs = lookup(2, "web_search", json!({"intent":"docs"}));
    research.observe(&docs, &output, false);
    let generic = research.web_cue(|| false).unwrap();
    let project = lookup(3, "web_search", json!({"package":"project-marker"}));
    research.observe(&project, &output, false);
    research.observe(&docs, &output, false);
    let scoped = research.web_cue(|| false).unwrap();
    assert_ne!(generic, scoped);
    assert!(!scoped.to_string().contains("project-marker"));
}

#[test]
fn web_mode_advisories_count_actual_searches_across_edits_and_finish_once() {
    for (name, limit) in [
        ("Quick", 1),
        ("Auto", 2),
        ("Follow", 1),
        ("Research & Build", 3),
        ("Deep Research", 4),
    ] {
        let mut research = Research::default();
        research.set_web_mode(WebMode::requested(&format!(
            "[Dial Research: {name}]\nInvestigate"
        )));
        for i in 1..=limit {
            let receipt = ToolOutput::structured(json!({"results":[
                {"url":format!("https://source.example/{i}"), "snippet":"passage"}
            ]}));
            research.observe(&lookup(i, "web_search", json!({})), &receipt, false);
            assert_eq!(research.web == WebPhase::Stop, i == limit, "{name} {i}");
            let cue = research.web_cue(|| true).unwrap();
            research.confirm_cue(&[]);
            assert_eq!(research.web_cue(|| true), Some(cue.clone()));
            research.confirm_cue(&[cue]);
            research.observe(&call(0, "edit"), &ToolOutput::ok("edited".into()), true);
            assert!(research.web_cue(|| true).is_none());
        }
        research.observe(&call(0, "web_search"), &ToolOutput::err("offline"), false);
        assert!(research.web_cue(|| true).is_none());
    }
}

#[test]
fn single_lookup_overrides_parallel_mode_in_the_directive_not_the_topic() {
    let limit = "At most one web_search call, intent=quick, no fetch_top.";
    for label in ["Research & Build", "Deep Research"] {
        let prefix = format!("[Dial Research: {label}]");
        assert!(WebMode::requested(&format!("{prefix} {limit}")) == Some(WebMode::Quick));
        assert_ne!(
            WebMode::requested(&format!("{prefix}\n{limit}"))
                .unwrap()
                .limit(),
            1
        );
    }
}

#[test]
fn web_research_compares_parallel_coverage_and_stops_on_repeated_pages_or_failure() {
    let search = lookup(1, "web_search", json!({"intent":"research"}));
    for failed in [false, true] {
        let mut research = Research::default();
        research.set_web_mode(Some(WebMode::Deep));
        let reply = |host: &str, branch: &str| {
            ToolOutput::structured(json!({"results":[
                {"url":format!("https://{host}.example/#section"), "snippet":"private-marker", "origin":{"branch":branch, "cached":true}}
            ]}))
        };
        research.observe(&search, &reply("one", "primary"), false);
        research.observe(
            &search,
            &ToolOutput::structured(json!({"results":[
                {"url":"https://two.example/", "snippet":"lead", "origin":{"branch":"primary"}},
                {"url":"https://three.example/", "snippet":"lead", "origin":{"branch":"primary"}}
            ]})),
            false,
        );
        assert_ne!(research.web_cue(|| true), research.web_cue(|| false));
        let mut varied = Research::default();
        varied.set_web_mode(Some(WebMode::Deep));
        varied.observe(&search, &reply("one", "primary"), false);
        varied.observe(&search, &reply("two", "counterevidence"), false);
        assert_eq!(varied.web_cue(|| true), varied.web_cue(|| false));
        let last = if failed {
            ToolOutput::err("private-marker")
        } else {
            ToolOutput::structured(
                json!({"results":[{"url":"https://one.example/#other", "snippet":"passage"}]}),
            )
        };
        research.observe(&search, &last, false);
        assert!(research.web == WebPhase::Stop);
        let cue = research.web_cue(|| true).unwrap();
        assert!(!cue.to_string().contains("private-marker"));
    }
}

#[test]
fn lean_routes_get_one_early_advisory_cue_without_stopping() {
    let mut research = Research::default();
    observations(&mut research, LEAN_CUE_ROUNDS - 1, 25);
    assert!(research.cue(true).is_none());
    observations(&mut research, 1, 25);
    let cue = research.cue(true).expect("early advisory cue");
    research.confirm_cue(&[]);
    assert!(
        research.cue(true).is_some(),
        "an unsent cue must remain due"
    );
    research.confirm_cue(&[cue]);
    assert!(research.cue(true).is_none());
    observations(&mut research, 10, 25);
    assert!(research.cue(true).is_none());
}

#[test]
fn successful_lookup_rounds_count_toward_the_cue() {
    let lookups = [
        ("skill", json!({"name":"rust-best-practices"})),
        (
            "memory",
            json!({"action":"recall","query":"research checkpoint"}),
        ),
        ("tool_search", json!({"query":"web"})),
        (
            "codebase_memory",
            json!({"action":"recall","query":"research workflow"}),
        ),
        ("codebase_memory", json!({"action":"architecture"})),
        ("peers", json!({"action":"list"})),
    ];
    let mut research = Research::default();
    for (index, (name, arguments)) in lookups.into_iter().enumerate() {
        research.observe(
            &lookup(index, name, arguments),
            &ToolOutput::ok(format!("lookup evidence {index}")),
            false,
        );
        research.round();
        assert_eq!(research.rounds, index as u32 + 1);
    }
    // Lookups fill the window exactly like reads.
    observations(&mut research, LEAN_CUE_ROUNDS - 6, 1);
    assert!(research.cue(true).is_some());
}

#[test]
fn each_counted_lookup_variant_advances_one_round() {
    let variants = [
        ("skill", json!({"name":"test-runner"})),
        ("memory", json!({"action":"recall","query":"loop guard"})),
        ("tool_search", json!({"query":"github"})),
        ("codebase_memory", json!({"action":"recall"})),
        ("codebase_memory", json!({"action":"architecture"})),
        ("codebase_memory", json!({"action":"impact"})),
        ("codebase_memory", json!({"action":"unused"})),
        ("codebase_memory", json!({"action":"refresh"})),
        ("peers", json!({})),
        ("peers", json!({"action":"list"})),
    ];
    for (name, arguments) in variants {
        let mut research = Research::default();
        research.observe(
            &lookup(0, name, arguments.clone()),
            &ToolOutput::ok("lookup evidence".into()),
            false,
        );
        research.round();
        assert_eq!(research.rounds, 1, "{name} {arguments}");
    }
}

#[test]
fn lookup_mutations_and_bookkeeping_neither_advance_nor_reset_the_window() {
    let mut research = Research::default();
    observations(&mut research, 2, 1);
    let mutations = [
        ("codebase_memory", json!({"action":"remember"})),
        ("codebase_memory", json!({"action":"forget"})),
        ("codebase_memory", json!({"action":"invalidate"})),
        ("codebase_memory", json!({})),
        ("peers", json!({"action":"claim"})),
        ("peers", json!({"action":"send"})),
        ("peers", json!({"action":"clear"})),
    ];
    for (index, (name, arguments)) in mutations.into_iter().enumerate() {
        research.observe(
            &lookup(index, name, arguments),
            &ToolOutput::ok("ok".into()),
            false,
        );
        research.round();
    }
    assert_eq!(research.rounds, 2);
    observations(&mut research, 1, 1);
    assert_eq!(research.rounds, 3);
}

#[test]
fn failed_lookup_rounds_never_trigger_the_cue() {
    let mut research = Research::default();
    for index in 0..LEAN_CUE_ROUNDS as usize {
        research.observe(
            &lookup(index, "skill", json!({"name":"missing"})),
            &ToolOutput::err("unknown skill"),
            false,
        );
        research.observe(
            &lookup(index, "codebase_memory", json!({"action":"recall"})),
            &ToolOutput::err("memory unavailable"),
            false,
        );
        research.round();
    }
    assert_eq!(research.rounds, 0);
    assert!(research.cue(true).is_none());
}

#[test]
fn advisory_routes_get_one_late_cue_without_retriggering() {
    let mut research = Research::default();
    observations(&mut research, ADVISORY_ROUNDS - 1, 1);
    assert!(research.cue(false).is_none());
    observations(&mut research, 1, 1);
    let cue = research.cue(false).expect("late advisory cue");
    research.confirm_cue(&[cue]);
    observations(&mut research, ADVISORY_ROUNDS, 1);
    assert!(research.cue(false).is_none());
}

#[test]
fn failed_build_checks_can_pivot_after_research_but_not_beyond_the_search_limit() {
    let mut research = Research::default();
    research.set_web_mode(Some(WebMode::Build));
    for i in 1..=3 {
        research.observe(
            &call(i, "web_search"),
            &ToolOutput::structured(json!({"results":[
                {"url":format!("https://example.org/{i}"), "snippet":"passage"}
            ]})),
            false,
        );
        research.confirm_cue(&[research.web_cue(|| true).unwrap()]);
        research.failed_check();
        research.observe(&call(i, "edit"), &ToolOutput::ok("changed".into()), true);
        research.failed_check();
        assert!(research.web_cue(|| true).is_none());
        research.failed_check();
        assert!(research.web_cue(|| false).is_none());
        assert_eq!(research.web_cue(|| true).is_some(), i < 3);
    }
}
