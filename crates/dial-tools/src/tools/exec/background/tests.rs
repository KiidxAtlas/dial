use super::table::{MAX_BUFFER, MAX_PROCESSES, Ring};
use super::*;
#[cfg(target_os = "macos")]
use crate::tools::exec::sandbox::Policy;
use crate::tools::exec::sandbox::Sandbox;
use crate::tools::testkit::workspace;
use std::fs;
#[cfg(target_os = "macos")]
use std::path::Path;

/// A workspace whose commands run unsandboxed (scrubbed env only), so these tests do not depend on
/// `sandbox-exec`; the sandbox tests below opt in explicitly.
fn open_workspace() -> (tempfile::TempDir, Workspace) {
    let (dir, ws) = workspace();
    (dir, ws.without_sandbox())
}

fn bg(tool: &Background, ws: &Workspace, args: Value) -> ToolOutput {
    let config = Config::default();
    tool.call(
        &ToolContext {
            workspace: ws,
            config: &config,
            mutation_authorizer: None,
            confirm: None,
        },
        &args,
    )
}

fn tool() -> Background {
    Background {
        table: Mutex::new(Table::default()),
        interrupt: AtomicBool::new(false),
        pty_allowed: true,
        unattended: AtomicBool::new(false),
    }
}

#[test]
fn work_keys_match_the_same_script_however_it_is_launched() {
    use super::table::work_key;
    let key = |c: &str| work_key(c).unwrap();
    assert_eq!(key("python3 /tmp/t2.py"), "script:/tmp/t2.py");
    assert_eq!(
        key("nohup python3 /tmp/t2.py > /tmp/t2.log 2>&1"),
        key("python3 /tmp/t2.py 2>&1 | tr '\\r' '\\n' | grep -v Progress")
    );
    assert_eq!(key("python ./train.py --lr 0.1"), key("python train.py"));
    assert_ne!(key("python3 a.py"), key("python3 b.py"));
    assert_eq!(key("sleep   30"), "cmd:sleep 30");
    assert_ne!(key("sleep 30"), key("sleep 31"));
    assert!(work_key("   ").is_none());
}

#[test]
fn starting_work_a_running_job_already_does_is_flagged() {
    let (_dir, ws) = open_workspace();
    fs::write(ws.root().join("job.sh"), "sleep 30\n").unwrap();
    let tool = tool();
    let first = start(&tool, &ws, "one", "sh job.sh");
    assert!(!first.text.contains("Already running"), "{}", first.text);
    let second = start(&tool, &ws, "two", "nohup sh ./job.sh > job.log 2>&1");
    assert!(
        second
            .text
            .contains("Already running the same work: one (sh job.sh)"),
        "{}",
        second.text
    );
    let other = start(&tool, &ws, "three", "sleep 31");
    assert!(!other.text.contains("Already running"), "{}", other.text);
    assert!(!bg(&tool, &ws, json!({"action":"kill","name":"one"})).is_error);
    let after = start(&tool, &ws, "four", "sh job.sh");
    assert!(
        after.text.contains("Already running the same work: two"),
        "{}",
        after.text
    );
    assert!(!after.text.contains("one ("), "{}", after.text);
    // Dropping the tool stops the remaining jobs.
}

#[test]
fn controller_wait_skips_progress_timeout_but_still_collects_exit() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    assert!(!start(&tool, &ws, "build", "sleep 4; echo built").is_error);
    use crate::tools::exec::signals;
    let out = signals::scope(&signals::CallSignals::cooperative_wait(), || {
        bg(&tool, &ws, json!({"action":"wait","name":"build"}))
    });
    assert!(out.text.contains("built"), "{}", out.text);
    assert!(out.execution.observation.unwrap().satisfied);
}

#[test]
fn plain_wait_previews_progress_then_collects_the_same_job_at_exit() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    assert!(!start(&tool, &ws, "build", "echo compiling; sleep 4; echo built").is_error);
    let events = Mutex::new(Vec::new());
    let preview = tool.call_streaming(
        &ToolContext {
            workspace: &ws,
            config: &Config::default(),
            mutation_authorizer: None,
            confirm: None,
        },
        &json!({"action":"wait", "name":"build"}),
        &|event| events.lock().unwrap().push(event),
        &AtomicBool::new(false),
    );
    assert!(!preview.is_error, "{}", preview.text);
    assert!(preview.text.contains("timed out after 3s") && preview.text.ends_with("compiling"));
    assert!(!preview.execution.observation.as_ref().unwrap().satisfied);
    let events = events.into_inner().unwrap();
    assert!(
        events.iter().any(|event| event.kind == "progress"
            && event.text == "running · echo compiling; sleep 4; echo built"),
        "{events:?}"
    );
    let out = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":"build", "until_exit":true}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(
        out.text.contains("exited") && out.text.contains("compiling") && out.text.contains("built"),
        "{}",
        out.text
    );
}

#[test]
fn a_pattern_wait_shows_test_counts_from_a_redirect_target() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let command = "printf 'running 3 tests\\ntest a ... ok\\n' > run.log; sleep 4; echo done";
    assert!(!start(&tool, &ws, "build", command).is_error);
    let events = Mutex::new(Vec::new());
    let out = tool.call_streaming(
        &ToolContext {
            workspace: &ws,
            config: &Config::default(),
            mutation_authorizer: None,
            confirm: None,
        },
        &json!({"action":"wait", "name":"build", "until":"^done$", "timeout":20}),
        &|event| events.lock().unwrap().push(event),
        &AtomicBool::new(false),
    );
    assert!(out.text.contains("done"), "{}", out.text);
    let events = events.into_inner().unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.kind == "progress" && event.text.starts_with("1 of 3 tests passed")),
        "{events:?}"
    );
}

#[test]
fn a_failure_written_to_a_redirect_target_is_announced_while_the_job_runs() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let command = "echo 'test a ... FAILED' > run.log; sleep 30";
    assert!(!start(&tool, &ws, "build", command).is_error);
    let end = Instant::now() + Duration::from_secs(10);
    while !tool.has_job_event() {
        assert!(Instant::now() < end, "no failure wake");
        std::thread::sleep(Duration::from_millis(10));
    }
    let failures = tool.take_live_job_failures();
    assert!(
        matches!(&failures[..], [(name, line)] if name == "build" && line.starts_with("test a ... FAILED (in ")),
        "{failures:?}"
    );
    assert!(!bg(&tool, &ws, json!({"action":"kill","name":"build"})).is_error);
}

#[test]
fn worker_wake_probe_preserves_explicit_job_diagnostic_and_output() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    assert!(!start(&tool, &ws, "build", "echo 'error: build failed'; sleep 30").is_error);
    let end = Instant::now() + Duration::from_secs(5);
    while !tool.has_job_event() {
        assert!(Instant::now() < end, "no failure wake");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(tool.has_job_event());
    assert_eq!(
        tool.take_live_job_failures(),
        [("build".to_owned(), "error: build failed".to_owned())]
    );
    assert!(!tool.has_job_event());
    assert!(
        bg(&tool, &ws, json!({"action":"output","name":"build"}))
            .text
            .contains("error: build failed")
    );
    assert!(!bg(&tool, &ws, json!({"action":"kill","name":"build"})).is_error);
}

#[test]
fn wait_hints_are_not_failures_and_leave_the_pipe_output_unread() {
    let (_dir, ws) = open_workspace();
    let ws = ws.with_shell_backend(crate::config::types::ShellBackend::System);
    let tool = tool();
    for (name, message, expected) in [
        ("prompt", "Continue? [Y/n]", "Possible input prompt"),
        (
            "lock",
            "Blocking waiting for file lock on artifact directory",
            "Possible build lock",
        ),
    ] {
        let started = bg(
            &tool,
            &ws,
            json!({
                "action":"start", "name":name, "stdin":true,
                "command":format!("printf '{message}'; read -r release")
            }),
        );
        assert!(!started.is_error, "{}", started.text);
        let hint = bg(&tool, &ws, json!({"action":"wait", "name":name}));
        assert!(
            !hint.is_error && hint.text.contains(expected),
            "{}",
            hint.text
        );
        assert!(!hint.execution.observation.unwrap().satisfied);
        assert!(tool.take_live_job_failures().is_empty());
        let again = bg(
            &tool,
            &ws,
            json!({"action":"wait", "name":name, "timeout":1}),
        );
        assert!(
            again.text.starts_with("not ready: timed out"),
            "{}",
            again.text
        );
        let out = bg(&tool, &ws, json!({"action":"output", "name":name}));
        assert!(out.text.contains(message), "{}", out.text);
        assert!(!bg(&tool, &ws, json!({"action":"kill", "name":name})).is_error);
    }
}

#[test]
fn pipe_scan_keeps_partial_diagnostics_but_ignores_stale_prompts() {
    let ring = Mutex::new(Ring::new(128));
    let mut scan = ReadinessScan::default();
    lock(&ring).push(b"Continue? [y/n]\ncompiling\nerr");
    assert_eq!(
        find_match(&ring, false, &FAILURE_LINE, &mut scan).unwrap(),
        None
    );
    assert_eq!(scan.wait_hint(&ring, true), None);
    lock(&ring).push(b"or: missing target");
    assert_eq!(
        find_match(&ring, false, &FAILURE_LINE, &mut scan)
            .unwrap()
            .as_deref(),
        Some("error: missing target")
    );
}

#[test]
fn plain_wait_returns_on_the_first_failure_line_while_the_job_runs() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let script = "echo 'test ok_case ... ok'; echo 'test bad_case ... FAILED'; sleep 30";
    assert!(!start(&tool, &ws, "suite", script).is_error);
    let began = Instant::now();
    let out = bg(&tool, &ws, json!({"action":"wait", "name":"suite"}));
    assert!(began.elapsed() < Duration::from_secs(15));
    assert!(!out.is_error, "{}", out.text);
    assert!(
        out.text.starts_with("failure line: suite")
            && out.text.contains("> test bad_case ... FAILED")
            && out.text.contains("test ok_case ... ok"),
        "{}",
        out.text
    );
    assert!(tool.has_live_work());
    // The failure was delivered; the next wait does not report it again.
    let again = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":"suite", "timeout":1}),
    );
    assert!(
        again.text.starts_with("not ready: timed out"),
        "{}",
        again.text
    );
    assert!(!bg(&tool, &ws, json!({"action":"kill", "name":"suite"})).is_error);
}

#[test]
fn until_exit_wait_reports_one_early_failure_then_waits_for_the_exit() {
    let (_dir, ws) = open_workspace();
    let ws = ws.with_shell_backend(crate::config::types::ShellBackend::System);
    let tool = tool();
    let started = bg(
        &tool,
        &ws,
        json!({
            "action":"start", "name":"gated", "stdin":true,
            "command":"printf 'error: gated fixture\\n'; read -r release; printf 'final summary\\n'; exit 3"
        }),
    );
    assert!(!started.is_error, "{}", started.text);
    let seen = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":"gated", "until":"^error:", "timeout":5}),
    );
    assert!(seen.execution.observation.as_ref().unwrap().satisfied);

    // `until` showed the line only as a match, so the first exit wait still returns with it.
    let warned = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":"gated", "until_exit":true, "timeout":5}),
    );
    assert!(
        warned.text.starts_with("failure line: gated"),
        "{}",
        warned.text
    );
    assert!(!warned.execution.observation.as_ref().unwrap().satisfied);

    let bounded = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":"gated", "until_exit":true, "timeout":1}),
    );
    assert!(
        bounded.text.starts_with("not ready: timed out"),
        "{}",
        bounded.text
    );
    assert!(!bounded.execution.observation.as_ref().unwrap().satisfied);
    let closed = bg(&tool, &ws, json!({"action":"close_stdin", "name":"gated"}));
    assert!(!closed.is_error, "{}", closed.text);

    let done = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":"gated", "until_exit":true, "timeout":5}),
    );
    assert!(done.execution.observation.as_ref().unwrap().satisfied);
    assert_eq!(done.execution.process.as_ref().unwrap().exit_code, Some(3));
    assert!(done.text.contains("gated fixture") && done.text.contains("final summary"));
}

#[test]
fn until_exit_returns_once_when_a_failure_appears_during_the_wait() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let failure = "✖ chromium: pending batch (10060.5ms)";
    for (name, target) in [("piped", ""), ("redirected", " > suite.log")] {
        let script = format!(
            "{{ sleep 1; echo '{failure}'; sleep 5; echo '✖ second (5ms)'; sleep 30; }}{target}"
        );
        assert!(!start(&tool, &ws, name, &script).is_error);
        let began = Instant::now();
        let wait = |timeout: u64| json!({"action":"wait", "name":name, "until_exit":true, "timeout":timeout});
        let warned = bg(&tool, &ws, wait(20));
        assert!(began.elapsed() < Duration::from_secs(15), "{name}");
        assert!(
            warned.text.starts_with("failure line:") && warned.text.contains(failure),
            "{name}: {}",
            warned.text
        );
        // The second failure lands during this wait and does not end it.
        let blocked = bg(&tool, &ws, wait(4));
        assert!(
            blocked.text.starts_with("not ready: timed out"),
            "{name}: {}",
            blocked.text
        );
        assert!(!bg(&tool, &ws, json!({"action":"kill", "name":name})).is_error);
    }
}

#[test]
fn until_exit_after_a_reported_failure_returns_once_before_blocking() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let script = "echo 'test bad_case ... FAILED'; sleep 30";
    for (name, wake) in [("by_wait", false), ("by_wake", true)] {
        assert!(!start(&tool, &ws, name, script).is_error);
        if wake {
            // `has_job_event` alone can be the previous case's kill notice.
            let end = Instant::now() + Duration::from_secs(5);
            while tool.take_live_job_failures().is_empty() {
                assert!(Instant::now() < end, "no failure wake");
                std::thread::sleep(Duration::from_millis(10));
            }
        } else {
            let first = bg(&tool, &ws, json!({"action":"wait", "name":name}));
            assert!(first.text.starts_with("failure line:"), "{}", first.text);
        }
        let wait = json!({"action":"wait", "name":name, "until_exit":true, "timeout":2});
        let reminded = bg(&tool, &ws, wait.clone());
        assert!(
            !reminded.is_error
                && reminded.text.contains("already reported a failure")
                && reminded.text.contains("> test bad_case ... FAILED"),
            "{name}: {}",
            reminded.text
        );
        assert!(!reminded.execution.observation.as_ref().unwrap().satisfied);
        // Asking again is deliberate: the job's exit is waited for.
        let blocked = bg(&tool, &ws, wait);
        assert!(
            blocked.text.starts_with("not ready: timed out"),
            "{name}: {}",
            blocked.text
        );
        assert!(!bg(&tool, &ws, json!({"action":"kill", "name":name})).is_error);
    }
}

/// Waits until the job `name` has started `program`, so idle reports can name it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn await_child(tool: &Background, name: &str, program: &str) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let pid = tool
            .table()
            .procs
            .iter()
            .find(|p| p.name == name)
            .unwrap()
            .pid;
        let usage = crate::platform::tree_usage::tree_usage(pid);
        if usage.is_some_and(|usage| usage.processes.iter().any(|(_, seen)| seen == program)) {
            return;
        }
        assert!(Instant::now() < end, "{name}: {program} did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Shortens the idle thresholds of the running job `name`.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn hasten_idle(tool: &Background, name: &str) {
    let mut table = tool.table();
    let proc = table.procs.iter_mut().find(|p| p.name == name).unwrap();
    proc.idle.report_after = Duration::from_millis(500);
    proc.idle.sample_every = Duration::from_millis(200);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn every_wait_on_a_deadlocked_job_ends_with_a_stall_report_but_a_busy_one_does_not() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    for (name, script, selector, stalls) in [
        (
            "exit",
            "echo begun; sleep 60; :",
            json!({"until_exit":true}),
            true,
        ),
        (
            "pattern",
            "echo begun; sleep 60; :",
            json!({"until":"never"}),
            true,
        ),
        (
            "busy",
            "while :; do :; done",
            json!({"until_exit":true}),
            false,
        ),
    ] {
        assert!(!start(&tool, &ws, name, script).is_error);
        if stalls {
            await_child(&tool, name, "sleep");
        }
        hasten_idle(&tool, name);
        let mut args = json!({"action":"wait", "name":name, "timeout":if stalls {20} else {3}});
        args.as_object_mut()
            .unwrap()
            .extend(selector.as_object().unwrap().clone());
        let out = bg(&tool, &ws, args);
        assert_eq!(
            out.text.starts_with("possible stall:"),
            stalls,
            "{name}: {}",
            out.text
        );
        assert!(!out.is_error && !out.execution.observation.as_ref().unwrap().satisfied);
        if stalls {
            assert!(
                out.text.contains("sleep") && out.text.contains("begun"),
                "{}",
                out.text
            );
        }
        // Only reported: the job itself is left alone.
        assert!(tool.has_live_work());
        // The waiter was told, so a started job is not announced again.
        assert!(tool.take_live_job_stalls().is_empty());
        assert!(!bg(&tool, &ws, json!({"action":"kill", "name":name})).is_error);
    }
}

/// Work that only looks alive: a loop polling for something that never comes, and a program that
/// keeps printing the same line.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_wait_sees_through_polling_loops_and_repeated_output() {
    let (_dir, ws) = open_workspace();
    // The embedded shell sleeps inside its own process, which already looks idle.
    let ws = ws.with_shell_backend(crate::config::types::ShellBackend::System);
    let tool = tool();
    for (name, script, expected) in [
        (
            "polling",
            "while [ ! -f never ]; do sleep 0.3; done",
            "polling loop",
        ),
        (
            "repeating",
            "i=0; while :; do i=$((i+1)); echo \"waiting for server (${i}s elapsed)\"; sleep 0.3; done",
            "only repeated output",
        ),
    ] {
        assert!(!start(&tool, &ws, name, script).is_error);
        await_child(&tool, name, "sleep");
        hasten_idle(&tool, name);
        // Well above the loop's own period, so a busy machine cannot make a pause between two
        // prints look like silence.
        tool.table()
            .procs
            .iter_mut()
            .find(|p| p.name == name)
            .unwrap()
            .idle
            .report_after = Duration::from_secs(3);
        let out = bg(
            &tool,
            &ws,
            json!({"action":"wait", "name":name, "until_exit":true, "timeout":20}),
        );
        assert!(
            out.text.starts_with("possible stall:") && out.text.contains(expected),
            "{name}: {}",
            out.text
        );
        assert!(!out.execution.observation.as_ref().unwrap().satisfied);
        assert!(tool.has_live_work(), "{name} is only reported");
        assert!(!bg(&tool, &ws, json!({"action":"kill", "name":name})).is_error);
    }
}

#[test]
fn a_wait_without_a_timeout_checks_in_ever_less_often() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let script = "echo begun; echo detail > run.log; sleep 30";
    assert!(!start(&tool, &ws, "long", script).is_error);
    // The log is written after the output this test expects.
    let log = ws.root().join("run.log");
    let end = Instant::now() + Duration::from_secs(20);
    while std::fs::read(&log).map_or(0, |text| text.len()) < 7 {
        assert!(Instant::now() < end, "the job did not write its log");
        std::thread::sleep(Duration::from_millis(20));
    }
    let ring = tool.table().snapshot("long").unwrap().ring;
    lock(&ring).check_in = Duration::from_millis(500);
    let wait = |timeout: u64| {
        bg(
            &tool,
            &ws,
            json!({"action":"wait", "name":"long", "until_exit":true, "timeout":timeout}),
        )
    };
    // A wait with its own bound ends there instead.
    assert!(wait(2).text.starts_with("not ready: timed out"));
    let out = wait(0);
    assert!(out.text.starts_with("check-in: long"), "{}", out.text);
    assert!(
        out.text.contains("begun") && out.text.contains("run.log (7 bytes"),
        "{}",
        out.text
    );
    assert!(!out.is_error && !out.execution.observation.as_ref().unwrap().satisfied);
    assert_eq!(lock(&ring).check_in, Duration::from_secs(1));
    assert!(tool.has_live_work());
    assert!(!bg(&tool, &ws, json!({"action":"kill", "name":"long"})).is_error);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn an_idle_command_that_moved_to_the_background_wakes_the_controller_once() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    assert!(!start(&tool, &ws, "moved", "sleep 60; :").is_error);
    await_child(&tool, "moved", "sleep");
    hasten_idle(&tool, "moved");
    tool.table().procs[0].adopted = true;
    let _ = tool.drain_notifications();
    let end = Instant::now() + Duration::from_secs(20);
    while !tool.has_job_event() {
        assert!(Instant::now() < end, "no stall wake");
        std::thread::sleep(Duration::from_millis(20));
    }
    let stalls = tool.take_live_job_stalls();
    assert!(
        matches!(stalls.as_slice(), [(name, seen)] if name == "moved" && seen.contains("sleep")),
        "{stalls:?}"
    );
    assert!(!tool.has_job_event() && tool.take_live_job_stalls().is_empty());
    assert!(!bg(&tool, &ws, json!({"action":"kill", "name":"moved"})).is_error);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn idle_started_and_interactive_jobs_are_announced_once_but_servers_are_not() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let server = "exec python3 -c 'import socket,time; s=socket.socket(); s.bind((\"127.0.0.1\",0)); s.listen(); time.sleep(60)'";
    for (name, args, told) in [
        ("started", json!({"command":"sleep 60; :"}), Some("sleep")),
        (
            "stdin",
            json!({"command":"cat; :", "stdin":true}),
            Some("accepts input"),
        ),
        (
            "terminal",
            json!({"command":"cat; :", "pty":true}),
            Some("accepts input"),
        ),
        ("server", json!({"command":server}), None),
    ] {
        let mut call = json!({"action":"start", "name":name});
        call.as_object_mut()
            .unwrap()
            .extend(args.as_object().unwrap().clone());
        let out = bg(&tool, &ws, call);
        assert!(!out.is_error, "{name}: {}", out.text);
        if told == Some("sleep") {
            await_child(&tool, name, "sleep");
        }
        hasten_idle(&tool, name);
        let _ = tool.drain_notifications();
        let end = Instant::now() + Duration::from_secs(20);
        while !tool.has_job_event() {
            assert!(Instant::now() < end, "{name}: no stall event");
            std::thread::sleep(Duration::from_millis(20));
        }
        let stalls = tool.take_live_job_stalls();
        match told {
            Some(text) => assert!(
                matches!(stalls.as_slice(), [(job, seen)] if job == name && seen.contains(text)),
                "{name}: {stalls:?}"
            ),
            None => assert!(stalls.is_empty(), "{stalls:?}"),
        }
        std::thread::sleep(Duration::from_millis(2500));
        assert!(!tool.has_job_event(), "{name}: announced again");
        assert!(!bg(&tool, &ws, json!({"action":"kill", "name":name})).is_error);
        let _ = tool.drain_notifications();
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_stuck_eval_cell_is_noticed_through_its_kernel() {
    let tool = tool();
    let mut kernel = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let name = tool
        .table()
        .adopt_cell(CellJob {
            command: "eval cell".into(),
            network: false,
            kernel_pid: kernel.id(),
            work: Box::new(|cancel| {
                while !cancel.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                ToolOutput::ok(String::new())
            }),
        })
        .unwrap();
    hasten_idle(&tool, &name);
    let _ = tool.drain_notifications();
    let end = Instant::now() + Duration::from_secs(20);
    while !tool.has_job_event() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let stalls = tool.take_live_job_stalls();
    kernel.kill().unwrap();
    kernel.wait().unwrap();
    assert!(
        matches!(stalls.as_slice(), [(job, seen)] if *job == name && seen.contains("sleep")),
        "{stalls:?}"
    );
}

#[test]
fn a_masked_pipeline_status_is_explained_with_the_completion() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    assert!(!start(&tool, &ws, "masked", "cargo test --no-such-flag 2>&1 | cat").is_error);
    let out = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":"masked", "timeout":20, "until_exit":true}),
    );
    assert!(
        out.text.starts_with("ready: masked exited (exit code 0)"),
        "{}",
        out.text
    );
    assert!(
        out.text.contains("not that of `cargo test --no-such-flag"),
        "{}",
        out.text
    );
}

#[test]
fn failure_lines_cover_common_runners_without_matching_ordinary_output() {
    for line in [
        "test a::b ... FAILED",
        "FAILED tests/test_x.py::test_y - AssertionError",
        "FAIL src/app.test.ts",
        "error[E0308]: mismatched types",
        "error: could not compile `dial`",
        "thread 'main' panicked at src/main.rs:3:5:",
        "Traceback (most recent call last):",
        "npm ERR! code 1",
        "make: *** [preflight] Error 2",
        "--- FAIL: TestRead (0.04s)",
        "src/index.ts(4,9): error TS2322: Type mismatch",
        "main.c:12:7: fatal error: missing header",
        "[ERROR] Failed to execute goal",
        "BUILD FAILED in 4s",
        "npm error code ERESOLVE",
        " ERR_PNPM_NO_MATCHING_VERSION  No matching version",
        "TypeError: Cannot read properties of undefined",
        "Exception in thread \"main\" java.lang.NullPointerException",
        "panic: runtime error: index out of range",
        "fatal: unable to access repository",
        "bash: line 1: unknown: command not found",
        "bind: address already in use",
        "Segmentation fault (core dumped)",
        "1 failed, 37 passed in 2.31s",
        "✖ chromium: pending batch replacement (10060.548334ms)",
        "  ✖ nested test (0.4ms)",
        "not ok 3 - handles input",
    ] {
        assert!(FAILURE_LINE.is_match(line), "{line}");
    }
    for line in [
        "test a::b ... ok",
        "Compiling dial v0.4.6",
        "0 failed; 12 passed",
        "warning: unused import",
        "handles error: values in docs",
        "Tests run: 10, Failures: 0, Errors: 0, Skipped: 0",
        "Found 0 errors. Watching for file changes.",
        "test runtime::panic::expected ... ok",
        "warning: error handling is deprecated",
        "Press Enter to continue",
        "✔ passes (1.2ms)",
        "✖ 12 problems (0 errors, 12 warnings)",
        "ok 3 - handles input",
        "not ok 4 - later # TODO unfinished",
    ] {
        assert!(!FAILURE_LINE.is_match(line), "{line}");
    }
}

#[test]
fn timed_out_wait_summarizes_new_output_and_leaves_it_unread() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    assert!(!start(&tool, &ws, "chatty", "seq 1 40; sleep 30").is_error);
    std::thread::sleep(Duration::from_millis(500));
    let out = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":"chatty", "timeout":1}),
    );
    assert!(
        out.text.starts_with("not ready: timed out after 1s"),
        "{}",
        out.text
    );
    assert!(
        out.text.contains("bytes of new output unread") && out.text.ends_with("\n40"),
        "{}",
        out.text
    );
    assert!(!out.text.contains("\n12\n"), "{}", out.text);
    let read = bg(&tool, &ws, json!({"action":"output", "name":"chatty"}));
    assert!(read.text.contains("1\n2\n3\n"), "{}", read.text);
    assert!(!bg(&tool, &ws, json!({"action":"kill", "name":"chatty"})).is_error);
}

#[test]
fn job_observations_join_native_waves_but_launches_stay_barriers() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    for args in [
        json!({"action":"wait","name":"x"}),
        json!({"action":"output","name":"x"}),
        json!({"action":"list"}),
    ] {
        assert!(tool.resources(&ws, &args).is_some(), "{args}");
    }
    for args in [
        json!({"action":"start","command":"true"}),
        json!({"action":"kill","name":"x"}),
        json!({"action":"wait","name":"x","persist":true}),
        json!({"action":"wait","name":"x","ready":{"port":8080}}),
    ] {
        assert!(tool.resources(&ws, &args).is_none(), "{args}");
    }
}

#[test]
fn loopback_port_probes_of_unsandboxed_jobs_need_no_network_permission() {
    let loopback = "127.0.0.1:8080".parse().unwrap();
    let remote = "192.0.2.1:8080".parse().unwrap();
    let (_dir, open) = open_workspace();
    assert_eq!(port_probe_refusal(&open, loopback, false), None);
    assert!(
        port_probe_refusal(&open, remote, false).is_some_and(|why| why.contains("non-loopback"))
    );
    assert_eq!(port_probe_refusal(&open, remote, true), None);
    // Sandboxed without network the job cannot even listen, so the refusal says so.
    let (_dir, sandboxed) = workspace();
    let why = port_probe_refusal(&sandboxed, loopback, false).unwrap();
    assert!(
        why.contains("could never open") && why.contains("ready.log"),
        "{why}"
    );
    assert_eq!(port_probe_refusal(&sandboxed, loopback, true), None);
}

#[cfg(target_os = "macos")]
#[test]
fn an_unsandboxed_job_without_network_becomes_ready_on_its_own_loopback_port() {
    if !Path::new("/usr/sbin/lsof").is_file() || !Path::new("/usr/bin/python3").is_file() {
        return;
    }
    let (_dir, ws) = open_workspace();
    assert!(!network_allowed(&ws));
    let tool = tool();
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let out = bg(
        &tool,
        &ws,
        json!({"action":"start", "name":"server",
            "command": format!("exec /usr/bin/python3 -c 'import socket,time;s=socket.socket();s.bind((\"127.0.0.1\",{port}));s.listen();time.sleep(30)'"),
            "ready": {"port": port, "timeout": 20}}),
    );
    assert!(
        !out.is_error && out.text.starts_with("ready:"),
        "{}",
        out.text
    );
    assert!(out.text.contains("owned listener"), "{}", out.text);
    assert!(!bg(&tool, &ws, json!({"action":"kill", "name":"server"})).is_error);
}

#[test]
fn waits_release_the_workspace_lock_and_readiness_is_steerable() {
    let tool = tool();
    for action in ["wait", "output", "list"] {
        assert!(matches!(
            tool.concurrency(&json!({"action":action})),
            crate::tools::integrations::ext::Concurrency::Shared
        ));
    }
    assert!(matches!(
        tool.concurrency(&json!({"action":"start"})),
        crate::tools::integrations::ext::Concurrency::Exclusive
    ));
    assert!(tool.interruptible(&json!({"action":"start", "ready":{"log":"ready"}})));
    assert!(!tool.interruptible(&json!({"action":"start"})));
    assert!(tool.interruptible(&json!({"action":"start", "pty":true})));
}

#[test]
fn pty_notifications_use_job_identity_and_replace_semantics() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let out = bg(
        &tool,
        &ws,
        json!({"action":"start", "name":"terminal", "pty":true, "command":"printf 'screen-ready\\n'; sleep 30"}),
    );
    assert!(!out.is_error, "{}", out.text);
    let out = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":"terminal", "until":"screen-ready", "timeout":5}),
    );
    assert!(!out.is_error, "{}", out.text);
    let events = tool.drain_notifications();
    assert!(
        events
            .iter()
            .any(|event| event.kind == "background_progress"
                && event.name == "terminal"
                && event.text.contains("screen-ready"))
    );
    assert!(!bg(&tool, &ws, json!({"action":"kill", "name":"terminal"})).is_error);
}

#[test]
fn pty_start_observes_initial_screen_and_keeps_the_running_job() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let began = Instant::now();
    let out = bg(
        &tool,
        &ws,
        json!({"action":"start", "name":"initial-screen", "pty":true,
            "command":"printf 'initial-screen-marker\\n'; sleep 30", "timeout":0}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(
        out.text.lines().any(|line| line == "initial-screen-marker"),
        "{}",
        out.text
    );
    assert!(out.text.contains("running"), "{}", out.text);
    assert!(!out.text.contains("ready:"), "{}", out.text);
    assert!(began.elapsed() < Duration::from_secs(5), "{}", out.text);
    assert_eq!(out.data.as_ref().unwrap()["job"]["name"], "initial-screen");
    let process = out.process_outcome().unwrap();
    assert!(process.started);
    assert_eq!(process.exit_code, None);
    assert!(!process.timed_out);
    assert!(!process.output_complete);
    let integrity = out.execution.output.as_ref().unwrap();
    assert_eq!(integrity.capture, Completeness::Unknown);
    assert!(integrity.original_bytes.is_some_and(|bytes| bytes > 0));
    assert!(
        tool.jobs_view(None)
            .jobs
            .iter()
            .any(|job| job.name == "initial-screen" && job.running)
    );
    let cursor = bg(
        &tool,
        &ws,
        json!({"action":"output", "name":"initial-screen", "cursor":"start"}),
    );
    assert!(
        cursor.is_error && cursor.text.contains("session jobs with pipe output"),
        "{}",
        cursor.text
    );
    assert!(
        !bg(
            &tool,
            &ws,
            json!({"action":"kill", "name":"initial-screen"})
        )
        .is_error
    );
}

#[test]
fn pinned_pipe_input_reaches_one_instance_until_its_stdin_closes() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let start = |stdin: bool| {
        let out = bg(
            &tool,
            &ws,
            json!({"action":"start","name":"reader","stdin":stdin,
            "command":"while IFS= read -r x; do printf 'received:[%s]\\n' \"$x\"; done; sleep 60"}),
        );
        assert!(!out.is_error, "{}", out.text);
        let job = tool.jobs_view(None).jobs.remove(0);
        assert_eq!(job.stdin, stdin);
        job.instance
    };
    let first = start(true);
    tool.kill_reviewed_job("reader", first).unwrap();
    assert!(!tool.jobs_view(None).jobs[0].stdin);
    let current = start(true);
    assert!(tool.job_pipe_input("reader", first, b"stale\n").is_err());
    assert_eq!(tool.job_pipe_input("reader", current, b"current\n"), Ok(8));
    let seen = bg(
        &tool,
        &ws,
        json!({"action":"wait","name":"reader","until":"received:\\[current\\]","timeout":5}),
    );
    assert!(seen.text.contains("received:[current]"), "{}", seen.text);
    assert!(!seen.text.contains("stale"), "{}", seen.text);
    let closed = bg(&tool, &ws, json!({"action":"close_stdin","name":"reader"}));
    assert!(!closed.is_error, "{}", closed.text);
    let job = tool.jobs_view(None).jobs.remove(0);
    assert!(job.running && !job.stdin);
    assert!(tool.job_pipe_input("reader", current, b"late\n").is_err());

    tool.kill_reviewed_job("reader", current).unwrap();
    let plain = start(false);
    assert!(tool.job_pipe_input("reader", plain, b"x\n").is_err());
}

#[test]
fn pinned_pty_input_does_not_follow_reused_job_name() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let start = || {
        let out = bg(
            &tool,
            &ws,
            json!({"action":"start","name":"echo-pty","pty":true,
            "command":"printf 'waiting-marker\\n'; while IFS= read -r x; do printf 'received:[%s]\\n' \"$x\"; done","ready":{"log":"waiting-marker","timeout":5}}),
        );
        assert!(!out.is_error, "{}", out.text);
        tool.job_pty_view("echo-pty", None).unwrap()
    };
    let first = start();
    assert!(first.text.contains("waiting-marker"));
    let first_stop = tool.jobs_view(None).jobs[0].instance;
    tool.kill_reviewed_job("echo-pty", first_stop).unwrap();
    let current = start();
    assert!(tool.kill_reviewed_job("echo-pty", first_stop).is_err());
    assert_ne!(first.instance, current.instance);
    assert!(
        tool.job_pty_view("echo-pty", Some(&first.instance))
            .is_err()
    );
    assert!(
        tool.job_pty_input("echo-pty", &first.instance, b"stale\r")
            .is_err()
    );
    assert_eq!(
        tool.job_pty_input("echo-pty", &current.instance, b"current\r")
            .unwrap(),
        8
    );
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let view = tool
            .job_pty_view("echo-pty", Some(&current.instance))
            .unwrap();
        assert!(!view.text.contains("stale"), "{}", view.text);
        if view.text.contains("received:[current]") {
            break;
        }
        assert!(Instant::now() < end, "{}", view.text);
        wake::wait_past(
            wake::generation(),
            Some((Instant::now() + Duration::from_millis(20)).min(end)),
        );
    }
}

#[test]
fn pty_start_reports_early_exit_with_output_and_retains_its_handle() {
    for (command, code) in [
        ("printf 'startup-exit-marker\\n'; exit 0", 0),
        ("printf 'startup-exit-marker\\n' >&2; exit 7", 7),
    ] {
        let (_dir, ws) = open_workspace();
        let tool = tool();
        let out = bg(
            &tool,
            &ws,
            json!({"action":"start", "name":"early-exit", "pty":true, "command":command}),
        );
        assert_eq!(out.is_error, code != 0, "{}", out.text);
        assert!(
            out.text.lines().any(|line| line == "startup-exit-marker"),
            "{}",
            out.text
        );
        assert!(
            out.text.contains(&format!("exit code {code}")),
            "{}",
            out.text
        );
        assert!(!out.text.contains("ready:"), "{}", out.text);
        assert_eq!(out.data.as_ref().unwrap()["job"]["name"], "early-exit");
        let process = out.process_outcome().unwrap();
        assert!(process.started);
        assert_eq!(process.exit_code, Some(code));
        assert!(process.output_complete, "{process:?}");
        let integrity = out.execution.output.as_ref().unwrap();
        assert_eq!(integrity.capture, Completeness::Complete);
        assert_eq!(integrity.presentation, Completeness::Partial);
        let reread = bg(&tool, &ws, json!({"action":"output", "name":"early-exit"}));
        assert!(
            reread.text.contains("startup-exit-marker"),
            "{}",
            reread.text
        );
        assert_eq!(reread.process_outcome().unwrap().exit_code, Some(code));
    }
}

#[test]
fn pty_start_is_refused_when_no_pty_is_configured() {
    let (_dir, ws) = open_workspace();
    let tool = Background {
        table: Mutex::new(Table::default()),
        interrupt: AtomicBool::new(false),
        pty_allowed: false,
        unattended: AtomicBool::new(false),
    };
    let out = bg(
        &tool,
        &ws,
        json!({"action": "start", "name": "p", "command": "true", "pty": true}),
    );
    assert!(out.is_error, "{}", out.text);
    assert!(out.text.contains("--no-pty"), "{}", out.text);
    assert!(tool.table().procs.is_empty());
    assert!(out.execution.shell_launch.is_none());
}

#[test]
fn pty_capture_survives_gaps_between_output() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let started = bg(
        &tool,
        &ws,
        json!({"action": "start", "name": "delayed-pty", "pty": true,
            "command": "sleep 0.05; printf 'ready\\n'; sleep 0.05; printf 'done\\n'"}),
    );
    assert!(!started.is_error, "{}", started.text);
    let finished = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "delayed-pty", "timeout": 5}),
    );
    assert!(!finished.is_error, "{}", finished.text);
    assert!(finished.text.contains("exit code 0"), "{}", finished.text);
    let captured = bg(
        &tool,
        &ws,
        json!({"action": "output", "name": "delayed-pty"}),
    );
    assert!(!captured.is_error, "{}", captured.text);
    assert!(
        captured.text.contains("ready") && captured.text.contains("done"),
        "{}",
        captured.text
    );
    assert!(
        !captured.text.contains("output capture error"),
        "{}",
        captured.text
    );
}

#[cfg(unix)]
#[test]
fn pty_background_jobs_apply_workspace_resource_limits() {
    let (_dir, ws) = open_workspace();
    let ws = ws.with_resource_limits(crate::platform::process::ResourceLimits {
        max_open_files: Some(64),
        ..Default::default()
    });
    let tool = tool();
    let started = bg(
        &tool,
        &ws,
        json!({"action": "start", "name": "limited-pty", "pty": true, "command": "ulimit -n"}),
    );
    assert!(!started.is_error, "{}", started.text);
    let finished = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "limited-pty", "timeout": 5}),
    );
    assert!(!finished.is_error, "{}", finished.text);
    let output = bg(
        &tool,
        &ws,
        json!({"action": "output", "name": "limited-pty"}),
    );
    let reported = output
        .text
        .split_whitespace()
        .filter_map(|tok| tok.parse::<u64>().ok())
        .find(|&n| n <= 64);
    assert!(
        reported.is_some(),
        "expected PTY job ulimit -n <= 64, got: {}",
        output.text
    );
}

#[test]
fn job_cards_say_what_the_job_runs() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let card = |args: Value| {
        let view = tool.render_call(&args);
        (view.label, view.target)
    };
    let owned = |label: &str, target: &str| (label.to_owned(), target.to_owned());
    assert_eq!(
        card(json!({"action": "wait", "name": "bg1"})),
        owned("Wait for", "bg1"),
        "an unknown job keeps its id"
    );
    let started = start(&tool, &ws, "tests", "sleep 30 &&\n  echo done");
    assert!(!started.is_error, "{}", started.text);
    for (args, label) in [
        (json!({"action": "wait", "name": "tests"}), "Wait for"),
        (json!({"action": "wait"}), "Wait for"),
        (json!({"action": "output", "name": "tests"}), "Check"),
        (json!({"action": "kill", "job": "tests"}), "Stop"),
    ] {
        assert_eq!(
            card(args),
            owned(label, "tests · sleep 30 && echo done"),
            "{label}"
        );
    }
    assert_eq!(
        card(json!({"action": "wait", "name": "tests", "persist": true})),
        owned("Wait for", "tests"),
        "a durable job of the same name may run something else"
    );
    assert_eq!(
        card(json!({"action": "kill", "all": true})),
        owned("Stop", "all jobs")
    );
    assert_eq!(
        card(json!({"action": "list"})),
        owned("List", "background jobs")
    );
}

fn start(tool: &Background, ws: &Workspace, name: &str, command: &str) -> ToolOutput {
    bg(
        tool,
        ws,
        json!({"action": "start", "name": name, "command": command}),
    )
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal zero is an existence query with scalar arguments; it cannot
    // deliver a signal even if this fixture's PID has already disappeared.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Wait for `pid` to disappear (it is reparented to launchd once killed, which reaps it).
fn gone_soon(pid: i32) -> bool {
    for _ in 0..200 {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// The number after `marker` on the matched line (`> ...`) of a `wait` result.
fn pid_from(text: &str, marker: &str) -> i32 {
    let line = text
        .lines()
        .find(|l| l.starts_with("> "))
        .unwrap_or_else(|| panic!("no match line in {text:?}"));
    let rest = &line[line
        .find(marker)
        .unwrap_or_else(|| panic!("no {marker:?} in {line:?}"))
        + marker.len()..];
    rest.split_whitespace().next().unwrap().parse().unwrap()
}

#[test]
fn start_output_wait_and_kill() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let started = start(
        &tool,
        &ws,
        "ticker",
        "echo tick 1; sleep 0.2; echo tick 2; sleep 30",
    );
    assert!(!started.is_error, "{}", started.text);

    let wait = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "ticker", "until": "tick \\d+$", "timeout": 10}),
    );
    assert!(
        !wait.is_error && wait.text.starts_with("ready:"),
        "{}",
        wait.text
    );

    let wait = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "ticker", "until": "tick 2", "timeout": 10}),
    );
    assert!(wait.text.contains("> tick 2"), "{}", wait.text);

    let first = bg(&tool, &ws, json!({"action": "output", "name": "ticker"}));
    assert!(
        first.text.contains("tick 1\ntick 2\n") && first.text.contains("running"),
        "{}",
        first.text
    );
    let second = bg(&tool, &ws, json!({"action": "output", "name": "ticker"}));
    assert!(second.text.contains("(no new output)"), "{}", second.text);

    let list = bg(&tool, &ws, json!({"action": "list"}));
    assert!(
        list.text.contains("ticker") && list.text.contains("1 running"),
        "{}",
        list.text
    );

    let killed = bg(&tool, &ws, json!({"action": "kill", "name": "ticker"}));
    assert!(
        !killed.is_error && killed.text.contains("terminal history and output retained"),
        "{}",
        killed.text
    );
    let retained = bg(&tool, &ws, json!({"action": "output", "name": "ticker"}));
    assert!(!retained.is_error, "{}", retained.text);
    let view = tool.jobs_view(Some("ticker"));
    assert_eq!(view.jobs.len(), 1);
    assert!(view.jobs[0].stop_requested);
    assert!(!view.jobs[0].running);
    assert!(!view.jobs[0].process_outcome.as_ref().unwrap().cancelled);
    assert!(view.screen.iter().any(|line| line.contains("tick 1")));
    tool.dismiss_job("ticker").unwrap();
    assert!(tool.jobs_view(None).jobs.is_empty());
}

#[test]
fn tail_returns_last_lines_of_new_output_only() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    start(&tool, &ws, "t", "printf 'a\\nb\\nc\\nd\\n'; sleep 30");
    bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "t", "until": "^d$", "timeout": 10}),
    );
    let out = bg(
        &tool,
        &ws,
        json!({"action": "output", "name": "t", "tail": 2}),
    );
    // The attachment receipt follows the captured output and is not a tail line.
    let body: Vec<_> = out.text.lines().skip(1).take(2).collect();
    assert_eq!(body, ["c", "d"], "{}", out.text);
    assert!(!out.text.contains("b\n"), "{}", out.text);
    let again = bg(&tool, &ws, json!({"action": "output", "name": "t"}));
    assert!(again.text.contains("(no new output)"), "{}", again.text);
}

#[test]
fn wait_without_pattern_returns_at_exit_with_status() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    start(&tool, &ws, "quick", "echo hi; exit 3");
    let wait = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "quick", "timeout": 10}),
    );
    // The exit result carries the output, so no separate `output` round trip is needed.
    assert!(
        !wait.is_error && wait.text.contains("exit code 3") && wait.text.contains("hi\n"),
        "{}",
        wait.text
    );
    assert_eq!(
        wait.execution.observation.as_ref().unwrap().kind,
        ObservationKind::Wait
    );
    assert!(wait.execution.observation.as_ref().unwrap().satisfied);
    assert_eq!(wait.execution.process.as_ref().unwrap().exit_code, Some(3));
    assert_eq!(wait.data.as_ref().unwrap()["process"]["exit_code"], 3);
    let jobs = tool.jobs_view(None).jobs;
    assert_eq!(jobs[0].status, "exited (exit code 3)");
    assert_eq!(
        jobs[0].process_outcome.as_ref(),
        wait.execution.process.as_ref()
    );
    // `output` shares the model-visible cursor: nothing is repeated, but the status still is.
    let out = bg(&tool, &ws, json!({"action": "output", "name": "quick"}));
    assert!(
        out.text.contains("(no new output)") && out.text.contains("exited (exit code 3)"),
        "{}",
        out.text
    );
}

#[test]
fn failed_completion_wait_keeps_the_diagnostic_and_saved_log() {
    use std::os::unix::fs::PermissionsExt;

    let (dir, ws) = open_workspace();
    let storage = tempfile::tempdir().unwrap();
    let ws =
        ws.with_artifacts(crate::storage::artifact::ArtifactStore::new(storage.path()).unwrap());
    let cargo = dir.path().join("cargo");
    let diagnostic = "error[E0425]: missing receipt_fixture";
    fs::write(&cargo, "#!/bin/sh\ncat \"$2\"\nexit 101\n").unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let tool = tool();

    for (name, repeats) in [("ring", 4000), ("artifact", 15000)] {
        let log = format!(
            "{diagnostic}\n  --> src/lib.rs:8:2\n{}last line\n",
            "ordinary build output\n".repeat(repeats)
        );
        let file = format!("{name}.log");
        fs::write(dir.path().join(&file), &log).unwrap();
        let command = format!("{} build {file}", cargo.display());
        assert!(!start(&tool, &ws, name, &command).is_error);

        let wait = bg(
            &tool,
            &ws,
            json!({"action":"wait", "name":name, "until_exit":true, "timeout":5}),
        );
        assert!(!wait.is_error, "{}", wait.text);
        assert!(wait.execution.observation.as_ref().unwrap().satisfied);
        assert_eq!(
            wait.execution.process.as_ref().unwrap().exit_code,
            Some(101)
        );
        assert_eq!(wait.data.as_ref().unwrap()["process"]["exit_code"], 101);
        let index = &wait.data.as_ref().unwrap()["output_index"];
        assert_eq!(index["signals"]["compiler_error"]["lines"], json!([1]));
        assert_eq!(index["scanned_lines"], repeats + 3);
        assert_eq!(index["partial"], false);
        let integrity = wait.execution.output.as_ref().unwrap();
        assert_eq!(integrity.capture, Completeness::Complete);
        assert_eq!(integrity.retention, Completeness::Complete);
        assert_eq!(integrity.presentation, Completeness::Partial);
        let uri = integrity.artifact.as_ref().unwrap();
        assert!(wait.text.contains(&format!("[complete output: {uri}]")));
        let stored = storage
            .path()
            .join(uri.strip_prefix("artifact://").unwrap());
        assert_eq!(fs::read_to_string(stored).unwrap(), log);
        assert!(
            wait.text.contains(diagnostic),
            "{name}: wait dropped the actionable failure line"
        );
        if name == "ring" {
            assert!(wait.text.contains("src/lib.rs:8:2"));
        }
        assert!(wait.text.contains("last line"));
        assert!(wait.text.len() < 40 * 1024);

        let output = bg(&tool, &ws, json!({"action":"output", "name":name}));
        assert!(output.text.contains("(no new output)"));
        let receipt = bg(
            &tool,
            &ws,
            json!({"action":"wait", "name":name, "until_exit":true, "timeout":5}),
        );
        assert!(receipt.execution.observation.as_ref().unwrap().satisfied);
        assert_eq!(receipt.data.as_ref().unwrap()["process"]["exit_code"], 101);
        assert_eq!(
            receipt.execution.output.as_ref().unwrap().artifact.as_ref(),
            Some(uri)
        );
        assert!(receipt.text.contains(diagnostic));
        assert!(receipt.text.contains("(no new output)"));
    }
}

#[test]
fn wait_after_output_returns_only_unread_output() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    start(&tool, &ws, "two", "echo first; sleep 0.3; echo second");
    bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "two", "until": "^first$", "timeout": 10}),
    );
    bg(&tool, &ws, json!({"action": "output", "name": "two"}));
    let wait = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "two", "timeout": 10}),
    );
    assert!(
        wait.text.starts_with("ready: two exited (exit code 0)")
            && wait.text.contains("second\n")
            && !wait.text.contains("first"),
        "{}",
        wait.text
    );
}

#[test]
fn wait_reports_timeout_and_early_exit_as_not_ready() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    start(&tool, &ws, "idle", "echo waiting-for-input >&2; sleep 30");
    let timed = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "idle", "until": "never", "timeout": 1}),
    );
    assert!(
        !timed.is_error && timed.text.starts_with("not ready: timed out after 1s"),
        "{}",
        timed.text
    );
    assert!(
        timed.text.contains("bytes of new output unread")
            && timed.text.ends_with("waiting-for-input"),
        "{}",
        timed.text
    );
    assert!(!timed.execution.observation.as_ref().unwrap().satisfied);
    assert_eq!(timed.process_outcome().unwrap().exit_code, None);
    // A timed-out wait only previews new output; `output` still returns it.
    let after = bg(&tool, &ws, json!({"action":"output", "name":"idle"}));
    assert!(after.text.contains("waiting-for-input\n"), "{}", after.text);
    // A short bounded wait gives no hint; only a wait that used the whole cap points at timeout 0.
    assert!(!timed.text.contains("timeout: 0"), "{}", timed.text);
    assert_eq!(
        capped_wait_hint("ci", MAX_WAIT_SECS - 1, false, false, false),
        None
    );
    assert_eq!(
        capped_wait_hint("ci", MAX_WAIT_SECS, true, false, false),
        None
    );
    let exits =
        capped_wait_hint("ci", MAX_WAIT_SECS, false, false, false).expect("capped wait hint");
    assert!(
        exits.contains("without `timeout`")
            && exits.contains("returns when ci exits or prints a failure line"),
        "{exits}"
    );
    let ready =
        capped_wait_hint("web", MAX_WAIT_SECS, false, true, false).expect("capped wait hint");
    assert!(
        ready.contains("`timeout: 0`") && ready.contains("returns when web is ready or exits"),
        "{ready}"
    );
    let completion = capped_wait_hint("ci", MAX_WAIT_SECS, false, false, true).unwrap();
    assert!(completion.contains("`until_exit: true`") && !completion.contains("failure line"));

    start(&tool, &ws, "dies", "echo nothing useful; exit 3");
    let early = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "dies", "until": "listening", "timeout": 10}),
    );
    assert!(
        early.is_error && early.text.contains("before /listening/"),
        "{}",
        early.text
    );
}

#[test]
fn wait_treats_clean_exit_before_pattern_as_finished_not_failed() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    start(&tool, &ws, "suite", "echo 32 passed");
    let done = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "suite", "until": "exit", "timeout": 10}),
    );
    assert!(!done.is_error, "{}", done.text);
    assert!(
        done.text
            .starts_with("finished: suite exited (exit code 0) without matching /exit/")
            && done.text.contains("32 passed"),
        "{}",
        done.text
    );
}

#[test]
fn bad_arguments_are_errors() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    for args in [
        json!({"action": "dance"}),
        json!({"action":"start","command":"true","until_exit":true}),
        json!({"action":"wait","name":"nope","persist":true,"until_exit":true}),
        json!({"action": "start"}),
        json!({"action": "start", "command": "  "}),
        json!({"action": "start", "command": "true", "name": "has space"}),
        json!({"action": "wait", "name": "nope"}),
        json!({"action": "kill"}),
        json!({"action": "kill", "name": "x", "all": true}),
        json!({"action": "output", "name": "nope", "tail": 0}),
    ] {
        let out = bg(&tool, &ws, args.clone());
        assert!(out.is_error, "{args} -> {}", out.text);
    }
    start(&tool, &ws, "p", "sleep 30");
    let bad = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "p", "until": "(", "timeout": 1}),
    );
    assert!(
        bad.is_error && bad.text.contains("valid regex"),
        "{}",
        bad.text
    );
    for args in [
        json!({"action":"wait","name":"p","until_exit":true,"until":"ready"}),
        json!({"action":"wait","name":"p","until_exit":true,"ready":{"log":"ready"}}),
    ] {
        let out = bg(&tool, &ws, args);
        assert!(
            out.is_error && out.text.contains("cannot be combined"),
            "{}",
            out.text
        );
    }
}

#[test]
fn output_buffer_is_bounded_and_reports_discarded_bytes() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    start(
        &tool,
        &ws,
        "flood",
        "head -c 1000000 /dev/zero | tr '\\0' x; echo; echo END",
    );
    let wait = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "flood", "timeout": 20}),
    );
    // Wait for exit, not a regex past the bounded readiness observation window.
    // The exit result uses the same bounded unread-output renderer as `output`.
    assert!(
        !wait.is_error && wait.text.starts_with("ready:"),
        "{}",
        wait.text
    );
    {
        let table = tool.table();
        let ring = lock(&table.procs[0].ring);
        assert!(ring.total > 1_000_000);
        assert_eq!(ring.text().len(), MAX_BUFFER);
    }
    let out = wait;
    assert!(
        out.text.len() < MAX_OUTPUT + 512,
        "{} bytes",
        out.text.len()
    );
    assert!(
        out.text.contains("bytes of earlier output were discarded") && out.text.contains("END"),
        "{}",
        &out.text[..200]
    );
}

#[test]
fn ring_keeps_newest_bytes_and_tracks_what_was_lost() {
    let mut ring = Ring::new(8);
    ring.push(b"0123");
    ring.push(b"456789");
    assert_eq!(ring.text(), "23456789");
    assert_eq!(ring.since(0), (b"23456789".to_vec(), 2));
    assert_eq!(ring.since(5), (b"56789".to_vec(), 0));
    ring.push(b"abcdefghijkl");
    assert_eq!(ring.text(), "efghijkl");
    assert_eq!(ring.total, 22);
    assert_eq!(ring.since(ring.total), (Vec::new(), 0));
}

#[test]
fn ring_oldest_since_reads_forward_and_reports_only_discarded_bytes() {
    let mut ring = Ring::new(8);
    ring.push(b"0123456789");
    assert_eq!(ring.oldest_since(0, 3), (b"234".to_vec(), 2));
    assert_eq!(ring.oldest_since(4, 3), (b"456".to_vec(), 0));
    assert_eq!(ring.oldest_since(7, 100), (b"789".to_vec(), 0));
    assert_eq!(ring.oldest_since(ring.total, 4), (Vec::new(), 0));
}

#[test]
fn terminal_ring_renders_the_current_screen_not_the_byte_stream() {
    let mut ring = Ring::terminal(64, 3, 20);
    ring.push(b"\x1b[31mhi\x1b[0m\r\nthere");
    assert_eq!(ring.screen_text().as_deref(), Some("hi\nthere"));
    ring.push(b"\x1b[2J\x1b[Hnew");
    assert_eq!(ring.screen_text().as_deref(), Some("new"));
    assert_eq!(ring.total, 28, "raw bytes still count every write");
    assert!(Ring::new(8).screen_text().is_none());
}

#[test]
fn terminal_match_text_drops_escapes_and_crlf() {
    assert_eq!(
        plain_terminal("\x1b[31mred\x1b[0m\r\nok\x1b]0;t\x07!\rover"),
        "red\nok!over"
    );
    let pattern = compile("ready$").unwrap();
    let ring = Mutex::new(Ring::terminal(64, 3, 20));
    lock(&ring).push(b"\x1b[1mready\x1b[0m\r\n");
    let mut scanned = ReadinessScan::default();
    assert_eq!(
        find_match(&ring, true, &pattern, &mut scanned)
            .unwrap()
            .as_deref(),
        Some("ready")
    );
}

#[test]
fn readiness_scan_keeps_split_regex_utf8_and_terminal_sequences() {
    let ring = Mutex::new(Ring::terminal(128, 3, 20));
    let pattern = compile("(?s)\\Aready\\n.*café\\z").unwrap();
    let mut scan = ReadinessScan::default();
    lock(&ring).push(b"\x1b[3");
    assert_eq!(find_match(&ring, true, &pattern, &mut scan).unwrap(), None);
    lock(&ring).push(b"1mready\x1b[0m\r\ncaf\xc3");
    assert_eq!(find_match(&ring, true, &pattern, &mut scan).unwrap(), None);
    lock(&ring).push(b"\xa9");
    assert_eq!(
        find_match(&ring, true, &pattern, &mut scan)
            .unwrap()
            .as_deref(),
        Some("ready\ncafé")
    );
    let copied = scan.raw.clone();
    assert_eq!(find_match(&ring, true, &pattern, &mut scan).unwrap(), None);
    assert_eq!(scan.raw, copied, "unchanged output is not recopied");
}

#[test]
fn readiness_scan_reports_ring_loss_and_its_own_observation_limit() {
    let pattern = compile("never-ready").unwrap();
    let ring = Mutex::new(Ring::new(8));
    lock(&ring).push(b"ready followed by enough output to evict the banner");
    let error = find_match(&ring, false, &pattern, &mut ReadinessScan::default()).unwrap_err();
    assert!(
        error.contains("overrun") && error.contains("bytes missed"),
        "{error}"
    );

    let ring = Mutex::new(Ring::new(table::MAX_BUFFER));
    let mut scan = ReadinessScan::default();
    lock(&ring).push(&vec![b'x'; table::MAX_BUFFER]);
    assert_eq!(find_match(&ring, false, &pattern, &mut scan).unwrap(), None);
    lock(&ring).push(b"x");
    let error = find_match(&ring, false, &pattern, &mut scan).unwrap_err();
    assert!(error.contains("observation exceeded"), "{error}");
    assert_eq!(scan.raw.len(), table::MAX_BUFFER);
}

#[test]
fn readiness_scan_recovers_from_ring_overrun_using_spool_file() {
    let (_dir, ws) = open_workspace();
    let artifacts = tempfile::tempdir().unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(artifacts.path()).unwrap();
    let ws = ws.with_artifacts(store);
    let store = ws.artifacts().expect("artifact store");
    let mut spool = store.spool().expect("spool");
    let ring = Mutex::new(Ring::new(64));
    lock(&ring).spool_path = Some(spool.path().to_path_buf());
    let banner = b"early-banner: READY_MARKER\n";
    let filler = vec![b'x'; 256];
    use std::io::Write;
    spool.write_all(banner).unwrap();
    spool.write_all(&filler).unwrap();
    lock(&ring).push(banner);
    lock(&ring).push(&filler);
    let pattern = compile("READY_MARKER").unwrap();
    let mut scan = ReadinessScan::default();
    let found = find_match_with_store(&ring, false, &pattern, &mut scan, Some(store)).unwrap();
    assert_eq!(found.as_deref(), Some("early-banner: READY_MARKER"));
    drop(spool);
}

#[test]
fn kill_takes_down_the_whole_process_group() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    start(
        &tool,
        &ws,
        "tree",
        "sh -c 'echo child $$; exec sleep 300' & wait",
    );
    let wait = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "tree", "until": "child \\d+", "timeout": 10}),
    );
    let child = pid_from(&wait.text, "child ");
    assert!(alive(child));
    bg(&tool, &ws, json!({"action": "kill", "name": "tree"}));
    assert!(gone_soon(child), "grandchild {child} survived kill");
}

#[test]
fn dropping_the_tool_kills_every_process_and_its_children() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let mut pids = Vec::new();
    for name in ["one", "two"] {
        start(
            &tool,
            &ws,
            name,
            "sh -c 'echo child $$; exec sleep 300' & wait",
        );
        let wait = bg(
            &tool,
            &ws,
            json!({"action": "wait", "name": name, "until": "child \\d+", "timeout": 10}),
        );
        pids.push(pid_from(&wait.text, "child "));
        pids.push(tool.table().procs.last().unwrap().pid as i32);
    }
    assert!(pids.iter().all(|&pid| alive(pid)));
    drop(tool);
    for pid in pids {
        assert!(gone_soon(pid), "process {pid} outlived the tool");
    }
}

#[test]
fn a_finished_leader_takes_its_stragglers_with_it() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    start(
        &tool,
        &ws,
        "leaky",
        // Ensure the child has started and reported its real PID before the leader exits.
        // Brush schedules asynchronous lists as tasks rather than exposing a synchronous $!.
        "sh -c 'echo child $$; echo ready > child.started; exec sleep 300' & until [ -s child.started ]; do sleep 0.01; done",
    );
    let wait = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "leaky", "until": "child \\d+", "timeout": 10}),
    );
    let child = pid_from(&wait.text, "child ");
    bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "leaky", "timeout": 10}),
    );
    assert!(
        gone_soon(child),
        "straggler {child} outlived its finished leader"
    );
}

#[test]
fn process_cap_and_unique_names_are_enforced() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    for i in 0..MAX_PROCESSES {
        let out = start(&tool, &ws, &format!("p{i}"), "sleep 30");
        assert!(!out.is_error, "{}", out.text);
    }
    let over = start(&tool, &ws, "extra", "sleep 30");
    assert!(
        over.is_error && over.text.contains("already running"),
        "{}",
        over.text
    );
    let dup = start(&tool, &ws, "p0", "sleep 30");
    assert!(dup.is_error, "{}", dup.text);

    // Killing one frees a slot; unnamed starts get generated unique names.
    bg(&tool, &ws, json!({"action": "kill", "name": "p0"}));
    let auto = bg(
        &tool,
        &ws,
        json!({"action": "start", "command": "sleep 30"}),
    );
    assert!(
        !auto.is_error && auto.text.starts_with("started bg1 "),
        "{}",
        auto.text
    );
    let killed = bg(&tool, &ws, json!({"action": "kill", "all": true}));
    assert!(
        killed.text.contains("stop requested for 8 running"),
        "{}",
        killed.text
    );
    assert!(!tool.has_live_work());
    let jobs = tool.jobs_view(None).jobs;
    assert!(jobs.len() <= 8);
    assert!(jobs.iter().all(|job| !job.running && job.stop_requested));
}

#[test]
fn a_finished_name_can_be_reused_and_old_entries_are_pruned() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let mut old_cursor = None;
    let mut previous = None;
    for round in 1..=2 {
        let started = start(&tool, &ws, "job", &format!("echo round {round}"));
        let id = started.data.as_ref().unwrap()["execution_id"]
            .as_str()
            .unwrap();
        assert_ne!(previous.as_deref(), Some(id));
        previous = Some(id.to_owned());
        if let Some(cursor) = old_cursor.take() {
            let stale = bg(
                &tool,
                &ws,
                json!({"action":"output", "name":"job", "cursor":cursor}),
            );
            assert!(
                stale.is_error && stale.text.contains("different or replaced job"),
                "{}",
                stale.text
            );
            assert!(!stale.text.contains("round 2"));
        }
        let wait = bg(
            &tool,
            &ws,
            json!({"action": "wait", "name": "job", "timeout": 10}),
        );
        assert!(
            wait.text.contains(&format!("round {round}"))
                && !wait.text.contains(&format!("round {}", 3 - round)),
            "{}",
            wait.text
        );
        let output = bg(
            &tool,
            &ws,
            json!({"action":"output", "name":"job", "cursor":"start"}),
        );
        assert!(
            !output.is_error && output.text.contains("(no new output)"),
            "{}",
            output.text
        );
        assert_eq!(wait.data.as_ref().unwrap()["execution_id"], id);
        assert_eq!(output.data.as_ref().unwrap()["execution_id"], id);
        old_cursor = Some(
            output.data.unwrap()["next_cursor"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    for i in 0..20 {
        start(&tool, &ws, &format!("short{i}"), "true");
        bg(
            &tool,
            &ws,
            json!({"action": "wait", "name": format!("short{i}"), "timeout": 10}),
        );
    }
    assert!(tool.table().procs.len() <= 8);
}

#[test]
fn cwd_must_stay_inside_the_workspace() {
    let (dir, ws) = open_workspace();
    fs::create_dir(dir.path().join("sub")).unwrap();
    let tool = tool();
    let ok = bg(
        &tool,
        &ws,
        json!({"action": "start", "name": "pwd", "command": "pwd; sleep 30", "cwd": "sub"}),
    );
    assert!(!ok.is_error, "{}", ok.text);
    let wait = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "pwd", "until": "/sub$", "timeout": 10}),
    );
    assert!(wait.text.starts_with("ready:"), "{}", wait.text);
    for cwd in ["../elsewhere", "/etc", "missing"] {
        let out = bg(
            &tool,
            &ws,
            json!({"action": "start", "command": "true", "cwd": cwd}),
        );
        assert!(out.is_error, "{cwd}: {}", out.text);
    }
}

#[test]
fn approval_is_needed_to_start_and_kill_only() {
    let tool = tool();
    for (action, approval) in [
        ("start", true),
        ("kill", true),
        ("list", false),
        ("output", false),
        ("wait", false),
        ("bogus", true),
    ] {
        assert_eq!(
            tool.needs_approval(&json!({"action": action})),
            approval,
            "{action}"
        );
    }
    assert!(tool.needs_approval(&json!({})));
}

#[test]
fn start_refuses_when_no_sandbox_is_available() {
    let (_dir, ws) = workspace();
    let ws = ws.with_sandbox(Sandbox::Unavailable("test says no".to_string()));
    let tool = tool();
    let out = start(&tool, &ws, "never", "touch ran.txt");
    assert!(
        out.is_error && out.text.contains("test says no"),
        "{}",
        out.text
    );
    assert!(tool.table().procs.is_empty());
}

#[cfg(target_os = "macos")]
fn require_sandbox() -> bool {
    match Sandbox::detect().available() {
        Ok(()) => true,
        Err(reason) => {
            eprintln!("skipping: sandbox-exec unavailable: {reason}");
            false
        }
    }
}

/// A process under `ws` must write inside the workspace but not outside it.
#[cfg(target_os = "macos")]
fn assert_confined(dir: &Path, ws: &Workspace) {
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("pwn");
    let tool = tool();
    let script = format!(
        "echo inside > made.txt; echo pwn > '{}'; echo finished",
        target.display()
    );
    start(&tool, ws, "jail", &script);
    let wait = bg(
        &tool,
        ws,
        json!({"action": "wait", "name": "jail", "until": "^finished$", "timeout": 20}),
    );
    assert!(wait.text.starts_with("ready:"), "{}", wait.text);
    assert_eq!(
        fs::read_to_string(dir.join("made.txt")).unwrap(),
        "inside\n"
    );
    assert!(
        !target.exists(),
        "background process wrote outside the workspace"
    );
    let out = bg(&tool, ws, json!({"action": "output", "name": "jail"}));
    assert!(
        out.text.to_lowercase().contains("not permitted") || out.text.contains("denied"),
        "{}",
        out.text
    );
}

#[cfg(target_os = "macos")]
#[test]
fn strict_sandbox_confines_background_writes() {
    if !require_sandbox() {
        return;
    }
    let (dir, ws) = workspace();
    assert_confined(dir.path(), &ws);
}

#[cfg(target_os = "macos")]
#[test]
fn dev_sandbox_confines_background_writes() {
    if !require_sandbox() {
        return;
    }
    let (dir, ws) = workspace();
    let policy = Policy::Dev {
        deny_read: Vec::new(),
        extra_write: Vec::new(),
        allow_network: false,
        serial_ports: false,
    };
    let sandbox = Sandbox::probe_policy(dir.path(), &policy);
    if let Err(reason) = sandbox.available() {
        eprintln!("skipping: dev sandbox unavailable: {reason}");
        return;
    }
    assert_confined(dir.path(), &ws.with_policy(policy).with_sandbox(sandbox));
}

#[test]
fn heartbeat_emits_start_live_deltas_then_completion_once() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    start(
        &tool,
        &ws,
        "live",
        "printf 'first\\n'; sleep 0.3; printf 'last\\n'",
    );
    let mut events = tool.drain_notifications();
    assert_eq!(events.first().unwrap().kind, "start");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let seen = super::wake::generation();
        let next = tool.drain_notifications();
        let complete = next.iter().any(|event| event.kind == "complete");
        events.extend(next);
        if complete {
            break;
        }
        assert!(Instant::now() < deadline, "never received completion");
        super::wake::wait_past(seen, Some(deadline));
    }
    let output: String = events
        .iter()
        .filter(|event| event.kind == "background_output")
        .map(|event| event.text.as_str())
        .collect();
    assert_eq!(output, "first\nlast\n");
    assert_eq!(events.last().unwrap().kind, "complete");
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == "complete")
            .count(),
        1
    );
    assert!(
        tool.drain_notifications().is_empty(),
        "heartbeat repeated old output/completion"
    );
    // Heartbeat consumption must not advance the explicit model-facing output cursor.
    let out = bg(&tool, &ws, json!({"action": "output", "name": "live"}));
    assert!(out.text.contains("first\nlast\n"), "{}", out.text);
}

#[test]
fn background_complete_artifact_preserves_discarded_middle() {
    let (_dir, ws) = open_workspace();
    let artifacts = tempfile::tempdir().unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(artifacts.path()).unwrap();
    let ws = ws.with_artifacts(store);
    let tool = tool();
    start(
        &tool,
        &ws,
        "large",
        "printf 'START\\n'; head -c 1048576 /dev/zero; printf '\\nMIDDLE\\n'; head -c 1048576 /dev/zero; printf '\\nEND\\n'",
    );
    let wait = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "large", "timeout": 10}),
    );
    assert!(!wait.is_error, "{}", wait.text);
    let out = bg(&tool, &ws, json!({"action": "output", "name": "large"}));
    assert!(!out.text.contains("MIDDLE") && out.text.len() < MAX_OUTPUT + 400);
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let seen = super::wake::generation();
        events.extend(tool.drain_notifications());
        if events.iter().any(|event| event.kind == "complete") {
            break;
        }
        assert!(Instant::now() < deadline, "artifact never finished");
        super::wake::wait_past(seen, Some(deadline));
    }
    let complete = events
        .iter()
        .find(|event| event.kind == "complete")
        .unwrap();
    let uri = complete.artifact.as_ref().unwrap();
    let bytes = fs::read(
        artifacts
            .path()
            .join(uri.strip_prefix("artifact://").unwrap()),
    )
    .unwrap();
    assert_eq!(bytes.len(), 2 * 1048576 + b"START\n\nMIDDLE\n\nEND\n".len());
    assert_eq!(&bytes[1048576 + 6..1048576 + 14], b"\nMIDDLE\n");
    assert!(bytes.starts_with(b"START\n") && bytes.ends_with(b"\nEND\n"));
    let output = events
        .iter()
        .find(|event| event.kind == "background_output")
        .unwrap();
    assert!(
        output.text.len() < 16 * 1024 + 200,
        "unbounded heartbeat output"
    );
    assert!(tool.drain_notifications().is_empty());
}

#[test]
fn kill_drains_final_output_before_one_completion_notification() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    start(&tool, &ws, "killed", "echo ready; sleep 30");
    bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "killed", "until": "ready", "timeout": 5}),
    );
    bg(&tool, &ws, json!({"action": "kill", "name": "killed"}));
    let events = tool.drain_notifications();
    assert_eq!(events.first().unwrap().kind, "start");
    assert!(
        events
            .iter()
            .any(|event| event.kind == "background_output" && event.text.contains("ready"))
    );
    // Not "complete": a requested stop must not resume an idle session.
    assert_eq!(events.last().unwrap().kind, "stopped");
    assert!(tool.drain_notifications().is_empty());
}

#[test]
fn notify_wakes_a_blocked_generation_waiter() {
    let seen = super::wake::generation();
    let waiter = std::thread::spawn(move || super::wake::wait_past(seen, None));
    super::wake::notify();
    waiter.join().unwrap();
}

#[test]
fn wait_past_returns_at_deadline() {
    let start = Instant::now();
    let seen = super::wake::generation();
    super::wake::wait_past(seen, Some(start + Duration::from_millis(20)));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[cfg(unix)]
#[test]
fn notify_cancel_interrupts_a_blocked_fd_wait() {
    use std::os::fd::AsRawFd;
    let (read, _write) = std::io::pipe().unwrap();
    let waker = super::wake::Waker::new().unwrap();
    let canceller = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(50));
        super::wake::notify_cancel();
    });
    let start = Instant::now();
    waker.wait(read.as_raw_fd(), libc::POLLIN, None);
    assert!(start.elapsed() < Duration::from_secs(5));
    canceller.join().unwrap();
}

#[test]
fn detached_services_are_not_awaited_and_completion_is_delivered_once() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    assert!(!start(&tool, &ws, "svc", "sleep 30").is_error);
    assert!(!start(&tool, &ws, "job", "echo done").is_error);
    assert!(
        tool.awaited_work().is_empty(),
        "explicit bg start must not be awaited"
    );
    let mut completes = 0;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while completes == 0 && std::time::Instant::now() < deadline {
        completes += tool
            .drain_notifications()
            .iter()
            .filter(|event| event.kind == "complete" && event.name == "job")
            .count();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(completes, 1, "the completion must be reported");
    assert!(
        tool.drain_notifications()
            .iter()
            .all(|event| event.kind != "complete" || event.name != "job"),
        "the completion must not be delivered twice"
    );
    let _ = bg(&tool, &ws, json!({"action": "kill", "name": "svc"}));
}

#[cfg(unix)]
#[test]
fn bash_adopted_job_is_awaited_until_it_is_killed() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let cancel = AtomicBool::new(false);
    let on_adopt = |job: crate::tools::exec::shell::ForegroundJob| tool.table().adopt(job);
    let out = crate::tools::exec::shell::bash_tool_streaming_with_adopter(
        &ws,
        &json!({"command": "sleep 30", "background": true}),
        0,
        0,
        &|_: &[u8]| {},
        &cancel,
        &on_adopt,
    )
    .unwrap();
    assert!(out.text.contains("background job"), "{}", out.text);
    let awaited = tool.awaited_work();
    assert_eq!(awaited.len(), 1, "{awaited:?}");
    let name = awaited[0].split(' ').next().unwrap_or_default().to_owned();
    let launch = ShellLaunch {
        stdin: ShellStdin::Eof,
        terminal_allocated: false,
        job: Some(name.clone()),
    };
    assert_eq!(out.execution.shell_launch.as_ref(), Some(&launch));
    assert!(out.execution.process.is_none());
    let observed = bg(&tool, &ws, json!({"action":"output", "name":name}));
    assert_eq!(observed.execution.shell_launch.as_ref(), Some(&launch));
    let id = out.data.as_ref().unwrap()["execution_id"].as_str().unwrap();
    assert_eq!(observed.data.as_ref().unwrap()["execution_id"], id);
    let _ = bg(&tool, &ws, json!({"action": "kill", "name": name}));
    let finished = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":name, "timeout":5}),
    );
    assert_eq!(finished.data.as_ref().unwrap()["execution_id"], id);
    assert!(tool.awaited_work().is_empty());
}

/// A bounded wait already provides a check-in; only unbounded unattended waits need an early one.
#[cfg(unix)]
#[test]
fn moved_command_check_ins_respect_explicit_wait_bounds() {
    for unattended in [true, false] {
        let (_dir, ws) = open_workspace();
        let tool = tool();
        tool.set_unattended(unattended);
        let cancel = AtomicBool::new(false);
        let on_adopt = |job: crate::tools::exec::shell::ForegroundJob| tool.table().adopt(job);
        let out = crate::tools::exec::shell::bash_tool_streaming_with_adopter(
            &ws,
            &json!({"command": "sleep 30"}),
            0,
            1,
            &|_: &[u8]| {},
            &cancel,
            &on_adopt,
        )
        .unwrap();
        let name = out.data.as_ref().unwrap()["background_job"]
            .as_str()
            .unwrap()
            .to_owned();
        let ring = tool.table().snapshot(&name).unwrap().ring;
        let wait = |timeout: u64| {
            bg(
                &tool,
                &ws,
                json!({"action":"wait", "name":name, "timeout":timeout}),
            )
        };
        assert!(wait(1).text.starts_with("not ready: timed out"));
        assert_eq!(lock(&ring).check_in, Duration::from_secs(600));
        lock(&ring).check_in = Duration::from_millis(500);
        let text = wait(1).text;
        assert!(text.starts_with("not ready: timed out"), "{text}");
        assert_eq!(lock(&ring).check_in, Duration::from_millis(500));
        if unattended {
            let text = wait(0).text;
            assert!(text.starts_with("check-in: "), "{text}");
            assert!(text.contains("running a smaller one"), "{text}");
            assert_eq!(lock(&ring).check_in, Duration::from_secs(1));
        }
        assert!(!bg(&tool, &ws, json!({"action":"kill", "name":name})).is_error);
    }
}

/// Ending a `bg wait` never leaves unknown effects: the job keeps running. A new user message
/// (steering) ends it as an ordinary result so the agent continues with the message; a hard
/// interrupt still aborts it, but without the "uncertain effects" stop that refuses further calls.
#[cfg(unix)]
#[test]
fn steering_ends_a_wait_cleanly_and_a_hard_interrupt_still_aborts_it() {
    use crate::tools::exec::signals::{CallSignals, scope};
    use crate::tools::surface::outcome::Effects;
    let (_dir, ws) = open_workspace();
    let tool = tool();
    start(&tool, &ws, "svc", "sleep 30");
    let wait = json!({"action": "wait", "name": "svc", "timeout": 20});
    assert!(tool.interruptible(&wait), "bg wait must be interruptible");

    let steering = CallSignals::new();
    steering.request_steering();
    steering.interrupt_waits();
    let steered = scope(&steering, || {
        crate::tools::exec::execution::run(&AtomicBool::new(false), || bg(&tool, &ws, wait.clone()))
    });
    assert!(!steered.is_error, "{}", steered.text);
    assert_ne!(
        steered.execution.effects,
        Effects::Unknown,
        "{}",
        steered.text
    );
    assert!(steered.text.contains("still running"), "{}", steered.text);
    let listed = bg(&tool, &ws, json!({"action": "list"}));
    assert!(listed.text.contains("svc"), "{}", listed.text);

    let hard = CallSignals::new();
    hard.interrupt_waits();
    let aborted = scope(&hard, || {
        crate::tools::exec::execution::run(&AtomicBool::new(false), || bg(&tool, &ws, wait.clone()))
    });
    assert!(aborted.is_error, "{}", aborted.text);
    assert!(
        aborted.text.contains("cancelled waiting") && !aborted.text.contains("Effects unknown"),
        "{}",
        aborted.text
    );
    assert_eq!(
        (aborted.execution.status, aborted.execution.effects),
        (Some(crate::tools::ToolStatus::Aborted), Effects::None)
    );
    let diagnostic = aborted.execution.diagnostic.unwrap();
    assert_eq!(
        diagnostic.code,
        crate::runtime::execution::DiagnosticCode::Cancelled
    );
    assert_eq!(diagnostic.source.as_deref(), Some("bg"));
    let _ = bg(&tool, &ws, json!({"action": "kill", "name": "svc"}));
}

#[cfg(unix)]
#[test]
fn escaped_writer_is_drained_bounded_and_kill_yields_one_incomplete_artifact() {
    let setsid_available = std::process::Command::new("setsid")
        .arg("true")
        .status()
        .is_ok_and(|status| status.success());
    if !setsid_available {
        eprintln!("setsid is unavailable; skipping the escaped-writer fixture");
        return;
    }
    let (_dir, ws) = open_workspace();
    let artifacts = tempfile::tempdir().unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(artifacts.path()).unwrap();
    let ws = ws.with_artifacts(store);
    let tool = tool();
    // The inner shell starts its own session, so it survives the group kill and keeps the pipe open.
    start(
        &tool,
        &ws,
        "escaped",
        "setsid sh -c 'echo \"escaped $$\"; printf \"kept\\n\"; sleep 60' & sleep 0.3; echo leader",
    );
    let wait = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "escaped", "until": "escaped \\d+", "timeout": 10}),
    );
    let child = pid_from(&wait.text, "escaped ");
    let kept = bg(
        &tool,
        &ws,
        json!({"action": "wait", "name": "escaped", "until": "kept", "timeout": 10}),
    );
    assert!(!kept.is_error, "{}", kept.text);

    let began = Instant::now();
    let killed = bg(&tool, &ws, json!({"action": "kill", "name": "escaped"}));
    assert!(!killed.is_error, "{}", killed.text);
    assert!(
        began.elapsed() < Duration::from_secs(5),
        "kill waited {:?} for the reader",
        began.elapsed()
    );
    // Dial's reader and spool are released, while the escaped writer is outside the group.
    assert!(
        alive(child),
        "the escaped writer should survive the group kill"
    );

    let mut completions = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let seen = super::wake::generation();
        completions.extend(
            tool.drain_notifications()
                .into_iter()
                .filter(|event| event.kind == "stopped"),
        );
        if !completions.is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "the reader never completed");
        super::wake::wait_past(seen, Some(deadline));
    }
    assert!(
        tool.drain_notifications()
            .iter()
            .all(|event| !matches!(event.kind.as_str(), "complete" | "stopped")),
        "completion must be delivered once"
    );
    assert_eq!(completions.len(), 1);
    let complete = &completions[0];
    assert!(complete.text.contains("incomplete"), "{}", complete.text);
    let uri = complete.artifact.as_ref().expect("a partial artifact");
    let bytes = fs::read(
        artifacts
            .path()
            .join(uri.strip_prefix("artifact://").unwrap()),
    )
    .unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("escaped ") && text.contains("kept"), "{text}");

    // Reap the fixture explicitly; it is not in any group Dial can signal.
    // SAFETY: kill takes only scalar arguments; child is the positive PID reported
    // by our escaped-writer fixture, which intentionally remains alive until cleanup.
    unsafe {
        libc::kill(child, libc::SIGKILL);
    }
    assert!(gone_soon(child), "escaped writer {child} survived SIGKILL");
}

#[test]
fn jobs_view_shows_pipe_output_without_consuming_it() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    assert!(!start(&tool, &ws, "pipe-view", "printf 'first\\nlast\\n'").is_error);
    let snap = tool.table().snapshot("pipe-view").unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let seen = wake::generation();
        if lock(&snap.ring).closed {
            break;
        }
        assert!(Instant::now() < end, "capture did not close");
        wake::wait_past(seen, Some(end));
    }
    let view = tool.jobs_view(Some("pipe-view"));
    assert_eq!(view.screen, ["first", "last"]);
    assert_eq!(view.cursor, None);
    let receipt = view.jobs[0].process_outcome.as_ref().unwrap();
    assert_eq!(receipt.exit_code, Some(0));
    assert!(!receipt.cancelled);
    assert!(receipt.output_complete);
    let output = bg(&tool, &ws, json!({"action":"output", "name":"pipe-view"}));
    assert!(output.text.contains("first\nlast\n"), "{}", output.text);
}

#[test]
fn wait_reports_capture_failure_as_an_error() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    assert!(!start(&tool, &ws, "capture-failed", "true").is_error);
    let finished = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":"capture-failed", "timeout":5}),
    );
    assert!(!finished.is_error, "{}", finished.text);
    let snap = tool.table().snapshot("capture-failed").unwrap();
    lock(&snap.ring).error = Some("test capture failure".into());
    let output = bg(
        &tool,
        &ws,
        json!({"action":"wait", "name":"capture-failed", "timeout":5}),
    );
    assert!(output.is_error, "{}", output.text);
    assert!(
        output.text.contains("test capture failure"),
        "{}",
        output.text
    );
}

#[test]
fn capped_artifact_is_not_labeled_complete() {
    let (_dir, ws) = open_workspace();
    let storage = tempfile::tempdir().unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(storage.path())
        .unwrap()
        .with_limits(&crate::storage::artifact::ArtifactConfig {
            max_bytes: 8,
            head_bytes: 4,
        });
    let ws = ws.with_artifacts(store);
    let tool = tool();
    start(&tool, &ws, "cap", "printf 0123456789abcdef");
    let out = bg(
        &tool,
        &ws,
        json!({"action":"wait","name":"cap","timeout":5}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(
        out.text.contains("[partial output: artifact://"),
        "{}",
        out.text
    );
    assert!(!out.text.contains("[complete output:"));
    let integrity = out.execution.output.unwrap();
    assert_eq!(integrity.capture, Completeness::Complete);
    assert_eq!(integrity.retention, Completeness::Partial);
    assert_eq!(integrity.original_bytes, Some(16));
    assert_eq!(integrity.retained_bytes, Some(8));
    assert_eq!(integrity.omitted_bytes, Some(8));
}

fn minimizer_snapshot() -> Snapshot {
    use std::os::unix::process::ExitStatusExt;
    let mut ring = Ring::new(MAX_BUFFER);
    ring.push("   Compiling dependency v1.0.0\n".repeat(1500).as_bytes());
    ring.push(b"warning: keep this diagnostic\n    Finished dev profile\n");
    ring.closed = true;
    ring.reached_eof = true;
    ring.artifact = Some("artifact://test-output".into());
    Snapshot {
        instance: 1,
        name: "build".into(),
        command: "cargo build".into(),
        pid: 1,
        ring: Arc::new(Mutex::new(ring)),
        state: State::Exited {
            at: Instant::now(),
            detail: "exit code 0".into(),
            status: Some(std::process::ExitStatus::from_raw(0)),
        },
        network: false,
        terminal: false,
        shell_launch: None,
    }
}

#[test]
fn settled_background_minimizer_preserves_diagnostics_facts_and_cursor() {
    let (_dir, ws) = open_workspace();
    let ws = ws.with_shell_config(&crate::config::types::ShellConfig {
        minimize_output: true,
        ..Default::default()
    });
    let mut snap = minimizer_snapshot();
    snap.command = "cargo fmt --check && cargo check && cargo test".into();
    let original = lock(&snap.ring).total;
    assert!(original > MAX_OUTPUT as u64);
    let (body, lost, integrity) = take_presented(&ws, &snap, None);
    assert!(body.contains("[output filtered (cargo)"), "{body}");
    assert!(body.contains("warning: keep this diagnostic"));
    assert!(!body.contains("Compiling"));
    assert_eq!(lost, 0);
    assert_eq!(integrity.capture, Completeness::Complete);
    assert_eq!(integrity.retention, Completeness::Complete);
    assert_eq!(integrity.presentation, Completeness::Partial);
    assert_eq!(integrity.original_bytes, Some(original));
    assert_eq!(integrity.retained_bytes, Some(original));
    assert_eq!(integrity.omitted_bytes, Some(0));
    assert_eq!(process_outcome(&snap).exit_code, Some(0));
    assert!(process_outcome(&snap).output_complete);
    assert!(render_body(&snap, body, lost, None).contains("[complete output: artifact://"));
    let (again, lost, _) = take_presented(&ws, &snap, None);
    assert!(again.is_empty());
    assert_eq!(lost, 0);
}

#[test]
fn background_minimizer_refuses_partial_delta_pty_unknown_and_disabled_results() {
    let (_dir, ws) = open_workspace();
    let ws = ws.with_shell_config(&crate::config::types::ShellConfig {
        minimize_output: true,
        ..Default::default()
    });
    for case in 0..11 {
        let mut snap = minimizer_snapshot();
        let mut tail = None;
        let mut ws = ws.clone();
        match case {
            0 => lock(&snap.ring).artifact = None,
            1 => lock(&snap.ring).reached_eof = false,
            2 => lock(&snap.ring).closed = false,
            3 => lock(&snap.ring).error = Some("capture failed".into()),
            4 => lock(&snap.ring).elided_bytes = 1,
            5 => lock(&snap.ring).cursor = 1,
            6 => snap.terminal = true,
            7 => snap.state = State::Running,
            8 => {
                snap.state = State::Exited {
                    at: Instant::now(),
                    detail: "exit status unavailable".into(),
                    status: None,
                }
            }
            9 => tail = Some(2),
            10 => {
                ws = ws.with_shell_config(&crate::config::types::ShellConfig {
                    minimize_output: false,
                    ..Default::default()
                })
            }
            _ => unreachable!(),
        }
        let (body, _, _) = take_presented(&ws, &snap, tail);
        assert!(!body.contains("[output filtered"), "case {case}: {body}");
        assert!(body.contains("Compiling"), "case {case}: {body}");
    }
    let mut snap = minimizer_snapshot();
    snap.command = "cargo build && cat important.txt".into();
    let (body, _, _) = take_presented(&ws, &snap, None);
    assert!(body.contains("Compiling"));
    assert!(!body.contains("[output filtered"));
}

#[test]
fn background_wait_and_output_minimize_complete_saved_builds() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, ws) = open_workspace();
    let storage = tempfile::tempdir().unwrap();
    let store = crate::storage::artifact::ArtifactStore::new(storage.path()).unwrap();
    let ws = ws
        .with_artifacts(store)
        .with_shell_config(&crate::config::types::ShellConfig {
            backend: crate::config::types::ShellBackend::System,
            minimize_output: true,
            ..Default::default()
        });
    let script = dir.path().join("cargo");
    fs::write(&script, "#!/bin/sh\ni=0\nwhile [ $i -lt 1500 ]; do echo '    Checking dependency v1.0.0'; i=$((i+1)); done\necho 'test module::working ... ok'\necho 'test module::working2 ... ok'\necho 'test module::working3 ... ok'\necho 'warning: keep this diagnostic'\nif [ \"$2\" = 101 ]; then echo 'test module::broken ... FAILED'; echo 'test result: FAILED. 3 passed; 1 failed'; fi\nexit \"$2\"\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let tool = tool();
    for (action, code) in [("wait", 0), ("output", 0), ("wait", 101), ("output", 101)] {
        assert!(
            !start(
                &tool,
                &ws,
                action,
                &format!("{} test {code}", script.display())
            )
            .is_error
        );
        if action == "output" {
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                let snap = tool.table().snapshot(action).unwrap();
                if matches!(snap.state, State::Exited { .. }) {
                    snap.settle();
                    break;
                }
                assert!(Instant::now() < end, "build did not finish");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let out = bg(
            &tool,
            &ws,
            if action == "wait" {
                // A failure line can arrive before the process exits and capture reaches EOF.
                json!({"action": "wait", "name": action, "timeout":5, "until_exit":true})
            } else {
                json!({"action": "output", "name": action})
            },
        );
        assert!(!out.is_error, "{}", out.text);
        assert!(
            out.text.contains("[output filtered (cargo)"),
            "{}",
            out.text
        );
        assert!(out.text.contains("warning: keep this diagnostic"));
        assert!(!out.text.contains("Checking"));
        assert_eq!(
            out.execution.process.as_ref().unwrap().exit_code,
            Some(code)
        );
        if code != 0 {
            assert!(out.text.contains("module::broken ... FAILED"));
            assert!(out.text.contains("test result: FAILED"));
        }
        let uri = out
            .execution
            .output
            .as_ref()
            .unwrap()
            .artifact
            .as_ref()
            .unwrap();
        let raw = fs::read_to_string(
            storage
                .path()
                .join(uri.strip_prefix("artifact://").unwrap()),
        )
        .unwrap();
        assert_eq!(raw.matches("Checking").count(), 1500);
        let notices = tool.drain_notifications();
        let replay = notices
            .iter()
            .find(|event| event.kind == "background_output")
            .unwrap();
        assert!(
            replay.text.contains("[output filtered (cargo)"),
            "{}",
            replay.text
        );
        assert!(replay.text.contains("warning: keep this diagnostic"));
        assert!(!replay.text.contains("Checking"));
        if code != 0 {
            assert!(replay.text.contains("module::broken ... FAILED"));
        }
        assert!(notices.iter().any(|event| event.kind == "complete"));
        assert!(tool.drain_notifications().is_empty());
        let again = bg(&tool, &ws, json!({"action":"output", "name":action}));
        assert!(again.text.contains("(no new output)"), "{}", again.text);
    }
}

#[test]
fn failed_background_minimizer_preserves_failure_and_capture_without_replay() {
    use std::os::unix::process::ExitStatusExt;
    let (_dir, ws) = open_workspace();
    let ws = ws.with_shell_config(&crate::config::types::ShellConfig {
        minimize_output: true,
        ..Default::default()
    });
    let mut snap = minimizer_snapshot();
    snap.command = "cargo test".into();
    snap.state = State::Exited {
        at: Instant::now(),
        detail: "exit code 101".into(),
        status: Some(std::process::ExitStatus::from_raw(101 << 8)),
    };
    let raw = {
        let mut ring = lock(&snap.ring);
        ring.push("test module::working ... ok\n".repeat(80).as_bytes());
        ring.push(b"test module::broken ... FAILED\nthread 'broken' panicked at src/lib.rs:3\nassertion left: 1 right: 2\ntest result: FAILED. 80 passed; 1 failed\n");
        ring.text()
    };
    let (body, lost, integrity) = take_presented(&ws, &snap, None);
    assert!(body.contains("[output filtered (cargo)"), "{body}");
    assert!(!body.contains("Compiling") && !body.contains("working ... ok"));
    for kept in [
        "broken ... FAILED",
        "panicked at src/lib.rs:3",
        "assertion left: 1 right: 2",
        "test result: FAILED",
    ] {
        assert!(body.contains(kept), "{kept}: {body}");
    }
    assert_eq!(lost, 0);
    assert_eq!(integrity.capture, Completeness::Complete);
    assert_eq!(integrity.retention, Completeness::Complete);
    assert_eq!(integrity.presentation, Completeness::Partial);
    assert_eq!(integrity.omitted_bytes, Some(0));
    assert_eq!(integrity.original_bytes, Some(raw.len() as u64));
    assert_eq!(lock(&snap.ring).text(), raw);
    assert_eq!(process_outcome(&snap).exit_code, Some(101));
    assert!(process_outcome(&snap).output_complete);
    let (again, lost, _) = take_presented(&ws, &snap, None);
    assert!(again.is_empty());
    assert_eq!(lost, 0);
}

#[test]
fn native_pipe_launch_context_survives_input_close_and_completion() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    for stdin in [false, true] {
        let name = if stdin { "pipe-input" } else { "eof-input" };
        let command = "test ! -t 0 && test ! -t 1 || exit 9; printf 'input-ready\\n'; if IFS= read -r line; then printf 'reply:%s\\n' \"$line\"; else printf 'eof\\n'; fi";
        let started = bg(
            &tool,
            &ws,
            json!({"action":"start", "name":name, "command":command, "stdin":stdin}),
        );
        assert!(!started.is_error, "{}", started.text);
        let launch = ShellLaunch {
            stdin: if stdin {
                ShellStdin::Pipe
            } else {
                ShellStdin::Eof
            },
            terminal_allocated: false,
            job: Some(name.into()),
        };
        assert_eq!(started.execution.shell_launch.as_ref(), Some(&launch));
        assert!(started.execution.process.is_none());
        if stdin {
            let ready = bg(
                &tool,
                &ws,
                json!({"action":"wait", "name":name, "until":"input-ready", "timeout":5}),
            );
            assert_eq!(ready.execution.shell_launch.as_ref(), Some(&launch));
            let input = bg(
                &tool,
                &ws,
                json!({"action":"input", "name":name, "text":"roundtrip\n", "timeout":5}),
            );
            assert!(!input.is_error, "{}", input.text);
            let close = bg(
                &tool,
                &ws,
                json!({"action":"close_stdin", "name":name, "timeout":5}),
            );
            assert!(!close.is_error, "{}", close.text);
        }
        let finished = bg(
            &tool,
            &ws,
            json!({"action":"wait", "name":name, "timeout":5}),
        );
        assert!(!finished.is_error, "{}", finished.text);
        assert_eq!(
            finished.execution.process.as_ref().unwrap().exit_code,
            Some(0)
        );
        assert_eq!(finished.execution.shell_launch.as_ref(), Some(&launch));
        assert!(
            finished
                .text
                .contains(if stdin { "reply:roundtrip" } else { "eof" }),
            "{}",
            finished.text
        );
        let output = bg(&tool, &ws, json!({"action":"output", "name":name}));
        assert_eq!(output.execution.shell_launch.as_ref(), Some(&launch));
    }
}

#[test]
fn failed_start_readiness_keeps_actual_launch_separate_from_zero_exit() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let output = bg(
        &tool,
        &ws,
        json!({"action":"start", "name":"not-ready", "command":"printf 'diagnostic\\n'; exit 0", "ready":{"log":"never", "timeout":5}}),
    );
    assert!(output.is_error, "{}", output.text);
    assert_eq!(
        output.execution.process.as_ref().unwrap().exit_code,
        Some(0)
    );
    assert_eq!(
        output.execution.shell_launch,
        Some(ShellLaunch {
            stdin: ShellStdin::Eof,
            terminal_allocated: false,
            job: Some("not-ready".into()),
        })
    );
    assert!(!output.execution.observation.unwrap().satisfied);
    assert_eq!(output.data.as_ref().unwrap()["job"]["name"], "not-ready");
}

#[test]
fn adopted_cells_do_not_invent_shell_attachments() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let name = tool
        .table()
        .adopt_cell(CellJob {
            command: "cell".into(),
            network: false,
            kernel_pid: 0,
            work: Box::new(|_| ToolOutput::ok("cell output".into())),
        })
        .unwrap();
    for action in ["wait", "output"] {
        let output = bg(
            &tool,
            &ws,
            json!({"action":action, "name":name, "timeout":5}),
        );
        assert!(!output.is_error, "{}", output.text);
        assert!(output.execution.shell_launch.is_none());
        assert!(
            output
                .data
                .as_ref()
                .is_none_or(|data| data.get("shell_launch").is_none())
        );
    }
}

#[test]
fn a_character_split_across_reads_is_delivered_whole() {
    let snapshot = minimizer_snapshot();
    {
        let mut ring = lock(&snapshot.ring);
        ring.cursor = ring.total;
        // "é" is 0xC3 0xA9; only the first byte has been written so far.
        ring.push(b"caf\xC3");
    }
    let (first, _) = take_unread(&snapshot);
    assert_eq!(first, "caf");
    lock(&snapshot.ring).push(b"\xA9 done");
    let (second, _) = take_unread(&snapshot);
    assert_eq!(second, "é done");
    let ring = lock(&snapshot.ring);
    assert_eq!(ring.cursor, ring.total);
}

#[test]
fn a_failed_job_whose_first_error_scrolled_out_of_the_read_gets_a_digest() {
    use std::os::unix::process::ExitStatusExt;
    let (_dir, ws) = open_workspace();
    let mut snap = minimizer_snapshot();
    {
        let mut ring = lock(&snap.ring);
        *ring = Ring::new(MAX_BUFFER);
        ring.push(b"error[E0425]: cannot find value `x` in this scope\n  --> src/lib.rs:3:5\n");
        ring.push("   Compiling dependency v1.0.0\n".repeat(3000).as_bytes());
        ring.push(b"error: could not compile `demo`\n");
        ring.closed = true;
        ring.reached_eof = true;
    }
    snap.state = State::Exited {
        at: Instant::now(),
        detail: "exit code 101".into(),
        status: Some(std::process::ExitStatus::from_raw(101 << 8)),
    };
    let (body, _, _) = take_presented(&ws, &snap, None);
    assert!(body.starts_with("[failure digest"), "{}", &body[..200]);
    assert!(body.contains("error[E0425]: cannot find value `x`"));
    assert!(body.contains("--> src/lib.rs:3:5"));
    // Nothing new to read: no repeated digest.
    let (again, _, _) = take_presented(&ws, &snap, None);
    assert!(again.is_empty());

    // A successful job never gets one.
    let mut ok = minimizer_snapshot();
    ok.command = "cargo build".into();
    let (body, _, _) = take_presented(&ws, &ok, None);
    assert!(!body.contains("[failure digest"));
}

#[test]
fn readiness_empty_output_keeps_zero_width_regex_semantics() {
    let ring = Mutex::new(Ring::new(MAX_BUFFER));
    let mut scanned = ReadinessScan::default();
    assert_eq!(
        find_match(&ring, false, &compile("^$").unwrap(), &mut scanned).unwrap(),
        Some(String::new())
    );
    assert!(
        find_match(&ring, false, &compile("^$").unwrap(), &mut scanned)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_session_start_naming_lifetime_starts_the_job_and_says_the_lifetime_is_ignored() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let started = bg(
        &tool,
        &ws,
        json!({"action":"start", "name":"long", "command":"sleep 30", "lifetime": 10800}),
    );
    assert!(!started.is_error, "{}", started.text);
    assert!(
        started.text.starts_with("started long (pid ")
            && started
                .text
                .contains("[lifetime ignored: this is a session job"),
        "{}",
        started.text
    );
    assert_eq!(started.data.as_ref().unwrap()["job"]["name"], "long");
    assert!(!bg(&tool, &ws, json!({"action":"kill", "name":"long"})).is_error);
    // Only a start is lenient: the argument still means nothing on other session actions.
    let listed = bg(&tool, &ws, json!({"action":"list", "lifetime": 60}));
    assert!(
        listed.is_error && listed.text.contains("lifetime is accepted only by start"),
        "{}",
        listed.text
    );
    let invalid = bg(
        &tool,
        &ws,
        json!({"action":"start", "name":"bad", "command":"sleep 30", "lifetime": "soon"}),
    );
    assert!(invalid.is_error, "{}", invalid.text);
    assert!(!tool.has_live_work());
}

#[test]
fn name_defaults_to_the_only_running_job_and_otherwise_lists_choices() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let none = bg(&tool, &ws, json!({"action":"output"}));
    assert!(
        none.is_error && none.text.contains("no background jobs"),
        "{}",
        none.text
    );
    assert!(!start(&tool, &ws, "alpha", "echo alpha-marker; sleep 30").is_error);
    let only = bg(&tool, &ws, json!({"action":"output"}));
    assert!(!only.is_error, "{}", only.text);
    assert!(only.text.contains("alpha"), "{}", only.text);
    assert!(!start(&tool, &ws, "beta", "sleep 30").is_error);
    let ambiguous = bg(&tool, &ws, json!({"action":"output"}));
    assert!(
        ambiguous.is_error && ambiguous.text.contains("alpha, beta"),
        "{}",
        ambiguous.text
    );
    assert!(!bg(&tool, &ws, json!({"action":"kill", "all":true})).is_error);
}

/// Two workspaces stand in for two sessions that share one machine-wide build slot.
#[test]
fn a_build_waits_for_another_sessions_slot_and_then_starts_by_itself() {
    use crate::tools::exec::schedule::Ticket;
    use std::os::unix::fs::PermissionsExt;
    let slots = tempfile::tempdir().unwrap();
    let (other_dir, other) = open_workspace();
    let other = other.with_build_slots(slots.path(), 1);
    let (dir, ws) = open_workspace();
    let ws = ws.with_build_slots(slots.path(), 1);
    let cargo = dir.path().join("cargo");
    // `sleep` is no compiler, so this stands in for a build that has moved on to its tests.
    fs::write(&cargo, "#!/bin/sh\necho ran >> launched\nsleep 30\n").unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let launched = || dir.path().join("launched").exists();
    let await_true = |what: &str, done: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let holder = Ticket::reserve(&other, other_dir.path(), "make all").unwrap();
    assert!(holder.ready());

    let tool = tool();
    let queued = start(&tool, &ws, "next", "./cargo test 2>&1 | cat");
    assert!(
        queued.text.starts_with("queued next") && queued.text.contains("at most 1 heavy build"),
        "{}",
        queued.text
    );
    let list = bg(&tool, &ws, json!({"action":"list"}));
    assert!(
        list.text.contains("queued for a build slot"),
        "{}",
        list.text
    );
    // Anything that is not a heavy build is unaffected.
    assert!(
        start(&tool, &ws, "light", "echo hi")
            .text
            .starts_with("started light")
    );
    std::thread::sleep(Duration::from_millis(300));
    assert!(!launched());
    holder.release();
    await_true("the queued build did not start", &|| {
        let _ = tool.has_job_event();
        launched()
    });
    // It still runs, but no longer compiles, so the slot is free again for the other session.
    let next = Ticket::reserve(&other, other_dir.path(), "make all").unwrap();
    await_true("the slot was not given back", &|| next.ready());
    assert!(tool.has_live_work());
    assert!(!bg(&tool, &ws, json!({"action":"kill", "all":true})).is_error);
}

/// A `bash background:true` build is handed to the job owner instead of starting without a slot.
#[test]
fn a_shell_build_without_a_slot_becomes_a_queued_job() {
    use crate::tools::exec::schedule::Ticket;
    use crate::tools::exec::shell::{Adopter, ForegroundJob, bash_tool_streaming_with_adopter};
    struct Owner<'a>(&'a Background);
    impl Adopter for Owner<'_> {
        fn adopt(&self, job: ForegroundJob) -> Result<String, String> {
            self.0.adopt_job(AdoptedJob::Shell(Box::new(job)))
        }
        fn queue(&self, job: QueuedShell) -> Option<Result<String, String>> {
            Some(self.0.adopt_job(AdoptedJob::Queued(Box::new(job))))
        }
    }
    let slots = tempfile::tempdir().unwrap();
    let (_dir, ws) = open_workspace();
    let ws = ws.with_build_slots(slots.path(), 1);
    let holder = Ticket::reserve(&ws, ws.root(), "make all").unwrap();
    assert!(holder.ready());
    let tool = tool();
    let out = bash_tool_streaming_with_adopter(
        &ws,
        &json!({"command":"make --version-of-nothing", "background":true}),
        60,
        0,
        &|_| {},
        &AtomicBool::new(false),
        &Owner(&tool),
    )
    .unwrap();
    assert!(
        !out.is_error && out.text.contains("not started yet"),
        "{}",
        out.text
    );
    let id = out.data.unwrap()["background_job"]
        .as_str()
        .unwrap()
        .to_owned();
    {
        let table = tool.table();
        let job = table.procs.iter().find(|p| p.name == id).unwrap();
        assert!(job.pid == 0 && job.adopted && job.requested);
    }
    assert!(!bg(&tool, &ws, json!({"action":"kill", "name":id})).is_error);
}

#[test]
fn a_queued_build_launches_on_release_and_a_killed_one_never_launches() {
    use crate::tools::exec::schedule::Ticket;
    use std::os::unix::fs::PermissionsExt;
    let (dir, ws) = open_workspace();
    let tool = tool();
    // A stand-in: a real Cargo would search the parent directories for a manifest to build.
    let cargo = dir.path().join("cargo");
    fs::write(&cargo, "#!/bin/sh\necho ran >> \"launched-$1\"\n").unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let holder = Ticket::reserve(&ws, dir.path(), "./cargo build").unwrap();
    let queued = start(&tool, &ws, "next", "./cargo build");
    assert!(queued.text.starts_with("queued next"), "{}", queued.text);
    let killed = start(&tool, &ws, "dropped", "./cargo check");
    assert!(killed.text.starts_with("queued dropped"), "{}", killed.text);
    let list = bg(&tool, &ws, json!({"action":"list"}));
    assert!(
        list.text.contains("[queued for shared build resource]"),
        "{}",
        list.text
    );
    assert!(!list.text.contains("pid 0"), "{}", list.text);
    assert!(queued.data.as_ref().unwrap()["job"]["pid"].is_null());
    assert!(!bg(&tool, &ws, json!({"action":"kill","name":"dropped"})).is_error);
    let stopped = bg(
        &tool,
        &ws,
        json!({"action":"wait","name":"dropped","until_exit":true,"timeout":5}),
    );
    assert!(
        stopped.text.contains("stopped before launch"),
        "{}",
        stopped.text
    );
    assert!(!dir.path().join("launched-build").exists());
    drop(holder);
    let ran = bg(
        &tool,
        &ws,
        json!({"action":"wait","name":"next","until_exit":true,"timeout":30}),
    );
    assert!(ran.text.starts_with("ready: next"), "{}", ran.text);
    assert_eq!(
        fs::read_to_string(dir.path().join("launched-build")).unwrap(),
        "ran\n"
    );
    assert!(!dir.path().join("launched-check").exists());
    // The finished job gives its lane up.
    assert!(
        Ticket::reserve(&ws, dir.path(), "./cargo build")
            .unwrap()
            .ready()
    );
}

#[test]
fn an_unnamed_controller_wait_anchors_to_a_job_that_ends_by_itself() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let open = bg(
        &tool,
        &ws,
        json!({"action":"start","name":"prompt","command":"read line","stdin":true}),
    );
    assert!(!open.is_error, "{}", open.text);
    assert!(!start(&tool, &ws, "finite", "sleep 0.3").is_error);
    assert!(!start(&tool, &ws, "later", "sleep 30").is_error);
    let wait = json!({"action":"wait","timeout":10});
    // Without a controller to yield for siblings, the choice stays explicit.
    assert!(bg(&tool, &ws, wait.clone()).is_error);
    use crate::tools::exec::signals;
    let out = signals::scope(&signals::CallSignals::cooperative_wait(), || {
        bg(&tool, &ws, wait)
    });
    assert!(out.text.starts_with("ready: finite"), "{}", out.text);
    assert!(!bg(&tool, &ws, json!({"action":"kill","all":true})).is_error);
}

#[test]
fn a_missing_job_says_ordinary_jobs_do_not_survive_a_restart() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    for action in ["output", "resize"] {
        let out = bg(
            &tool,
            &ws,
            json!({"action":action, "name":"bg1", "rows":24, "cols":80}),
        );
        assert!(
            out.is_error && out.text.contains("do not survive a Dial restart"),
            "{action}: {}",
            out.text
        );
    }
}

#[cfg(not(windows))]
#[test]
fn repeated_empty_output_polls_on_running_job_nudge_against_polling() {
    let (_dir, ws) = open_workspace();
    let tool = tool();
    let started = bg(
        &tool,
        &ws,
        json!({"action": "start", "name": "quiet", "command": "sleep 30"}),
    );
    assert!(!started.is_error, "{}", started.text);

    let first = bg(&tool, &ws, json!({"action": "output", "name": "quiet"}));
    assert!(!first.is_error, "{}", first.text);
    assert!(first.text.contains("(no new output)"), "{}", first.text);
    assert!(
        !first.text.contains("Avoid polling"),
        "first empty check should not nag: {}",
        first.text
    );

    let second = bg(&tool, &ws, json!({"action": "output", "name": "quiet"}));
    assert!(!second.is_error, "{}", second.text);
    assert!(second.text.contains("(no new output)"), "{}", second.text);
    assert!(
        second.text.contains("Avoid polling `jobs` action=output"),
        "second consecutive empty check should nudge: {}",
        second.text
    );

    assert!(!bg(&tool, &ws, json!({"action": "kill", "name": "quiet"})).is_error);
}
