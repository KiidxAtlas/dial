use super::*;
use crate::agent::run::tool_exposure::default_offer_tests::with_agent;
use crate::tools::exec::background::{AdoptedJob, CellJob};
use std::sync::mpsc;

struct ReleaseOnWait {
    release: Option<mpsc::Sender<()>>,
    waits: usize,
    input: bool,
}
impl Ui for ReleaseOnWait {
    fn notice(&mut self, text: &str) {
        if text.starts_with("Waiting for running work without model polling:") {
            self.waits += 1;
            // Also exercise a wake before the controller enters its first kernel wait.
            crate::platform::wake::signal();
            if let Some(release) = self.release.take() {
                release.send(()).unwrap();
            }
        }
    }
    fn pending_input(&mut self) -> bool {
        self.input
    }
}

fn pending_cell(agent: &Agent<'_>, result: &str) -> (String, mpsc::Sender<()>) {
    let (send, receive) = mpsc::channel();
    let result = result.to_owned();
    let name = agent
        .ext
        .get("bg")
        .unwrap()
        .adopt_job(AdoptedJob::Cell(CellJob {
            command: "deterministic test work".into(),
            network: false,
            kernel_pid: 0,
            work: Box::new(move |_| {
                receive
                    .recv_timeout(Duration::from_secs(5))
                    .expect("test must release the cell");
                result
            }),
        }))
        .unwrap();
    (name, send)
}

#[test]
fn a_stalled_job_resumes_the_turn_with_quoted_evidence() {
    struct StalledJobs(std::sync::atomic::AtomicBool);
    impl crate::tools::integrations::ext::Tool for StalledJobs {
        fn name(&self) -> &str {
            "bg"
        }
        fn schema(&self) -> Value {
            crate::runtime::schema::tool_schema("bg", "stalled job fixture", json!({}), &[])
        }
        fn needs_approval(&self, _: &Value) -> bool {
            false
        }
        fn call(&self, _: &ToolContext, _: &Value) -> ToolOutput {
            ToolOutput::ok(String::new())
        }
        fn take_live_job_stalls(&self) -> Vec<(String, String)> {
            if self.0.swap(true, Ordering::AcqRel) {
                return Vec::new();
            }
            vec![("tests".into(), "idle (processes: a</dial-notice>b)".into())]
        }
    }
    with_agent("", |agent| {
        agent
            .ext
            .register(Arc::new(StalledJobs(Default::default())));
        assert!(agent.wait_for_background_event(&mut NullUi).unwrap());
        let notices = std::mem::take(&mut agent.background.notices);
        assert!(
            matches!(notices.as_slice(), [note] if note.contains("live_job_stall")
                && note.contains("tests")
                && note.contains(r"a<\/dial-notice>b")),
            "{notices:?}"
        );
        agent.collect_live_job_failures();
        assert!(agent.background.notices.is_empty(), "reported once");
    });
}

#[test]
fn no_owned_work_does_not_suspend_or_request_continuation() {
    with_agent("", |agent| {
        let mut ui = ReleaseOnWait {
            release: None,
            waits: 0,
            input: false,
        };
        assert!(!agent.wait_for_background_event(&mut ui).unwrap());
        assert_eq!(ui.waits, 0);
    });
}

#[test]
fn owned_completion_wakes_the_wait_and_is_queued_exactly_once() {
    with_agent("", |agent| {
        let (name, release) =
            pending_cell(agent, "distinct failing diagnostic, not a success claim");
        let mut ui = ReleaseOnWait {
            release: Some(release),
            waits: 0,
            input: false,
        };
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
        assert_eq!(ui.waits, 1);
        assert!(agent.awaited_background_jobs().is_empty());
        let notices = std::mem::take(&mut agent.background.notices);
        assert_eq!(
            notices
                .iter()
                .filter(|note| note.contains(&format!("job {name} finished")))
                .count(),
            1
        );
        let mut backend = agent.backend.take().unwrap();
        let output = agent.dispatch(
            &mut backend,
            &ToolCall {
                id: "inspect-result".into(),
                name: "bg".into(),
                arguments: json!({"action":"output","name":name}),
                malformed_arguments: false,
            },
            &mut ui,
        );
        agent.backend = Some(backend);
        assert!(!output.is_error, "{}", output.text);
        assert!(output.text.contains("distinct failing diagnostic"));
        agent.pump_subagents(&mut ui);
        assert!(
            agent.background.notices.is_empty(),
            "completion must not be replayed"
        );
        assert!(!agent.wait_for_background_event(&mut ui).unwrap());
    });
}

#[cfg(unix)]
#[test]
fn parked_wait_delivers_failure_once_before_exit_without_consuming_output() {
    struct Gate {
        root: PathBuf,
        saw_progress: bool,
    }
    impl Ui for Gate {
        fn notice(&mut self, text: &str) {
            if text.starts_with("Waiting for running work without model polling:") {
                std::fs::write(self.root.join("progress"), "").unwrap();
            }
        }

        fn background_output(&mut self, _: &str, text: &str, _: bool) {
            if text.contains("routine progress fixture") {
                self.saw_progress = true;
                std::fs::write(self.root.join("failure"), "").unwrap();
            }
        }
    }
    with_agent(
        "approval='auto'\n[shell]\nauto_background_secs=1",
        |agent| {
            let mut ui = Gate {
                root: agent.workspace.root().into(),
                saw_progress: false,
            };
            let mut backend = agent.backend.take().unwrap();
            let started = agent.dispatch(
            &mut backend,
            &ToolCall {
                id: "build".into(),
                name: "bash".into(),
                arguments: json!({"command":"for i in {1..60}; do [ -f progress ] && break; sleep .1; done; echo 'routine progress fixture'; for i in {1..40}; do [ -f failure ] && break; sleep .1; done; echo 'error: live build diagnostic'; for i in {1..40}; do [ -f done ] && break; sleep .1; done"}),
                malformed_arguments: false,
            },
            &mut ui,
        );
            agent.backend = Some(backend);
            assert!(!started.is_error, "{}", started.text);
            assert_eq!(agent.waitable_background_jobs().len(), 1);
            assert!(agent.wait_for_background_event(&mut ui).unwrap());
            assert!(ui.saw_progress);
            assert_eq!(
                agent.waitable_background_jobs().len(),
                1,
                "diagnostic must arrive before exit"
            );
            let notes = std::mem::take(&mut agent.background.notices);
            assert_eq!(
                notes
                    .iter()
                    .filter(|note| note.contains("error: live build diagnostic"))
                    .count(),
                1,
                "{notes:?}"
            );
            let bg = Arc::clone(agent.ext.owner("bg").unwrap());
            let ws = agent.workspace().clone();
            let output = bg.call(
                &crate::tools::integrations::ext::ToolContext {
                    workspace: &ws,
                    config: agent.config,
                    mutation_authorizer: None,
                    confirm: None,
                },
                &json!({"action":"output"}),
            );
            assert!(
                !output.is_error && output.text.contains("error: live build diagnostic"),
                "{}",
                output.text
            );
            std::fs::write(ui.root.join("done"), "").unwrap();
            assert!(agent.wait_for_background_event(&mut ui).unwrap());
            assert!(
                agent.waitable_background_jobs().is_empty(),
                "the failure must not wake a second time"
            );
        },
    );
}

#[test]
fn queued_input_ends_the_wait_without_consuming_input_or_killing_the_job() {
    with_agent("", |agent| {
        let (_name, release) = pending_cell(agent, "still managed");
        let mut ui = ReleaseOnWait {
            release: None,
            waits: 0,
            input: true,
        };
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
        assert!(ui.input, "the normal step boundary owns input delivery");
        assert_eq!(agent.awaited_background_jobs().len(), 1);
        ui.input = false;
        ui.release = Some(release);
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
        assert!(agent.awaited_background_jobs().is_empty());
    });
}

#[test]
fn peer_mail_ends_the_wait_and_reaches_the_next_request_while_the_work_keeps_running() {
    with_agent("", |agent| {
        let (_name, release) = pending_cell(agent, "still managed");
        let own_id = agent.peer_board().unwrap().id;
        let peer = crate::storage::coordination::Participant::join(
            agent.layout().unwrap(),
            "other-session",
        )
        .unwrap();
        peer.send(&own_id, "the interface changed").unwrap();
        let mut ui = ReleaseOnWait {
            release: None,
            waits: 0,
            input: false,
        };
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
        assert_eq!(
            agent.awaited_background_jobs().len(),
            1,
            "the job is untouched"
        );
        // The wait only noticed the letter: the request boundary is what takes and shows it.
        let notes = agent.poll_coordination(&mut ui);
        assert!(
            notes[0]["content"]
                .as_str()
                .unwrap()
                .contains("the interface changed")
        );
        // With the mail delivered the wait goes back to waiting for the work itself.
        ui.release = Some(release);
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
        assert!(agent.awaited_background_jobs().is_empty());
    });
}

#[test]
fn deadline_stops_suspension_without_marking_running_work_complete() {
    with_agent("", |agent| {
        let (_name, release) = pending_cell(agent, "not completed at the deadline");
        agent.modes.launch.deadline = Some(Instant::now());
        let mut ui = ReleaseOnWait {
            release: None,
            waits: 0,
            input: false,
        };
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
        assert!(agent.stop_boundary().is_some());
        assert_eq!(agent.awaited_background_jobs().len(), 1);
        agent.modes.launch.deadline = None;
        ui.release = Some(release);
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
    });
}

#[test]
fn attended_wait_returns_control_once_without_excusing_unfinished_work() {
    with_agent("", |agent| {
        let (_, release) = pending_cell(agent, "finished");
        agent.modes.launch.unattended = false;
        agent.background.max_wait = Duration::from_millis(100);
        let mut ui = ReleaseOnWait {
            release: None,
            waits: 0,
            input: false,
        };
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
        let notices = std::mem::take(&mut agent.background.notices);
        assert!(
            notices.iter().any(|n| n.contains("action=output")),
            "{notices:?}"
        );
        assert_eq!(agent.completion_blocking_background_jobs().len(), 1);
        assert!(!agent.wait_for_background_event(&mut ui).unwrap());
        assert_eq!(ui.waits, 1);
        release.send(()).unwrap();
    });
}

#[test]
fn unattended_wait_is_bounded_and_not_repeated_for_a_job_that_keeps_running() {
    with_agent("", |agent| {
        let (_name, release) = pending_cell(agent, "service stopped");
        agent.modes.launch.unattended = true;
        agent.background.max_wait = Duration::from_millis(200);
        let mut ui = ReleaseOnWait {
            release: None,
            waits: 0,
            input: false,
        };
        let started = Instant::now();
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "the wait is bounded"
        );
        assert_eq!(
            agent.awaited_background_jobs().len(),
            1,
            "the job is untouched"
        );
        let notices = std::mem::take(&mut agent.background.notices);
        assert!(
            notices
                .iter()
                .any(|n| n.contains("Unattended run") && n.contains("persist=true")),
            "{notices:?}"
        );
        assert!(
            !agent.wait_for_background_event(&mut ui).unwrap(),
            "a job already waited on for its bound does not park the run again"
        );
        assert_eq!(ui.waits, 1);
        release.send(()).unwrap();
    });
}

#[test]
fn unattended_run_reports_an_explicitly_backgrounded_job_without_waiting_for_it() {
    with_agent("", |agent| {
        agent.modes.launch.unattended = true;
        agent.background.max_wait = Duration::from_secs(30);
        let mut ui = ReleaseOnWait {
            release: None,
            waits: 0,
            input: false,
        };
        let mut backend = agent.backend.take().unwrap();
        let started = agent.dispatch(
            &mut backend,
            &ToolCall {
                id: "serve".into(),
                name: "bash".into(),
                arguments: json!({"command":"sleep 30","background":true}),
                malformed_arguments: false,
            },
            &mut ui,
        );
        agent.backend = Some(backend);
        assert!(!started.is_error, "background job failed to start");
        assert_eq!(agent.awaited_background_jobs().len(), 1);
        let clock = Instant::now();
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
        assert!(
            clock.elapsed() < Duration::from_secs(5),
            "a job the model chose to background is reported, not awaited"
        );
        assert_eq!(ui.waits, 0, "no wait was started");
        let notices = std::mem::take(&mut agent.background.notices);
        assert!(
            notices
                .iter()
                .any(|n| n.contains("Unattended run") && n.contains("sleep 30")),
            "{notices:?}"
        );
        assert_eq!(agent.awaited_background_jobs().len(), 1, "job untouched");
        assert!(
            !agent.wait_for_background_event(&mut ui).unwrap(),
            "the job is reported once"
        );
        let mut backend = agent.backend.take().unwrap();
        agent.dispatch(
            &mut backend,
            &ToolCall {
                id: "stop".into(),
                name: "bg".into(),
                arguments: json!({"action":"kill","all":true}),
                malformed_arguments: false,
            },
            &mut ui,
        );
        agent.backend = Some(backend);
    });
}

#[test]
fn attended_turn_does_not_park_for_an_explicitly_backgrounded_job() {
    with_agent("", |agent| {
        let mut ui = ReleaseOnWait {
            release: None,
            waits: 0,
            input: true,
        };
        let mut backend = agent.backend.take().unwrap();
        let started = agent.dispatch(
            &mut backend,
            &ToolCall {
                id: "serve".into(),
                name: "bash".into(),
                arguments: json!({"command":"sleep 30","background":true}),
                malformed_arguments: false,
            },
            &mut ui,
        );
        agent.backend = Some(backend);
        assert!(!started.is_error, "{}", started.text);
        assert_eq!(agent.awaited_background_jobs().len(), 1);
        assert!(!agent.wait_for_background_event(&mut ui).unwrap());
        assert!(!agent.await_background_jobs(&mut ui));
        assert!(agent.completion_blocking_background_jobs().is_empty());
        assert_eq!(ui.waits, 0);
        assert_eq!(
            agent.awaited_background_jobs().len(),
            1,
            "job is still running"
        );
        let mut backend = agent.backend.take().unwrap();
        agent.dispatch(
            &mut backend,
            &ToolCall {
                id: "stop".into(),
                name: "bg".into(),
                arguments: json!({"action":"kill","all":true}),
                malformed_arguments: false,
            },
            &mut ui,
        );
        agent.backend = Some(backend);
    });
}

#[test]
fn attended_wait_is_not_bounded_by_the_unattended_limit() {
    with_agent("", |agent| {
        let (_name, release) = pending_cell(agent, "finished later");
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            release.send(()).unwrap();
        });
        let mut ui = ReleaseOnWait {
            release: None,
            waits: 0,
            input: false,
        };
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
        releaser.join().unwrap();
        assert!(
            agent.awaited_background_jobs().is_empty(),
            "waited for the result"
        );
        assert!(
            !agent
                .background
                .notices
                .iter()
                .any(|n| n.contains("Unattended run"))
        );
    });
}

#[test]
fn completion_tool_defers_acceptance_until_the_new_result_is_incorporated() {
    with_agent("", |agent| {
        let (_name, release) = pending_cell(agent, "worker evidence");
        let mut ui = ReleaseOnWait {
            release: Some(release),
            waits: 0,
            input: false,
        };
        let mut backend = agent.backend.take().unwrap();
        let output = agent.dispatch(
            &mut backend,
            &ToolCall {
                id: "finish-probe".into(),
                name: "finish".into(),
                arguments: json!({"outcome":"completed","summary":"Completed the requested work."}),
                malformed_arguments: false,
            },
            &mut ui,
        );
        agent.backend = Some(backend);
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(
            output.execution.effects,
            crate::tools::surface::outcome::Effects::None
        );
        assert!(
            !agent.step_checks.finish_accepted,
            "a wait is not completion evidence"
        );
        assert!(!agent.background.notices.is_empty());
        assert_eq!(ui.waits, 1);
    });
}

#[test]
fn tool_free_yield_waits_for_an_event_before_the_next_model_request() {
    use crate::agent::workers::{live_tasks, mailbox::Team};
    struct ProgressThenRelease {
        team: Team,
        release: Option<mpsc::Sender<()>>,
        waits: usize,
        updates: usize,
    }
    impl Ui for ProgressThenRelease {
        fn notice(&mut self, text: &str) {
            if text.starts_with("Waiting for running work without model polling:") {
                self.waits += 1;
                live_tasks::route(
                    &self.team,
                    "task-1",
                    &json!({"to":"parent","progress":true,"text":"routine progress fixture"}),
                )
                .unwrap();
            }
        }

        fn received_message(&mut self, _notice: &str, _from: &str, text: &str) {
            assert_eq!(text, "routine progress fixture");
            self.updates += 1;
            self.release.take().unwrap().send(()).unwrap();
        }
    }
    use crate::llm::fake::{self, Script};
    let sse = |text: &str| {
        let event = json!({"choices":[{"delta":{"content":text}}]});
        let finish = json!({"choices":[{"delta":{},"finish_reason":"stop"}]});
        Script::Sse(format!(
            "data: {event}\n\ndata: {finish}\n\ndata: [DONE]\n\n"
        ))
    };
    let server = fake::serve(vec![
        sse("Waiting for the running work."),
        fake::json(200, &json!({"total_slots":1})),
        sse("The completed work reported the expected diagnostic."),
    ]);
    with_agent("[harness]\nmax_steps=3", |agent| {
        agent.backend = Some(Backend::new(
            ProviderKind::Endpoint {
                base_url: format!("{}/v1", server.url),
                model: "test".into(),
                api_key: None,
            },
            PathBuf::new(),
            5,
        ));
        let (_name, release) = pending_cell(agent, "expected diagnostic");
        let team = agent.live_tasks.team().clone();
        team.enlist("task-1", "scout").unwrap();
        let mut ui = ProgressThenRelease {
            team,
            release: Some(release),
            waits: 0,
            updates: 0,
        };
        let report = agent
            .turn(
                "Inspect the result of the running work and report it. Do not edit files.",
                &mut ui,
            )
            .unwrap_or_else(|error| {
                let requests: Vec<_> = server
                    .requests()
                    .iter()
                    .map(|request| {
                        String::from_utf8_lossy(request)
                            .lines()
                            .next()
                            .unwrap_or("")
                            .to_owned()
                    })
                    .collect();
                panic!("{error:#}; requests: {requests:?}");
            });
        assert_eq!(report.outcome, TurnOutcome::Completed);
        assert_eq!(
            ui.waits, 1,
            "the first yield must suspend rather than request polling"
        );
        assert_eq!(ui.updates, 1);
        let requests: Vec<_> = server
            .requests()
            .into_iter()
            .filter(|request| request.starts_with(b"POST /v1/chat/completions "))
            .collect();
        assert_eq!(requests.len(), 2);
        let second = fake::body(&requests[1]);
        assert!(
            second["messages"].to_string().contains("finished]"),
            "{second}"
        );
        assert!(
            !fake::body(&requests[0])["messages"]
                .to_string()
                .contains("routine progress fixture")
        );
        assert!(
            second["messages"]
                .to_string()
                .contains("routine progress fixture")
        );
    });
}

#[test]
fn interrupted_wait_returns_without_reporting_success() {
    with_agent("", |agent| {
        let (_name, release) = pending_cell(agent, "result after interruption");
        agent.interrupt.store(true, Ordering::Release);
        let mut ui = ReleaseOnWait {
            release: None,
            waits: 0,
            input: false,
        };
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
        assert!(agent.interrupt.load(Ordering::Acquire));
        assert_eq!(agent.awaited_background_jobs().len(), 1);
        agent.interrupt.store(false, Ordering::Release);
        ui.release = Some(release);
        assert!(agent.wait_for_background_event(&mut ui).unwrap());
    });
}

#[test]
fn final_request_reports_pending_work_without_suspending_for_its_completion() {
    let event = json!({"choices":[{"delta":{"content":"The requested job is not finished. Its result is unverified."},"finish_reason":"stop"}]});
    let server = crate::llm::fake::serve(vec![crate::llm::fake::Script::Sse(format!(
        "data: {event}\n\ndata: [DONE]\n\n"
    ))]);
    with_agent(
        "[harness]\nmax_steps=1\n[compaction]\nenabled=false",
        |agent| {
            agent.version.harness.max_steps = 1;
            agent.modes.launch.deadline = Some(Instant::now() + Duration::from_secs(3));
            agent.backend = Some(Backend::new(
                ProviderKind::Endpoint {
                    base_url: format!("{}/v1", server.url),
                    model: "test".into(),
                    api_key: None,
                },
                PathBuf::new(),
                5,
            ));
            let (_name, release) = pending_cell(agent, "eventual result");
            let mut ui = ReleaseOnWait {
                release: None,
                waits: 0,
                input: false,
            };
            let report = agent
                .turn(
                    "Report what remains pending without editing files.",
                    &mut ui,
                )
                .unwrap();
            assert_eq!(
                ui.waits, 0,
                "the final answer must not be held for running work"
            );
            assert_eq!(report.outcome, TurnOutcome::Incomplete);
            assert_eq!(agent.awaited_background_jobs().len(), 1);
            release.send(()).unwrap();
            agent.background.notices.clear();
            assert!(agent.wait_for_background_event(&mut ui).unwrap());
        },
    );
    assert_eq!(server.requests().len(), 1);
}

struct ObserveWait {
    host: ReleaseOnWait,
    events: Vec<crate::agent::ui::ui_event::BackgroundWait>,
}
impl Ui for ObserveWait {
    fn event(&mut self, event: &crate::agent::ui::ui_event::UiEvent) {
        if let Some(wait) = &event.background_wait {
            self.events.push(wait.clone());
        }
        self.host.notice(&event.text);
    }
    fn pending_input(&mut self) -> bool {
        self.host.input
    }
}

#[test]
fn typed_wait_start_and_end_distinguish_delivery_input_and_interruption() {
    use crate::agent::ui::ui_event::BackgroundWait;
    for reason in ["result_or_message", "user_input", "interrupted"] {
        with_agent("", |agent| {
            let (job, release) = pending_cell(agent, "terminal diagnostic, not success");
            let expected_jobs = agent.awaited_background_jobs();
            let mut host = ObserveWait {
                host: ReleaseOnWait {
                    release: None,
                    waits: 0,
                    input: reason == "user_input",
                },
                events: Vec::new(),
            };
            let mut release = Some(release);
            if reason == "result_or_message" {
                host.host.release = release.take();
            }
            agent
                .interrupt
                .store(reason == "interrupted", Ordering::Release);
            assert!(agent.wait_for_background_event(&mut host).unwrap());
            assert!(
                matches!(&host.events[0], BackgroundWait::Started { jobs, .. } if jobs == &expected_jobs)
            );
            assert!(
                matches!(&host.events[1], BackgroundWait::Ended { reason: actual, .. } if actual == reason),
                "{:?}",
                host.events
            );
            assert_eq!(host.events.len(), 2);
            if let Some(release) = release {
                assert_eq!(
                    agent.awaited_background_jobs(),
                    expected_jobs,
                    "ending the wait must not cancel the job {job}"
                );
                release.send(()).unwrap();
                agent.interrupt.store(false, Ordering::Release);
                host.host.input = false;
                agent.wait_for_background_event(&mut host).unwrap();
            }
        });
    }
}
