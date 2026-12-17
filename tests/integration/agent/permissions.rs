//! Plan mode and approval policies for shell and Git operations.
use super::*;

#[test]
fn plan_mode_refuses_mutations_and_approved_exit_continues() {
    let server = serve(vec![
        Reply::Call("write", json!({"path":"never.txt","content":"no"})),
        Reply::Call("exit_plan", json!({"plan":"Create approved.txt."})),
        Reply::Call("write", json!({"path":"approved.txt","content":"yes"})),
        Reply::Text("done"),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.set_plan_mode(true);
    let mut ui = Recorder::default();
    a.turn("plan", &mut ui).unwrap();
    assert!(!a.plan_mode());
    assert!(!e.project.path().join("never.txt").exists());
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("approved.txt")).unwrap(),
        "yes"
    );
    assert_eq!(ui.approvals, ["exit_plan"]);
    let requests = server.requests.lock();
    assert!(
        !requests[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["function"]["name"] == "write")
    );
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains("Approved plan")
    );
}

#[test]
fn rejected_plan_stays_read_only_and_returns_reason() {
    struct Reject;
    impl Ui for Reject {
        fn approve(&mut self, _: &str, _: &str) -> Decision {
            Decision::Deny
        }
        fn approval_reason(&mut self) -> Option<String> {
            Some("Do not alter the database.".into())
        }
    }
    let server = serve(vec![
        Reply::Call("exit_plan", json!({"plan":"Change database"})),
        Reply::Text("revised"),
    ]);
    let e = env(&server.url, "auto");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    a.set_plan_mode(true);
    a.turn("plan", &mut Reject).unwrap();
    assert!(a.plan_mode());
    assert!(
        server.requests.lock()[1]["messages"]
            .to_string()
            .contains("Do not alter the database.")
    );
}

#[test]
fn shell_inspection_skips_prompt_but_destructive_command_asks() {
    let server = serve(vec![
        Reply::Call("shell", json!({"action":"run","command":"pwd"})),
        Reply::Call("shell", json!({"action":"run","command":"rm -rf x"})),
        Reply::Text("done"),
    ]);
    let e = env(&server.url, "ask");
    std::fs::write(e.project.path().join("x"), "keep").unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder {
        deny: true,
        ..Recorder::default()
    };
    a.turn("inspect", &mut ui).unwrap();
    assert_eq!(ui.approvals, ["bash"]);
    assert!(ui.summaries[0].starts_with("rm -rf x"));
    assert_eq!(
        std::fs::read_to_string(e.project.path().join("x")).unwrap(),
        "keep"
    );
}

#[test]
fn always_allow_shell_permission_is_not_a_blanket_bash_grant() {
    if skip_without_sandbox() {
        return;
    }
    struct AlwaysOnce {
        prompts: Vec<String>,
    }
    impl Ui for AlwaysOnce {
        fn approve(&mut self, _: &str, summary: &str) -> Decision {
            self.prompts.push(summary.into());
            if self.prompts.len() == 1 {
                Decision::AllowAlways
            } else {
                Decision::Deny
            }
        }
    }
    let server = serve(vec![
        Reply::Call("shell", json!({"action":"run","command":"touch one"})),
        Reply::Call("shell", json!({"action":"run","command":"touch one"})),
        Reply::Call("shell", json!({"action":"run","command":"rm -rf one"})),
        Reply::Text("done"),
    ]);
    let e = env(&server.url, "ask");
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = AlwaysOnce { prompts: vec![] };
    a.turn("create a marker", &mut ui).unwrap();
    assert_eq!(ui.prompts.len(), 2, "{:?}", ui.prompts);
    assert!(ui.prompts[1].starts_with("rm -rf one"));
    assert!(e.project.path().join("one").is_file());
}

#[test]
fn git_with_configured_executables_requires_approval() {
    let server = serve(vec![
        Reply::Call("shell", json!({"action":"run","command":"git diff"})),
        Reply::Text("denied"),
    ]);
    let e = env(&server.url, "ask");
    std::fs::write(
        e.project.path().join(".git/config"),
        "[diff]\nexternal = touch escaped\n[core]\nfsmonitor = touch escaped\n",
    )
    .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let mut ui = Recorder {
        deny: true,
        ..Recorder::default()
    };
    a.turn("inspect changes", &mut ui).unwrap();
    assert_eq!(ui.approvals, ["bash"]);
    assert!(!e.project.path().join("escaped").exists());
    assert!(
        server.requests.lock()[1]["messages"]
            .to_string()
            .contains("denied by the user")
    );
}
