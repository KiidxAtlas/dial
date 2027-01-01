//! One-call contract: a leading read-only inspection runs; later calls are skipped unexecuted.
use crate::agent::run::tool_exposure::default_offer_tests::with_review_disabled as with_agent;
use crate::agent::run::turn::completion_tests::{completion_requests, connect, response};
use crate::agent::*;

#[test]
fn quick_research_rejects_parallel_expansion_and_bounds_attempts_in_the_same_batch() {
    let server = llm::fake::serve(vec![
        calls(&[
            ("web_search", json!({"query":"docs","intent":"research"})),
            ("web_search", json!({"query":"docs","intent":"quick"})),
            ("web_search", json!({"query":"more","intent":"quick"})),
        ]),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("No external evidence available.", None),
    ]);
    with_agent(
        "integrations=['web_search']\n[web]\nsearch_url='http://127.0.0.1:9/?q={query}'\n[compaction]\nenabled=false",
        |agent| {
            connect(agent, &server.url);
            agent.turn("[Dial Research: Quick] Ask me before sharing any query or URL externally.\n\nCheck the docs", &mut NullUi).unwrap();
            assert!(!agent.ask_before_web);
        },
    );
    let requests = completion_requests(&server);
    let followup = &requests[1];
    assert!(tool_result(followup, "call-0").contains("single search"));
    assert!(tool_result(followup, "call-2").contains("Search limit reached"));
}

#[test]
fn custom_foreground_checks_record_real_failure_and_success_without_runner_names() {
    let server = llm::fake::serve(vec![
        response("", Some(("bash", json!({"command":"exit 7","check":true})))),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("", Some(("bash", json!({"command":"exit 0","check":true})))),
        response("The first check failed; the second passed.", None),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[sandbox]\nmode='off'\n",
        |agent| {
            connect(agent, &server.url);
            agent.turn("Run both requested diagnostic checks and report their verdicts; do not repair anything.", &mut NullUi).unwrap();
            let state = agent.session.control_state();
            assert_eq!(
                state["reliability"]["stats"]["failing_checks"], 1,
                "{state}"
            );
            assert_eq!(
                state["reliability"]["stats"]["passing_checks"], 1,
                "{state}"
            );
            // The turn report lists both shell checks with their latest verdicts.
            let checks = state["turn_summary"]["recorded_checks"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let verdicts: Vec<(&str, &str)> = checks
                .iter()
                .filter(|check| check["kind"] == "shell")
                .map(|check| {
                    (
                        check["name"].as_str().unwrap_or_default(),
                        check["status"].as_str().unwrap_or_default(),
                    )
                })
                .collect();
            assert_eq!(
                verdicts,
                [("exit 7", "failed"), ("exit 0", "passed")],
                "{state}"
            );
        },
    );
}

#[test]
fn a_fourth_large_unverified_write_is_withheld_before_mutating_the_file() {
    let versions: Vec<String> = (0..4)
        .map(|i| format!("{i}{}\n", "x".repeat(5000)))
        .collect();
    let mut scripts = Vec::new();
    for (i, text) in versions.iter().enumerate() {
        scripts.push(response(
            "",
            Some(("write", json!({"path":"encoder.txt","content":text}))),
        ));
        if i == 0 {
            scripts.push(llm::fake::json(200, &json!({"total_slots":1})));
        }
    }
    scripts.push(response(
        "The large rewrite was withheld; the previous file is retained and unverified.",
        None,
    ));
    let server = llm::fake::serve(scripts);
    with_agent(
        "[compaction]\nenabled=false\n[reliability]\nedit_churn_guard=true\n",
        |agent| {
            connect(agent, &server.url);
            agent.turn("Write successive draft versions to encoder.txt and report what was saved; this exercise does not ask you to verify the contents.", &mut NullUi).unwrap();
            assert_eq!(
                std::fs::read_to_string(agent.workspace.root().join("encoder.txt")).unwrap(),
                versions[2]
            );
        },
    );
    let requests = completion_requests(&server);
    let messages = requests.last().unwrap()["messages"].to_string();
    assert!(messages.contains("Large rewrite"), "{messages}");
    assert!(messages.contains("no bytes were written"), "{messages}");
}

fn calls(calls: &[(&str, Value)]) -> llm::fake::Script {
    let calls: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(index, (name, args))| json!({"index":index,"id":format!("call-{index}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}))
        .collect();
    let event = json!({"choices":[{"delta":{"content":"","tool_calls":calls},"finish_reason":"tool_calls"}]});
    llm::fake::Script::Sse(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

fn tool_result<'a>(request: &'a Value, id: &str) -> &'a str {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["tool_call_id"] == id)
        .and_then(|message| message["content"].as_str())
        .unwrap_or_else(|| panic!("no result for {id}: {request}"))
}
// Two independent writes make the guarded call the third member of an otherwise admissible
// native wave. The earlier writes must still run when that call closes the prefix.
fn mutation_batch(guarded: Value) -> llm::fake::Script {
    calls(&[
        ("write", json!({"path":"first.txt","content":"one"})),
        ("write", json!({"path":"second.txt","content":"two"})),
        ("write", guarded),
    ])
}

fn with_mutation_scheduler(
    waves: bool,
    policy: &str,
    server: &llm::fake::Fake,
    test: impl FnOnce(&mut Agent<'_>),
) {
    let config = format!(
        "approval='auto'\n[compaction]\nenabled=false\n[codebase]\nenabled=false\n[task]\nmax_concurrency=4\n[experimental]\ndependency_dispatch={waves}\n{policy}"
    );
    with_agent(&config, |agent| {
        connect(agent, &server.url);
        test(agent);
        let groups = &agent.efficiency_metrics.scheduling.groups;
        assert_eq!(groups.contains_key("native"), waves);
    });
}

#[test]
fn disabled_verify_refuses_before_mutation_with_either_scheduler() {
    for waves in [false, true] {
        let server = llm::fake::serve(vec![
            mutation_batch(json!({"path":"target.txt","content":"after","verify":["probe"]})),
            llm::fake::json(200, &json!({"total_slots":1})),
            response(
                "The target was not updated and its check did not run.",
                None,
            ),
        ]);
        with_mutation_scheduler(
            waves,
            "[verification]\nenabled=false\n[[verification.commands]]\nname='probe'\ncommand='touch checked'\ntimeout_secs=5\n",
            &server,
            |agent| {
                let root = agent.workspace.root().to_owned();
                std::fs::write(root.join("target.txt"), "before").unwrap();
                let read =
                    tools::execute(&agent.workspace, "read", &json!({"path":"target.txt"}), 20);
                assert!(!read.is_error, "{}", read.text);
                agent
                    .turn("Write both notes and update target.txt.", &mut NullUi)
                    .unwrap();
                assert_eq!(
                    std::fs::read_to_string(root.join("target.txt")).unwrap(),
                    "before"
                );
                assert!(!root.join("checked").exists());
                assert_eq!(
                    std::fs::read_to_string(root.join("first.txt")).unwrap(),
                    "one"
                );
                assert_eq!(
                    std::fs::read_to_string(root.join("second.txt")).unwrap(),
                    "two"
                );
            },
        );
        let requests = completion_requests(&server);
        let refusal = tool_result(&requests[1], "call-2");
        assert!(refusal.contains("verification.enabled"), "{refusal}");
    }
}

#[test]
fn repro_first_gate_is_delivered_before_retry_with_either_scheduler() {
    for waves in [false, true] {
        // Exercise source-edit policy without an unrelated inferred Python AST check.
        let write = json!({"path":"parser.lua","content":"fixed = true\n","if_absent":true});
        let server = llm::fake::serve(vec![
            mutation_batch(write.clone()),
            llm::fake::json(200, &json!({"total_slots":1})),
            response("", Some(("write", write))),
            response("The fix was applied on retry, but not verified.", None),
        ]);
        with_mutation_scheduler(
            waves,
            "repro_first='gate'\n[verification]\nautomatic_checks=false\n",
            &server,
            |agent| {
                agent
                    .turn("Fix the parser bug and verify it", &mut NullUi)
                    .unwrap();
                assert_eq!(
                    std::fs::read_to_string(agent.workspace.root().join("parser.lua")).unwrap(),
                    "fixed = true\n"
                );
            },
        );
        let requests = completion_requests(&server);
        let refusal = tool_result(&requests[1], "call-2");
        assert!(refusal.contains("repro_first gate"), "{refusal}");
    }
}

#[test]
fn repro_first_advice_reaches_only_the_first_applied_fix_with_either_scheduler() {
    for waves in [false, true] {
        let server = llm::fake::serve(vec![
            calls(&[
                (
                    "write",
                    json!({"path":"parser.lua","content":"fixed = true\n"}),
                ),
                (
                    "write",
                    json!({"path":"lexer.lua","content":"fixed = true\n"}),
                ),
            ]),
            llm::fake::json(200, &json!({"total_slots":1})),
            response("The fix was applied, but not verified.", None),
        ]);
        with_mutation_scheduler(
            waves,
            "repro_first='advise'\n[verification]\nautomatic_checks=false\n",
            &server,
            |agent| {
                agent
                    .turn("Fix the parser bug and verify it", &mut NullUi)
                    .unwrap();
                for path in ["parser.lua", "lexer.lua"] {
                    assert_eq!(
                        std::fs::read_to_string(agent.workspace.root().join(path)).unwrap(),
                        "fixed = true\n"
                    );
                }
            },
        );
        let requests = completion_requests(&server);
        let first = tool_result(&requests[1], "call-0");
        let next = tool_result(&requests[1], "call-1");
        assert!(first.contains("[repro_first:"), "{first}");
        assert!(!next.contains("[repro_first:"), "{next}");
    }
}

fn one_call_turn(batch: llm::fake::Script, answers: usize) -> (Vec<Value>, bool) {
    let slots = llm::fake::json(200, &json!({"total_slots":1}));
    // A refused batch earns a contract-repair round before the final answer.
    let mut scripts = vec![batch, slots];
    scripts.extend((0..answers).map(|_| response("Done.", None)));
    let server = llm::fake::serve(scripts);
    let written = with_agent(
        "[compaction]\nenabled=false\n[reliability]\nmeasured_interfaces=true\n",
        |agent| {
            connect(agent, &server.url);
            std::fs::write(agent.workspace.root().join("a.txt"), "alpha\n").unwrap();
            std::fs::create_dir_all(&agent.config.state_dir).unwrap();
            let record = json!({"version":1,"measured_at":crate::learn::control::now(),"binding":crate::reliability::binding(agent.config),"batch_passed":false,"passed":1,"total":2});
            std::fs::write(
                agent.config.state_dir.join("reliability.json"),
                serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
            agent.turn("Inspect a.txt.", &mut NullUi).unwrap();
            assert_eq!(
                agent.session.control_state()["reliability"]["call_policy"]["mode"],
                "one_call"
            );
            agent.workspace.root().join("b.txt").exists()
        },
    );
    (completion_requests(&server), written)
}

#[test]
fn one_call_mode_runs_a_leading_read_and_skips_the_rest_unexecuted() {
    let (requests, written) = one_call_turn(
        calls(&[
            ("read", json!({"path":"a.txt"})),
            ("write", json!({"path":"b.txt","content":"x\n"})),
        ]),
        1,
    );
    assert!(!written, "a skipped call never executes");
    let followup = &requests[1];
    assert!(tool_result(followup, "call-0").contains("alpha"));
    assert!(tool_result(followup, "call-1").contains("Only the first call"));
}

#[test]
fn one_call_mode_still_rejects_a_batch_led_by_an_effect() {
    let (requests, written) = one_call_turn(
        calls(&[
            ("write", json!({"path":"b.txt","content":"x\n"})),
            ("read", json!({"path":"a.txt"})),
        ]),
        2,
    );
    assert!(!written);
    let followup = &requests[1];
    for id in ["call-0", "call-1"] {
        assert!(
            tool_result(followup, id).contains("entire batch is rejected"),
            "{id}"
        );
    }
}

/// Records approval prompts and scheduler diagnostics; answers every prompt with `allow`.
struct Prompted {
    allow: bool,
    asked: Vec<String>,
    diagnostics: Vec<String>,
}

impl Ui for Prompted {
    fn approve_call(
        &mut self,
        _: &str,
        tool: &str,
        _: &str,
        _: Option<&std::sync::atomic::AtomicBool>,
    ) -> Decision {
        self.asked.push(tool.to_owned());
        if self.allow {
            Decision::Allow
        } else {
            Decision::Deny
        }
    }
    fn diagnostic(&mut self, message: &str) {
        self.diagnostics.push(message.to_owned());
    }
}

/// One `Ask`-mode turn over `batch` (only `a.txt` exists beforehand); returns the follow-up
/// request, the prompt surface, the early-read counters and the final `b.txt`/`c.txt` contents.
fn approval_turn(
    batch: llm::fake::Script,
    allow: bool,
) -> (Value, Prompted, (u64, u64), Option<String>, Option<String>) {
    let slots = llm::fake::json(200, &json!({"total_slots":1}));
    let server = llm::fake::serve(vec![batch, slots, response("Done.", None)]);
    let overlay = "[compaction]\nenabled=false\n[codebase]\nenabled=false\n";
    with_agent(overlay, |agent| {
        connect(agent, &server.url);
        let root = agent.workspace.root().to_owned();
        std::fs::write(root.join("a.txt"), "alpha\n").unwrap();
        agent.set_approval(Approval::Ask);
        let mut ui = Prompted {
            allow,
            asked: Vec::new(),
            diagnostics: Vec::new(),
        };
        agent.turn("Update b.txt and inspect.", &mut ui).unwrap();
        let scheduling = &agent.efficiency_metrics.scheduling;
        let counters = (
            scheduling.early_reads_started,
            scheduling.early_reads_reused,
        );
        let requests = completion_requests(&server);
        (
            requests[1].clone(),
            ui,
            counters,
            std::fs::read_to_string(root.join("b.txt")).ok(),
            std::fs::read_to_string(root.join("c.txt")).ok(),
        )
    })
}

#[test]
fn an_approved_barrier_overlaps_only_disjoint_later_reads_and_conflicts_rerun_after_it() {
    let (followup, ui, (started, reused), b, _) = approval_turn(
        calls(&[
            ("write", json!({"path":"b.txt","content":"new\n"})),
            ("read", json!({"path":"b.txt"})),
            ("read", json!({"path":"a.txt"})),
        ]),
        true,
    );
    assert_eq!(ui.asked, ["write"]);
    assert!(
        ui.diagnostics
            .iter()
            .any(|text| text.contains("1 later read(s) started while write awaits approval")),
        "{:?}",
        ui.diagnostics
    );
    assert_eq!(b.as_deref(), Some("new\n"));
    assert_eq!((started, reused), (1, 1), "the held disjoint read was used");
    assert!(tool_result(&followup, "call-2").contains("alpha"));
    assert!(
        tool_result(&followup, "call-1").contains("new"),
        "a conflicting read runs after the approved write"
    );
}

#[test]
fn a_denied_barrier_never_runs_and_its_held_reads_stay_valid() {
    let (followup, ui, (started, reused), b, _) = approval_turn(
        calls(&[
            ("write", json!({"path":"b.txt","content":"new\n"})),
            ("read", json!({"path":"b.txt"})),
            ("read", json!({"path":"a.txt"})),
        ]),
        false,
    );
    assert_eq!(ui.asked, ["write"]);
    assert_eq!(b, None, "a denied call never runs");
    assert_eq!((started, reused), (1, 1));
    assert!(tool_result(&followup, "call-2").contains("alpha"));
    assert!(tool_result(&followup, "call-1").contains("no such file"));
}

#[test]
fn a_native_wave_awaiting_approval_overlaps_reads_disjoint_from_every_member() {
    let (followup, ui, (started, reused), b, c) = approval_turn(
        calls(&[
            ("write", json!({"path":"b.txt","content":"new b\n"})),
            ("write", json!({"path":"c.txt","content":"new c\n"})),
            ("read", json!({"path":"c.txt"})),
            ("read", json!({"path":"a.txt"})),
        ]),
        true,
    );
    assert_eq!(ui.asked, ["write", "write"]);
    assert!(
        ui.diagnostics
            .iter()
            .any(|text| text.contains("while the native wave awaits approval")),
        "{:?}",
        ui.diagnostics
    );
    assert_eq!(
        (b.as_deref(), c.as_deref()),
        (Some("new b\n"), Some("new c\n"))
    );
    assert_eq!((started, reused), (1, 1));
    assert!(tool_result(&followup, "call-3").contains("alpha"));
    assert!(tool_result(&followup, "call-2").contains("new c"));
}

#[test]
fn calls_that_run_without_a_prompt_start_no_reads_beside_them() {
    let server = llm::fake::serve(vec![
        calls(&[
            ("write", json!({"path":"b.txt","content":"new\n"})),
            ("read", json!({"path":"b.txt"})),
            ("read", json!({"path":"a.txt"})),
        ]),
        llm::fake::json(200, &json!({"total_slots":1})),
        response("Done.", None),
    ]);
    with_agent("[compaction]\nenabled=false\n", |agent| {
        connect(agent, &server.url);
        std::fs::write(agent.workspace.root().join("a.txt"), "alpha\n").unwrap();
        agent.set_approval(Approval::Write);
        let mut ui = Prompted {
            allow: true,
            asked: Vec::new(),
            diagnostics: Vec::new(),
        };
        agent.turn("Update b.txt and inspect.", &mut ui).unwrap();
        assert!(ui.asked.is_empty());
        assert_eq!(agent.efficiency_metrics.scheduling.early_reads_started, 0);
    });
}

#[test]
fn a_refused_read_never_enters_the_group_or_shifts_a_siblings_result() {
    #[derive(Default)]
    struct Results(Vec<(String, String)>);
    impl Ui for Results {
        fn tool_result_with_id(&mut self, id: &str, _: &str, output: &ToolOutput) {
            self.0.push((id.to_owned(), output.text.clone()));
        }
    }
    let server = llm::fake::serve_chat_with_optional_probes(vec![
        calls(&[
            ("read", json!({"path":"left.txt"})),
            ("read", json!({"path":"@f9999"})),
            ("read", json!({"path":"right.txt"})),
        ]),
        response("Done.", None),
    ]);
    with_agent(
        "[compaction]\nenabled=false\n[experimental]\ndependency_dispatch=false\ntool_speculation=false\n",
        |agent| {
            connect(agent, &server.url);
            let root = agent.workspace.root();
            std::fs::write(root.join("left.txt"), "left marker\n").unwrap();
            std::fs::write(root.join("right.txt"), "right marker\n").unwrap();
            let mut ui = Results::default();
            agent.turn("Read both notes.", &mut ui).unwrap();
            for (id, expected) in [
                ("call-0", "left marker"),
                ("call-1", "File reference refused"),
                ("call-2", "right marker"),
            ] {
                let matching: Vec<_> = ui.0.iter().filter(|(seen, _)| seen == id).collect();
                assert_eq!(matching.len(), 1, "{id}: {matching:?}");
                assert!(matching[0].1.contains(expected), "{id}: {matching:?}");
            }
        },
    );
    let requests = completion_requests(&server);
    let followup = &requests[1];
    assert!(tool_result(followup, "call-1").contains("File reference refused"));
    assert!(tool_result(followup, "call-2").contains("right marker"));
}

/// Runs `scripts` against a project whose saved finding about `target.rs` is outdated, and returns
/// the final file text with every model request.
fn outdated_note_turn(
    scripts: Vec<llm::fake::Script>,
    prepare: impl FnOnce(&Agent<'_>),
) -> (String, Vec<Value>) {
    let server = llm::fake::serve_chat_with_optional_probes(scripts);
    let mut text = String::new();
    with_agent(
        "approval='auto'\n[compaction]\nenabled=false\n[experimental]\ntool_speculation=false\n",
        |agent| {
            connect(agent, &server.url);
            let target = agent.workspace.root().join("target.rs");
            std::fs::write(&target, "fn original() {}\n").unwrap();
            let cache = agent.codebase.as_ref().unwrap();
            cache
                .refresh(&agent.workspace, &AtomicBool::new(false))
                .unwrap();
            let saved = cache
                .remember_investigation(
                    "What is in target.rs?",
                    "It defines original.",
                    &["target.rs".into()],
                    "earlier",
                )
                .unwrap();
            assert!(saved);
            std::fs::write(&target, "fn before() {}\n").unwrap();
            // Satisfies the write tool's own read-before-overwrite rule without a model read.
            let read = tools::execute(&agent.workspace, "read", &json!({"path":"target.rs"}), 20);
            assert!(!read.is_error, "{}", read.text);
            prepare(agent);
            agent.turn("Update target.rs.", &mut NullUi).unwrap();
            text = std::fs::read_to_string(&target).unwrap();
        },
    );
    (text, completion_requests(&server))
}

fn replace(old: &str, new: &str) -> (&'static str, Value) {
    (
        "edit",
        json!({"path":"target.rs","old_string":old,"new_string":new}),
    )
}

const HELD: &str = "Not applied: saved notes";

#[test]
fn an_outdated_note_holds_an_unread_edit_once_in_every_edit_form() {
    let patch = "*** Begin Patch\n*** Update File: target.rs\n@@\n-fn before() {}\n+fn after() {}\n*** End Patch";
    for edit in [
        replace("before", "after"),
        ("edit", json!({"input":patch})),
        (
            "write",
            json!({"files":[{"path":"target.rs","content":"fn after() {}\n"}]}),
        ),
    ] {
        // The identical retry proceeds even though the model never read the file.
        let (text, requests) = outdated_note_turn(
            vec![
                calls(std::slice::from_ref(&edit)),
                calls(std::slice::from_ref(&edit)),
                response("Updated.", None),
            ],
            |_| {},
        );
        let refusal = tool_result(&requests[1], "call-0");
        assert!(refusal.contains(HELD), "{edit:?}: {refusal}");
        // The hold asks for a retry, so it must not carry the permission-refusal advice.
        assert!(refusal.contains("review_hold"), "{edit:?}: {refusal}");
        assert!(!refusal.contains("Do not retry"), "{edit:?}: {refusal}");
        assert_eq!(text, "fn after() {}\n", "{edit:?}");
    }
}

#[test]
fn a_second_edit_in_the_same_reply_cannot_skip_the_hold() {
    let (text, requests) = outdated_note_turn(
        vec![
            calls(&[replace("before", "after"), replace("fn", "pub fn")]),
            response("Nothing was changed.", None),
        ],
        |_| {},
    );
    assert!(tool_result(&requests[1], "call-0").contains(HELD));
    let second = tool_result(&requests[1], "call-1");
    assert!(second.contains("This call was not executed"), "{second}");
    assert_eq!(text, "fn before() {}\n");
}

#[test]
fn any_read_form_this_turn_turns_the_hold_into_advice() {
    for read in [
        json!({"path":"target.rs"}),
        json!({"path":"target.rs:1-1"}),
        json!({"paths":["target.rs","other.rs"]}),
        json!({"path":"@f1"}),
        json!({"paths":["@f1:1-1","other.rs"]}),
    ] {
        let (text, requests) = outdated_note_turn(
            vec![
                calls(&[("read", read.clone())]),
                calls(&[replace("before", "after")]),
                response("Updated.", None),
            ],
            |agent| {
                std::fs::write(agent.workspace.root().join("other.rs"), "fn other() {}\n").unwrap();
                assert_eq!(agent.workspace.file_handle("target.rs").unwrap(), "@f1");
            },
        );
        assert_eq!(text, "fn after() {}\n", "{read}");
        let followup = requests[2]["messages"].to_string();
        assert!(!followup.contains(HELD), "{read}: {followup}");
        assert!(
            followup.contains("outdated_saved_notes"),
            "{read}: {followup}"
        );
    }
}

#[test]
fn a_failed_notes_lookup_does_not_refuse_the_edit() {
    let (text, _) = outdated_note_turn(
        vec![
            calls(&[replace("before", "after")]),
            response("Updated.", None),
        ],
        |agent| {
            let database = agent
                .layout
                .as_ref()
                .unwrap()
                .state_dir
                .join("codebase.sqlite3");
            rusqlite::Connection::open(database)
                .unwrap()
                .execute("UPDATE codebase_notes SET sources='not json'", [])
                .unwrap();
        },
    );
    assert_eq!(text, "fn after() {}\n");
}
