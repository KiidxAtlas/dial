use super::*;
use crate::tools::integrations::ext::{JobPtyView, ToolContext};
use std::sync::Mutex;

/// One job whose terminal id is separate from its listed instance, as the real owner's is.
struct Jobs {
    entry: JobEntry,
    pty: &'static str,
    received: Mutex<Vec<(String, Vec<u8>)>>,
}

impl Tool for Jobs {
    fn name(&self) -> &str {
        "bg"
    }
    fn schema(&self) -> Value {
        json!({})
    }
    fn needs_approval(&self, _args: &Value) -> bool {
        false
    }
    fn call(
        &self,
        _ctx: &ToolContext,
        _args: &Value,
    ) -> dial_core::runtime::tool_output::ToolOutput {
        unreachable!("job controls do not run the tool")
    }
    fn jobs_view(&self, _attached: Option<&str>) -> Option<JobsView> {
        Some(JobsView {
            jobs: vec![self.entry.clone()],
            ..Default::default()
        })
    }
    fn job_pty_view(&self, _name: &str, _instance: Option<&str>) -> Result<JobPtyView, String> {
        if !self.entry.terminal || !self.entry.running {
            return Err("not a running PTY job".into());
        }
        Ok(JobPtyView {
            instance: self.pty.into(),
            text: "Continue? [y/n]   \n".into(),
            truncated: false,
        })
    }
    fn job_pty_input(&self, _name: &str, instance: &str, bytes: &[u8]) -> Result<usize, String> {
        self.received
            .lock()
            .unwrap()
            .push((instance.into(), bytes.to_vec()));
        Ok(bytes.len())
    }
    fn job_pipe_input(&self, _name: &str, instance: u64, bytes: &[u8]) -> Result<usize, String> {
        self.received
            .lock()
            .unwrap()
            .push((format!("pipe-{instance}"), bytes.to_vec()));
        Ok(bytes.len())
    }
}

/// An open stdin pipe instead of a terminal.
fn piped(job: &mut JobEntry) {
    job.terminal = false;
    job.stdin = true;
}

fn jobs(change: impl FnOnce(&mut JobEntry)) -> Jobs {
    let mut entry = JobEntry {
        name: "setup".into(),
        instance: 7,
        command: "setup".into(),
        status: "running".into(),
        elapsed_secs: 0,
        activity: None,
        typical_secs: None,
        process_outcome: None,
        running: true,
        stop_requested: false,
        terminal: true,
        stdin: false,
    };
    change(&mut entry);
    Jobs {
        entry,
        pty: "pty-7",
        received: Mutex::default(),
    }
}

#[test]
fn input_reaches_the_listed_terminal_and_its_screen_is_listed() {
    let jobs = jobs(|_| {});
    let sent = send_input(
        &jobs,
        &json!({"name":"setup","instance":"7","text":"y","enter":true}),
    )
    .unwrap();
    assert_eq!(sent, json!({"name":"setup","instance":"7","written":2}));
    assert_eq!(
        *jobs.received.lock().unwrap(),
        [("pty-7".to_owned(), b"y\r".to_vec())]
    );
    assert_eq!(
        list(&jobs, true)["jobs"][0]["output"],
        json!(["Continue? [y/n]"])
    );
}

#[test]
fn input_reaches_the_listed_stdin_pipe_with_a_newline() {
    let jobs = jobs(piped);
    let sent = send_input(
        &jobs,
        &json!({"name":"setup","instance":"7","text":"y","enter":true}),
    )
    .unwrap();
    assert_eq!(sent["written"], 2);
    assert_eq!(
        *jobs.received.lock().unwrap(),
        [("pipe-7".to_owned(), b"y\n".to_vec())]
    );
    assert_eq!(list(&jobs, false)["jobs"][0]["stdin"], true);
}

#[test]
fn input_is_refused_with_a_code_before_anything_is_written() {
    let valid = json!({"name":"setup","instance":"7","text":"y"});
    let with = |key: &str, value: Value| {
        let mut params = valid.clone();
        params[key] = value;
        params
    };
    let same = || jobs(|_| {});
    for (case, jobs, params, code) in [
        (
            "gone",
            same(),
            with("name", json!("other")),
            ErrorCode::NotFound,
        ),
        (
            "stale",
            same(),
            with("instance", json!("6")),
            ErrorCode::Conflict,
        ),
        (
            "no input",
            jobs(|job| job.terminal = false),
            valid.clone(),
            ErrorCode::Refused,
        ),
        (
            "ended",
            jobs(|job| job.running = false),
            valid.clone(),
            ErrorCode::NotPending,
        ),
        (
            "stopping",
            jobs(|job| job.stop_requested = true),
            valid.clone(),
            ErrorCode::NotPending,
        ),
        (
            "empty",
            same(),
            with("text", json!("")),
            ErrorCode::InvalidParams,
        ),
        (
            "too long",
            same(),
            with("text", json!("x".repeat(INPUT_BYTES + 1))),
            ErrorCode::InvalidParams,
        ),
        (
            "bad id",
            same(),
            with("instance", json!(7)),
            ErrorCode::InvalidParams,
        ),
        (
            "extra",
            same(),
            with("pid", json!(1)),
            ErrorCode::InvalidParams,
        ),
    ] {
        let error = send_input(&jobs, &params).unwrap_err();
        let error = error
            .downcast_ref::<crate::rpc::RequestError>()
            .unwrap_or_else(|| panic!("{case}: uncoded"));
        assert_eq!(error.code, code, "{case}: {}", error.message);
        assert!(jobs.received.lock().unwrap().is_empty(), "{case}");
    }
}
