//! User corrections during generation, dispatch, completion and compaction.
use super::*;

#[test]
fn steering_after_finish_preserves_newly_loaded_tools() {
    struct Steer {
        ready: bool,
        sent: bool,
    }
    impl Ui for Steer {
        fn tool_result(&mut self, name: &str, output: &ToolOutput) {
            if name == "finish" && !output.is_error {
                self.ready = true;
            }
        }
        fn take_steering(&mut self) -> Vec<String> {
            if self.ready && !self.sent {
                self.sent = true;
                vec!["Also read the evidence skill.".into()]
            } else {
                vec![]
            }
        }
    }
    let server = serve(vec![
        Reply::Calls(vec![
            ("tools", json!({"action":"load","names":["skill"]})),
            (
                "plan",
                json!({"action":"finish","outcome":"completed","summary":"First task done."}),
            ),
        ]),
        Reply::Call("skill", json!({"name":"evidence"})),
        Reply::Text("Skills checked."),
    ]);
    let e = env(&server.url, "auto");
    let skill_dir = e.layout.skills_dirs()[0].join("evidence");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: evidence\ndescription: test evidence\n---\n\nRead the actual evidence.",
    )
    .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn(
            "finish first task",
            &mut Steer {
                ready: false,
                sent: false,
            },
        )
        .unwrap();
    assert_eq!(report.text, "Skills checked.");
    assert_eq!(a.metrics().turns_completed, 1);
    let requests = server.requests.lock();
    assert!(
        requests[1]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["function"]["name"] == "skill")
    );
    assert!(requests[2]["messages"].as_array().unwrap().iter().any(|m| {
        m["role"] == "tool"
            && m["content"]
                .as_str()
                .unwrap_or("")
                .contains("Read the actual evidence.")
    }));
}

#[test]
fn steering_during_reasoning_cancels_generation_without_interrupting_the_turn() {
    #[derive(Default)]
    struct SteeringUi {
        ready: bool,
        sent: bool,
        cancelled_old: bool,
    }
    impl Ui for SteeringUi {
        fn reasoning_delta(&mut self, _: &str) {
            self.ready = true;
        }
        fn notice(&mut self, text: &str) {
            self.cancelled_old |= text.contains("Stopped the old generation");
        }
        fn take_steering(&mut self) -> Vec<String> {
            if self.ready && !self.sent {
                self.sent = true;
                vec![
                    "Stop the old task. Answer what is two plus two.".into(),
                    "Keep the answer short.".into(),
                    "Do not create any files.".into(),
                ]
            } else {
                vec![]
            }
        }
    }
    let server = serve(vec![
        Reply::Think {
            reasoning: "I will keep working on the old task.".into(),
            pause: Duration::from_millis(500),
        },
        Reply::Text("Four."),
    ]);
    let e = env(&server.url, "auto");
    let interrupt = Arc::new(AtomicBool::new(false));
    let mut a = agent_with(&e, None, interrupt.clone());
    let mut ui = SteeringUi::default();
    let report = a.turn("Create a file", &mut ui).unwrap();
    assert!(ui.cancelled_old);
    assert!(!interrupt.load(Ordering::SeqCst));
    assert!(!report.interrupted);
    assert_eq!(report.text, "Four.");
    assert!(!e.project.path().join("gate-leak.txt").exists());
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 2);
    let users: Vec<_> = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "user")
        .filter_map(|message| message["content"].as_str())
        .collect();
    let steering = [
        "Stop the old task. Answer what is two plus two.",
        "Keep the answer short.",
        "Do not create any files.",
    ];
    for text in steering {
        assert_eq!(users.iter().filter(|&&user| user == text).count(), 1);
    }
    let positions: Vec<_> = steering
        .iter()
        .map(|text| users.iter().position(|user| user == text).unwrap())
        .collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn steering_arriving_with_a_response_prevents_stale_tool_execution() {
    #[derive(Default)]
    struct SteeringUi {
        ready: bool,
        sent: bool,
    }
    impl Ui for SteeringUi {
        fn usage(&mut self, _: Option<u64>, _: Option<u64>, _: f64) {
            self.ready = true;
        }
        fn take_steering(&mut self) -> Vec<String> {
            if self.ready && !self.sent {
                self.sent = true;
                vec!["Stop editing. Answer my new question: what is two plus two?".into()]
            } else {
                vec![]
            }
        }
    }
    let server = serve(vec![
        Reply::Call(
            "write",
            json!({"path":"stale.txt","content":"must not run"}),
        ),
        Reply::Text("Four."),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn("Create stale.txt", &mut SteeringUi::default())
        .unwrap();
    assert!(
        !e.project.path().join("stale.txt").exists(),
        "the old response must be discarded before approval or execution"
    );
    assert_eq!(report.text, "Four.");
    let requests = server.requests.lock();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("what is two plus two?")
    );
    assert!(!requests[1]["messages"].to_string().contains("must not run"));
}

#[test]
fn steering_between_tools_skips_unstarted_calls_and_keeps_completed_results() {
    #[derive(Default)]
    struct SteeringUi {
        ready: bool,
        sent: bool,
    }
    impl Ui for SteeringUi {
        fn tool_result(&mut self, name: &str, out: &ToolOutput) {
            if name == "write" && !out.is_error {
                self.ready = true;
            }
        }
        fn take_steering(&mut self) -> Vec<String> {
            if self.ready && !self.sent {
                self.sent = true;
                vec!["Stop writing files and ask me what to do next.".into()]
            } else {
                vec![]
            }
        }
    }
    let server = serve(vec![
        Reply::Calls(vec![
            ("write", json!({"path":"first.txt","content":"completed"})),
            (
                "write",
                json!({"path":"stale.txt","content":"must not run"}),
            ),
        ]),
        Reply::Call(
            "plan",
            json!({"action":"finish","outcome":"blocked","summary":"Stopped after the first file","reason":"What should I do next?"}),
        ),
    ]);
    let mut e = env(&server.url, "auto");
    // Per-call steering granularity; dependency dispatch would run both disjoint writes in one
    // wave, so steering only takes effect at the wave boundary.
    e.config.experimental.dependency_dispatch = false;
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let report = a
        .turn("Create first.txt and stale.txt", &mut SteeringUi::default())
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("first.txt")).unwrap(),
        "completed"
    );
    assert!(!e.project.path().join("stale.txt").exists());
    assert_eq!(report.outcome, TurnOutcome::Blocked);
    let requests = server.requests.lock();
    let results: Vec<_> = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .collect();
    assert_eq!(
        results.len(),
        2,
        "every old call must have an honest completed or skipped result"
    );
    assert!(
        results[1]["content"]
            .as_str()
            .unwrap()
            .contains("not executed")
    );
    // The admitted steering message is still present, so no duplicate intent note is needed.
    let history = requests[1]["messages"].as_array().unwrap();
    let correction = "Stop writing files and ask me what to do next.";
    let matching: Vec<_> = history
        .iter()
        .filter(|m| {
            m["role"] == "user"
                && m["content"]
                    .as_str()
                    .is_some_and(|text| text.contains(correction))
        })
        .collect();
    assert_eq!(matching.len(), 1, "{history:?}");
    assert!(
        history
            .iter()
            .skip_while(|m| *m != matching[0])
            .skip(1)
            .all(|m| m["role"] != "tool")
    );
}

#[test]
fn steering_after_final_text_extends_the_turn() {
    struct Steer {
        ready: bool,
        sent: bool,
    }
    impl Ui for Steer {
        fn text_delta(&mut self, _: &str) {
            self.ready = true;
        }
        fn take_steering(&mut self) -> Vec<String> {
            if self.ready && !self.sent {
                self.sent = true;
                vec!["Also explain the risks.".into()]
            } else {
                vec![]
            }
        }
    }
    let server = serve(vec![Reply::Text("first"), Reply::Text("the risks")]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    assert_eq!(
        a.turn(
            "explain",
            &mut Steer {
                ready: false,
                sent: false
            }
        )
        .unwrap()
        .text,
        "the risks"
    );
    let requests = server.requests.lock();
    assert!(
        requests[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "user" && m["content"] == "Also explain the risks.")
    );
}

#[test]
fn steering_correction_stays_current_across_compaction() {
    struct Correct {
        ready: bool,
        sent: bool,
    }
    impl Ui for Correct {
        fn text_delta(&mut self, _: &str) {
            self.ready = true;
        }
        fn take_steering(&mut self) -> Vec<String> {
            if self.ready && !self.sent {
                self.sent = true;
                vec!["Correction: explain only the rollback plan, not the risks.".into()]
            } else {
                vec![]
            }
        }
    }
    // Summarizer windows are answered by content, as in the compaction tests above.
    let chat = Mutex::new(std::collections::VecDeque::from([
        Reply::Say(format!(
            "first answer about the risks {}",
            (0..1500).map(|i| format!("detail{i} ")).collect::<String>()
        )),
        Reply::Text("tradeoffs"),
        Reply::Text("rollback plan"),
    ]));
    let server = serve_fn(
        Arc::new(move |request: &Value| {
            let summarizing = request["messages"]
                .as_array()
                .and_then(|messages| messages.last())
                .and_then(|message| message["content"].as_str())
                .is_some_and(|text| text.starts_with("<conversation>"));
            if summarizing {
                return Reply::Text("SUMMARY: the user asked about the risks");
            }
            chat.lock()
                .pop_front()
                .unwrap_or(Reply::Text("(script exhausted)"))
        }),
        None,
        None,
    );
    let mut e = env(&server.url, "auto");
    e.config.compaction.keep_recent_tokens = 100;
    // This fixture exercises the explicit manual boundary, independent of automatic trigger timing.
    e.config.compaction.enabled = false;
    e.config.compaction.mid_turn_enabled = false;
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.turn("explain the risks", &mut Recorder::default())
        .unwrap();
    let report = a
        .turn(
            "list tradeoffs",
            &mut Correct {
                ready: false,
                sent: false,
            },
        )
        .unwrap();
    assert_eq!(report.text, "rollback plan");
    // The correction arrived after the second turn's text, so it is the latest admitted request
    // that compaction must carry while the older turn is cut.
    a.compact(&mut Recorder::default()).unwrap();
    let carried = a
        .session()
        .messages()
        .iter()
        .find(|m| m["dial_compaction_critical"] == true)
        .expect("compaction must carry the critical request state")
        .clone();
    assert_eq!(
        carried["dial_critical_state"]["runtime_user_request"]["current_instruction"],
        "Correction: explain only the rollback plan, not the risks.",
        "{carried}"
    );
}
