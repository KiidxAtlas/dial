use super::*;
use crate::tools::testkit::workspace;
use serde_json::json;

fn shell_work(script: &'static str) -> Work {
    Box::new(move |stop, activity| {
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", script]);
        let finished = crate::runtime::process::run_observed(
            command,
            None,
            crate::runtime::process::Policy::bounded(Duration::from_secs(60), 4096),
            &|| stop.load(Ordering::Acquire),
            &mut |pid| activity.started(pid),
            &mut |_, _| activity.output(),
        )
        .unwrap();
        let text = String::from_utf8(finished.stdout).unwrap();
        if finished.cancelled {
            ToolOutput::err("stopped")
        } else {
            ToolOutput::ok(text)
        }
    })
}

fn hastened() -> Idle {
    let mut idle = Idle::default();
    idle.report_after = Duration::from_millis(500);
    idle.sample_every = Duration::from_millis(200);
    idle
}

fn registry(with_owner: bool) -> Registry {
    let mut registry = Registry::new();
    if with_owner {
        let config = crate::config::types::Config::default();
        for tool in super::super::tools(&config) {
            registry.register(tool);
        }
    }
    registry
}

#[test]
fn only_an_idle_tool_moves_and_its_result_is_still_delivered() {
    // (script, a background owner exists, moves)
    for (script, owner, moves) in [
        ("sleep 3; echo late", true, true),
        ("sleep 2; echo late", false, false),
        (
            "i=0; while [ $i -lt 20 ]; do echo tick; sleep 0.1; i=$((i+1)); done; echo late",
            true,
            false,
        ),
        (
            "end=$(($(date +%s)+3)); while [ $(date +%s) -lt $end ]; do :; done; echo late",
            true,
            false,
        ),
    ] {
        let registry = registry(owner);
        let out = run_watched(
            &registry,
            "lint",
            &AtomicBool::new(false),
            shell_work(script),
            hastened(),
        );
        assert!(!out.is_error, "{script}: {}", out.text);
        assert_eq!(
            out.text.starts_with("possible stall: `lint`"),
            moves,
            "{script}: {}",
            out.text
        );
        if !moves {
            assert!(out.text.contains("late"), "{script}: {}", out.text);
            continue;
        }
        let job = out.data.unwrap()["background_job"]
            .as_str()
            .unwrap()
            .to_owned();
        let (_dir, ws) = workspace();
        let config = crate::config::types::Config::default();
        let ctx = crate::tools::integrations::ext::ToolContext {
            workspace: &ws,
            config: &config,
            mutation_authorizer: None,
            confirm: None,
        };
        let bg = registry.get("bg").unwrap();
        let done = bg.call(&ctx, &json!({"action":"wait","name":job,"timeout":20}));
        assert!(done.text.contains("late"), "{}", done.text);
    }
}

#[test]
fn stopping_the_call_or_the_moved_job_stops_the_process() {
    let cancel = AtomicBool::new(true);
    let started = Instant::now();
    let out = run_watched(
        &registry(true),
        "lint",
        &cancel,
        shell_work("sleep 60"),
        hastened(),
    );
    assert!(
        out.is_error && started.elapsed() < Duration::from_secs(20),
        "{}",
        out.text
    );

    let registry = registry(true);
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("pid");
    let path = marker.clone();
    let work: Work = Box::new(move |stop, activity| {
        let out = shell_work("sleep 60")(stop, activity);
        std::fs::write(path, "ended").unwrap();
        out
    });
    let out = run_watched(&registry, "lint", &AtomicBool::new(false), work, hastened());
    let job = out.data.unwrap()["background_job"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_dir, ws) = workspace();
    let config = crate::config::types::Config::default();
    let ctx = crate::tools::integrations::ext::ToolContext {
        workspace: &ws,
        config: &config,
        mutation_authorizer: None,
        confirm: None,
    };
    registry
        .get("bg")
        .unwrap()
        .call(&ctx, &json!({"action":"kill","name":job}));
    let end = Instant::now() + Duration::from_secs(20);
    while !marker.exists() {
        assert!(Instant::now() < end, "the killed tool kept running");
        std::thread::sleep(Duration::from_millis(20));
    }
}
