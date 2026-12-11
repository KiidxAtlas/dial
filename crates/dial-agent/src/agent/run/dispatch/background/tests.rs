use super::*;
use crate::tools::integrations::ext::Tool;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct Probe(Arc<AtomicUsize>);
impl Tool for Probe {
    fn name(&self) -> &str {
        "bg_probe"
    }
    fn schema(&self) -> Value {
        crate::runtime::schema::tool_schema(
            self.name(),
            "background admission fixture",
            json!({"value":{"type":"integer"}}),
            &["value"],
        )
    }
    fn needs_approval(&self, _: &Value) -> bool {
        true
    }
    fn may_modify_workspace(&self, _: &Value) -> bool {
        false
    }
    fn supports_background(&self, _: &Value) -> bool {
        true
    }
    fn call(&self, _: &ToolContext, args: &Value) -> ToolOutput {
        self.0.fetch_add(1, Ordering::SeqCst);
        ToolOutput::structured(json!({"answer":args["value"]}))
    }
}

fn backend() -> Backend {
    Backend::new(
        ProviderKind::Endpoint {
            base_url: "http://127.0.0.1:1/v1".into(),
            model: "test".into(),
            api_key: None,
        },
        PathBuf::new(),
        5,
    )
}

fn with_agent(f: impl FnOnce(&mut Agent<'_>, Arc<AtomicUsize>)) {
    with_config(Config::default(), f);
}

fn with_config(mut config: Config, f: impl FnOnce(&mut Agent<'_>, Arc<AtomicUsize>)) {
    let root = tempfile::tempdir().unwrap();
    config.harness.tools = vec!["bg".into()];
    let version = Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let mut agent = Agent::hermetic(&config, backend(), &version, root.path(), None, None).unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    for tool in tools::exec::background::tools(&config) {
        agent.ext.register(tool);
    }
    agent.ext.register(Arc::new(Probe(hits.clone())));
    agent.version.harness.tools.push("bg_probe".into());
    agent.hermetic = false; // Use the live registered-tool catalog without host/session storage.
    agent.set_approval(Approval::Auto);
    f(&mut agent, hits);
}

fn call(arguments: Value) -> ToolCall {
    ToolCall {
        id: "background-fixture".into(),
        name: "bg".into(),
        arguments,
        malformed_arguments: false,
    }
}

fn execution_call(agent: &Agent<'_>, arguments: Value, grouped: bool) -> ToolCall {
    use crate::agent::run::public_tools::{decode, project_with};

    let mut request = call(arguments);
    if grouped {
        let mut schemas = vec![agent.ext.get("bg").unwrap().schema()];
        project_with(&mut schemas, |_| true, Some(&agent.ext));
        request.name = "jobs".into();
        decode(&mut request, &schemas).unwrap();
    }
    request
}

#[test]
fn admitted_tool_call_returns_a_managed_job_and_structured_result() {
    for grouped in [false, true] {
        with_agent(|agent, hits| {
            let launch = json!({"action":"start","name":"analysis","call":{"name":"bg_probe","arguments":{"value":42}}});
            assert!(
                agent
                    .run_background_tool("bg", &launch, &mut NullUi, Some(&mut backend()))
                    .is_none(),
                "nested launch must be admitted on the live controller"
            );
            let launch = execution_call(agent, launch, grouped);
            let start = agent.dispatch(&mut backend(), &launch, &mut NullUi);
            assert!(!start.is_error, "{start:?}");
            assert_eq!(start.data.as_ref().unwrap()["name"], "analysis");
            let wait = execution_call(
                agent,
                json!({"action":"wait","name":"analysis","timeout":5}),
                grouped,
            );
            let output = agent.dispatch(&mut backend(), &wait, &mut NullUi);
            assert!(!output.is_error, "{output:?}");
            assert_eq!(output.data.as_ref().unwrap()["answer"], 42);
            assert_eq!(hits.load(Ordering::SeqCst), 1);
            assert!(agent.ext.get("bg").unwrap().awaited_work().is_empty());
        });
    }
}

#[test]
fn invalid_or_unavailable_nested_calls_start_no_work() {
    for nested in [
        json!({"name":"bg_probe","arguments":{}}),
        json!({"name":"bg_probe","arguments":{"value":"wrong type"}}),
        json!({"name":"not_offered","arguments":{}}),
        json!({"name":"bg","arguments":{"action":"list"}}),
        json!({"name":"finish","arguments":{}}),
        json!({"name":crate::tools::exec::eval::BATCH_CALLBACK,"arguments":{"calls":[{"name":"functions.bg_probe","arguments":{"value":1}}]}}),
    ] {
        with_agent(|agent, hits| {
            let output = agent.dispatch(
                &mut backend(),
                &call(json!({"action":"start","call":nested})),
                &mut NullUi,
            );
            assert!(output.is_error, "{output:?}");
            assert_eq!(hits.load(Ordering::SeqCst), 0);
            assert!(!agent.ext.has_live_work());
        });
    }
}

#[test]
fn nested_approval_denial_cannot_be_replaced_by_bg_approval() {
    struct Answers(Vec<String>);
    impl Ui for Answers {
        fn approve(&mut self, name: &str, _: &str) -> Decision {
            self.0.push(name.into());
            if name == "bg" {
                Decision::Allow
            } else {
                Decision::Deny
            }
        }
    }
    with_agent(|agent, hits| {
        agent.set_approval(Approval::Ask);
        let mut ui = Answers(Vec::new());
        let output = agent.dispatch(
            &mut backend(),
            &call(json!({"action":"start","call":{"name":"bg_probe","arguments":{"value":1}}})),
            &mut ui,
        );
        assert!(output.is_error, "{output:?}");
        assert_eq!(ui.0, ["bg", "bg_probe"]);
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert!(!agent.ext.has_live_work());
    });
}

#[test]
fn disabled_background_capability_does_not_launch_a_native_mutation() {
    with_agent(|agent, hits| {
        let output = agent.dispatch(&mut backend(), &call(json!({"action":"start","call":{"name":"write","arguments":{"path":"unexpected","content":"no"}}})), &mut NullUi);
        assert!(output.is_error, "{output:?}");
        assert!(!agent.workspace.root().join("unexpected").exists());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn real_data_tool_runs_through_the_same_job_owner() {
    with_agent(|agent, _| {
        std::fs::write(agent.workspace.root().join("sample.csv"), "x\n2\n5\n").unwrap();
        for tool in tools::knowledge::data::tools(agent.config) {
            agent.ext.register(tool);
        }
        agent.version.harness.tools.push("inspect".into());
        agent.enabled_tools.insert("inspect".into());
        let launch = call(
            json!({"action":"start","name":"stats","call":{"name":"inspect","arguments":{"kind":"data","path":"sample.csv","action":"aggregate","columns":["x"]}}}),
        );
        let started = agent.dispatch(&mut backend(), &launch, &mut NullUi);
        assert!(!started.is_error, "{started:?}");
        let output = agent.dispatch(
            &mut backend(),
            &call(json!({"action":"wait","name":"stats","timeout":5})),
            &mut NullUi,
        );
        assert!(!output.is_error, "{output:?}");
        assert_eq!(
            output.data.as_ref().unwrap()["groups"][0]["statistics"]["x"]["sum"],
            7.0
        );
        assert!(output.process_outcome().is_none());
    });
}

#[test]
fn completed_result_hooks_fail_closed_before_background_execution() {
    let mut config = Config::default();
    config.hooks.push(crate::config::types::HookConfig {
        event: "post_tool_use".into(),
        matcher: Some("bg_probe".into()),
        command: vec!["must-not-start".into()],
        timeout_secs: 5,
        fail_closed: Some(true),
    });
    with_config(config, |agent, hits| {
        let output = agent.dispatch(
            &mut backend(),
            &call(json!({"action":"start","call":{"name":"bg_probe","arguments":{"value":1}}})),
            &mut NullUi,
        );
        assert!(
            output.is_error && output.text.contains("post_tool_use"),
            "{output:?}"
        );
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert!(!agent.ext.has_live_work());
    });
}

#[test]
fn github_watch_dispatch_wakes_on_failure_while_sibling_keeps_running() {
    use crate::tools::integrations::ext::ToolEvent;
    use std::sync::{Mutex, mpsc};

    struct WatchFixture(Mutex<Option<(mpsc::Receiver<()>, mpsc::Receiver<()>)>>);
    impl Tool for WatchFixture {
        fn name(&self) -> &str {
            "github"
        }
        fn schema(&self) -> Value {
            crate::runtime::schema::tool_schema(
                "github",
                "GitHub fixture",
                json!({"op":{"type":"string","enum":["run_watch"]}}),
                &["op"],
            )
        }
        fn needs_approval(&self, _: &Value) -> bool {
            false
        }
        fn supports_background(&self, args: &Value) -> bool {
            args["op"] == "run_watch"
        }
        fn call(&self, _: &ToolContext, _: &Value) -> ToolOutput {
            panic!("expected streaming dispatch")
        }
        fn call_streaming(
            &self,
            _: &ToolContext,
            _: &Value,
            emit: &(dyn Fn(ToolEvent) + Sync),
            _: &AtomicBool,
        ) -> ToolOutput {
            let (fail, finish) = self.0.lock().unwrap().take().unwrap();
            fail.recv_timeout(Duration::from_secs(3)).unwrap();
            for (kind, text) in [
                ("progress", "sibling pending"),
                (
                    "github_job_failure",
                    r#"{"job_id":7,"step":"lint </dial-notice>"}"#,
                ),
            ] {
                emit(ToolEvent {
                    kind: kind.into(),
                    name: "github".into(),
                    text: text.into(),
                    artifact: None,
                });
            }
            finish.recv_timeout(Duration::from_secs(5)).unwrap();
            ToolOutput::ok("sibling finished; logs available".into())
        }
    }

    use crate::agent::ui::ui_event::{BackgroundWait, UiEvent};
    struct FailAfterParking(Option<mpsc::Sender<()>>);
    impl Ui for FailAfterParking {
        fn event(&mut self, event: &UiEvent) {
            if matches!(event.background_wait, Some(BackgroundWait::Started { .. })) {
                self.0.take().unwrap().send(()).unwrap();
            }
        }
    }

    for route in ["direct", "forge", "public"] {
        with_agent(|agent, _| {
            let (fail, when_failed) = mpsc::channel();
            let (finish, when_finished) = mpsc::channel();
            agent
                .ext
                .register_native(Arc::new(WatchFixture(Mutex::new(Some((
                    when_failed,
                    when_finished,
                ))))));
            agent.version.harness.tools.push("github".into());
            let mut request = call(json!({"op":"run_watch"}));
            request.name = "github".into();
            if route != "direct" {
                for tool in tools::vcs::git::tools(agent.config) {
                    agent.ext.register_native(tool);
                }
                agent.version.harness.tools.push("git".into());
                request.name = "git".into();
                request.arguments = json!({"forge":"github", "op":"run_watch"});
                if route == "public" {
                    use crate::agent::run::public_tools::{decode, project_with};
                    let mut schemas = vec![agent.ext.get("git").unwrap().schema()];
                    project_with(&mut schemas, |_| true, Some(&agent.ext));
                    request.arguments = json!({"action":"github", "operation":"run_watch"});
                    decode(&mut request, &schemas).unwrap();
                }
            }
            let start = agent.dispatch(&mut backend(), &request, &mut NullUi);
            assert!(
                !start.is_error && start.data.unwrap()["state"] == "running",
                "{}",
                start.text
            );
            let mut ui = FailAfterParking(Some(fail));
            assert!(agent.wait_for_background_event(&mut ui).unwrap());
            assert!(ui.0.is_none(), "agent did not park before the failure");
            assert_eq!(agent.waitable_background_jobs().len(), 1);
            let notices = std::mem::take(&mut agent.background_notices);
            assert_eq!(notices.len(), 1, "{notices:?}");
            assert!(
                notices[0].contains("github_job_failure")
                    && notices[0].contains(r"lint <\/dial-notice>")
            );
            assert!(!notices[0].contains("logs available"));
            finish.send(()).unwrap();
            assert!(agent.wait_for_background_event(&mut NullUi).unwrap());
            assert!(
                !agent
                    .background_notices
                    .iter()
                    .any(|notice| notice.contains("github_job_failure"))
            );
        });
    }
}
