use super::*;
use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;

#[test]
fn omni_retrieval_is_opt_in_nonhermetic_and_typed() {
    let service = llm::fake::serve(
        ["focused", "none", "unlisted prose"]
            .map(|choice| llm::fake::json(200, &json!({"answers":{"choice":{"choice":choice}}})))
            .into(),
    );
    let overlay = format!(
        "decision_advice=false\n[model_roles.decision]\nprovider='omni'\nmodel='d1-omni-2b'\nbase_url='{}'",
        service.url
    );
    with_default_agent(&overlay, |agent| {
        #[derive(Default)]
        struct Transcript(Vec<String>);
        impl Ui for Transcript {
            fn notice(&mut self, text: &str) {
                self.0.push(text.into());
            }
        }
        let mut ui = Transcript::default();
        let mut advice = |agent: &Agent<'_>| {
            let mut message = json!({});
            let before = ui.0.len();
            let hint = agent.retrieval_advice("Fix parser.rs", &mut message, &mut ui);
            assert_eq!(
                message["dial_omni"].as_str(),
                ui.0.get(before).and_then(|s| s.strip_prefix("Omni · "))
            );
            hint
        };
        agent.hermetic = true;
        assert!(advice(agent).is_none());
        agent.hermetic = false;
        agent.interrupt.store(true, Ordering::SeqCst);
        assert!(advice(agent).is_none());
        agent.interrupt.store(false, Ordering::SeqCst);
        // Only the first scripted answer produces a hint. Neither skip above may consume it.
        // Fake::requests joins the server, so inspect requests only after all three calls.
        assert!(advice(agent).is_some());
        assert!(advice(agent).is_none());
        assert!(advice(agent).is_none());
        assert_eq!(
            ui.0,
            [
                "Omni · Online · Retrieval: focused search",
                "Omni · Online · Retrieval: no extra context suggested",
                "Omni · Retrieval: unavailable · check the configured server with `dial omni check`"
            ]
        );
    });
    assert_eq!(service.requests().len(), 3);
}

#[test]
#[ignore = "requires installed Omni weights, llama-server and free loopback port 8080"]
fn omni_cold_turn_starts_reuses_and_releases_server() {
    use std::net::TcpListener;
    let addr = "127.0.0.1:8080";
    drop(TcpListener::bind(addr).unwrap());
    with_default_agent(
        "decision_advice=false\n[model_roles.decision]\nprovider='omni'\nmodel='d1-omni-2b'",
        |agent| {
            agent.hermetic = false;
            let home = crate::config::paths::user_dir().unwrap();
            let src = crate::config::paths::models_dir(&home).join("d1-omni-2b");
            let dst = crate::config::paths::models_dir(&agent.config.user_dir).join("d1-omni-2b");
            if src.is_dir() && src != dst {
                std::fs::create_dir_all(&dst).unwrap();
                for name in ["d1-Omni-2B-Q8_0.gguf", "mmproj-d1-Omni-2B-Q8_0.gguf"] {
                    std::fs::hard_link(src.join(name), dst.join(name)).unwrap();
                }
            }
            struct Transcript(Vec<String>);
            impl Ui for Transcript {
                fn diagnostic(&mut self, message: &str) {
                    eprintln!("{message}");
                }
                fn notice(&mut self, text: &str) {
                    self.0.push(text.into());
                }
            }
            let mut ui = Transcript(vec![]);
            for _ in 0..2 {
                let mut message = json!({});
                agent.retrieval_advice(
                    "Read src/config.rs and tell me the default timeout.",
                    &mut message,
                    &mut ui,
                );
                assert_eq!(message["dial_omni"], "Online · Retrieval: focused search");
                assert_eq!(
                    ui.0.last().unwrap(),
                    "Omni · Online · Retrieval: focused search"
                );
            }
        },
    );
    assert!(std::net::TcpStream::connect(addr).is_err());
}

#[test]
fn decision_advice_skips_unassigned_and_nonexact_inputs() {
    for overlay in [
        "",
        "decision_advice=false\n[model_roles.decision]\nprovider='lm-studio'\nmodel='judge'",
    ] {
        with_default_agent(overlay, |agent| {
            assert!(
                agent
                    .bounded_advice("test", |_, _| panic!("unexpected inference"))
                    .is_none()
            );
        });
    }
    with_default_agent(
        "decision_advice=true\n[model_roles.decision]\nprovider='lm-studio'\nmodel='judge'",
        |agent| {
            for input in [" ", &"é".repeat(4000)] {
                assert!(
                    agent
                        .bounded_advice(input, |_, _| panic!("unexpected inference"))
                        .is_none()
                );
            }
        },
    );
}

#[test]
fn decision_advice_chat_reuses_exact_strategy_without_omni_activity() {
    let reply = json!({"choices":[{"message":{"role":"assistant","content":"{\"choice\":\"parallel\"}"},"finish_reason":"stop"}]});
    let service = llm::fake::serve(vec![llm::fake::json(200, &reply)]);
    let overlay = format!(
        "[model_roles.decision]\nprovider='lm-studio'\nmodel='judge'\nbase_url='{}/v1'",
        service.url
    );
    with_default_agent(&overlay, |agent| {
        for _ in 0..2 {
            let mut message = json!({});
            let hint = agent
                .retrieval_advice("Two independent fixes", &mut message, &mut NullUi)
                .unwrap();
            assert!(hint.contains("independent") && hint.contains("verify"));
            assert!(message.get("dial_omni").is_none());
        }
    });
    assert_eq!(service.requests().len(), 1);
}

// A transparent, test-only comparator, not a second production router.
fn keyword_strategy(task: &str) -> &'static str {
    let text = task.to_ascii_lowercase();
    for (label, cues) in [
        ("history", ["regress", "commit", "previously"]),
        ("visual", ["render", "screen", "layout"]),
        ("parallel", ["independent", "unrelated", "separate tasks"]),
        ("cross_module", ["schema", "protocol", "across"]),
        ("focused", ["fix", ".rs", "test"]),
    ] {
        if cues.iter().any(|cue| text.contains(cue)) {
            return label;
        }
    }
    "none"
}

#[test]
#[ignore = "benchmark: requires a running local Omni on port 8080"]
fn decision_strategy_benchmark() {
    let original = [
        (
            "Fix the off-by-one in parser.rs:parse_count and its unit test.",
            "focused",
        ),
        (
            "Rename a shared RPC field in the schema, Rust handler and desktop client together.",
            "cross_module",
        ),
        (
            "Find which prior change regressed the timeout; compare against the last known good commit.",
            "history",
        ),
        (
            "Two unrelated tasks with separate checks: fix a CLI typo and independently update the website footer.",
            "parallel",
        ),
        (
            "Inspect the rendered modal on narrow screens and fix clipped button text.",
            "visual",
        ),
        ("What is two plus two?", "none"),
        (
            "Fix two branches of parse_count in the same file, not in parallel.",
            "focused",
        ),
        (
            "Stop decode_header from accepting a truncated prefix.",
            "focused",
        ),
        (
            "Change the protocol timestamp units in both the sender and receiver.",
            "cross_module",
        ),
        (
            "Add an optional field to the API response and update its mobile decoder.",
            "cross_module",
        ),
        (
            "Which commit first made the build require Python?",
            "history",
        ),
        (
            "Bisect the slowdown between the last two releases.",
            "history",
        ),
        (
            "Run independent audits of the CLI help and the mobile icon assets.",
            "parallel",
        ),
        (
            "Two disjoint jobs with their own checks: rename a CSS class and correct a typo in a shell script.",
            "parallel",
        ),
        (
            "Verify the checkout layout on a phone in landscape.",
            "visual",
        ),
        (
            "Tab through the dialog and check whether the focus ring is visible.",
            "visual",
        ),
        (
            "What does a Git commit mean? No repository lookup needed.",
            "none",
        ),
        ("Convert five minutes to seconds.", "none"),
    ];
    // Held out while revising the rubric: trace changes without Git keywords,
    // and reject misleading terminology when no historical lookup is needed.
    let history_holdout = [
        (
            "Pinpoint when the CLI stopped honoring NO_COLOR.",
            "history",
        ),
        (
            "Which release dropped support for 32-bit Linux in this repo?",
            "history",
        ),
        (
            "Recover the rationale behind our switch from polling to notifications.",
            "history",
        ),
        (
            "The nightly installer used to work. Narrow down the change that broke it.",
            "history",
        ),
        (
            "Explain git bisect in one sentence without inspecting a project.",
            "none",
        ),
        (
            "Fix commit_message.rs so it accepts emoji in the subject.",
            "focused",
        ),
        (
            "Verify the history panel still fits on a narrow screen.",
            "visual",
        ),
        ("Define regression testing in plain English.", "none"),
    ];
    for (suite, cases) in [
        ("original", original.as_slice()),
        ("history holdout", history_holdout.as_slice()),
    ] {
        let total = cases.len();
        let focused = cases.iter().filter(|(_, gold)| *gold == "focused").count();
        let rules = cases
            .iter()
            .filter(|(task, gold)| keyword_strategy(task) == *gold)
            .count();
        with_default_agent(
            "decision_advice=true\nworker_timeout_secs=2\n[model_roles.decision]\nprovider='omni'\nmodel='d1-omni-2b'\nbase_url='http://127.0.0.1:8080'",
            |agent| {
                for pass in ["cold cache", "repeat"] {
                    let mut correct = 0;
                    let mut available = 0;
                    let start = Instant::now();
                    for (index, &(task, expected)) in cases.iter().enumerate() {
                        let result = agent.decision_advice(&strategy_question(task));
                        available += usize::from(result.is_some());
                        correct += usize::from(result.as_deref() == Some(expected));
                        eprintln!(
                            "case {index}: expected {expected}, got {result:?}, rules {}",
                            keyword_strategy(task)
                        );
                    }
                    eprintln!(
                        "{suite} {pass}: {correct}/{total} correct vs {focused}/{total} always-focused and {rules}/{total} keyword; {available} available; {:?} elapsed",
                        start.elapsed()
                    );
                    assert_eq!(available, cases.len(), "unavailable classifications");
                    assert!(
                        correct > focused,
                        "{pass}: did not beat constant classification"
                    );
                }
            },
        );
    }
}
