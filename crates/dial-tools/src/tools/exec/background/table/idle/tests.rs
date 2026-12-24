use super::*;

fn usage(cpu_ms: u64, pids: &[u32]) -> TreeUsage {
    TreeUsage {
        cpu: Duration::from_millis(cpu_ms),
        processes: pids.iter().map(|pid| (*pid, format!("p{pid}"))).collect(),
    }
}

/// Drives one reading every ten seconds; `step` gives (quiet seconds, usage) for each.
fn run(idle: &mut Idle, seconds: u64, step: impl Fn(u64) -> (u64, Option<TreeUsage>)) -> Vec<u64> {
    let start = Instant::now();
    (0..=seconds)
        .step_by(10)
        .filter(|&at| {
            let (quiet, usage) = step(at);
            let now = start + Duration::from_secs(at);
            idle.observe(now, Duration::from_secs(quiet), || usage);
            idle.take(Duration::ZERO).is_some()
        })
        .collect()
}

#[test]
fn an_idle_job_is_reported_after_two_minutes_and_then_ever_less_often() {
    let reports = run(&mut Idle::default(), 1000, |at| {
        // A trickle of timer wake-ups is still idle.
        (at + 10, Some(usage(at * 5, &[1, 2])))
    });
    assert_eq!(reports, [120, 240, 480, 960]);
}

#[test]
fn any_sign_of_work_or_missing_evidence_prevents_a_report() {
    type Step = fn(u64) -> (u64, Option<TreeUsage>);
    let cases: [(&str, Step); 5] = [
        ("steady CPU", |at| (at + 10, Some(usage(at * 100, &[1])))),
        ("output each minute", |at| (at % 60, Some(usage(0, &[1])))),
        ("processes come and go", |at| {
            (at + 10, Some(usage(0, &[1, at as u32 + 2])))
        }),
        ("usage unreadable", |at| (at + 10, None)),
        ("unreadable now and then", |at| {
            (at + 10, (at % 100 != 0).then(|| usage(0, &[1])))
        }),
    ];
    for (label, step) in cases {
        let mut idle = Idle::default();
        assert!(run(&mut idle, 1000, step).is_empty(), "{label}");
        assert_eq!(idle.current(), None, "{label}");
    }
}

#[test]
fn the_sleeps_of_a_polling_loop_do_not_hide_that_it_is_idle() {
    let loop_at = |at: u64, work: bool| {
        let mut now = usage(0, &[1]);
        // Between two sleeps none is running.
        if !at.is_multiple_of(50) {
            now.processes.push((at as u32 + 2, "sleep".into()));
        }
        if work {
            now.processes.push((at as u32 + 3, "curl".into()));
        }
        (at + 10, Some(now))
    };
    let mut idle = Idle::default();
    assert_eq!(run(&mut idle, 300, |at| loop_at(at, false)), [120, 240]);
    assert!(idle.current().unwrap().polling);
    assert!(run(&mut Idle::default(), 300, |at| loop_at(at, true)).is_empty());
}

#[test]
fn work_after_a_report_starts_a_new_stretch() {
    let reports = run(&mut Idle::default(), 400, |at| {
        // One burst of CPU at 200 s.
        (at + 10, Some(usage(if at >= 200 { 5000 } else { 0 }, &[1])))
    });
    assert_eq!(reports, [120, 320]);
}

#[test]
fn a_report_names_the_processes_briefly() {
    let stall = |count: usize| Stall {
        idle: Duration::from_secs(185),
        processes: (0..count).map(|n| format!("p{n}")).collect(),
        accepts_input: false,
        polling: false,
        repeating: false,
    };
    assert_eq!(
        stall(2).describe(),
        "no output and almost no CPU use for 3m (processes: p0, p1)"
    );
    assert!(stall(8).describe().ends_with("p4, 3 more)"));
    let interactive = Stall {
        accepts_input: true,
        ..stall(1)
    };
    assert!(interactive.describe().ends_with("waiting for some"));
    let polling = Stall {
        polling: true,
        repeating: true,
        ..stall(1)
    };
    let text = polling.describe();
    assert!(
        text.starts_with("only repeated output") && text.contains("polling loop"),
        "{text}"
    );
}

#[test]
fn following_a_ci_run_is_given_longer_before_it_looks_stuck() {
    for (script, remote) in [
        ("gh run watch 42 --exit-status", true),
        ("cd app && gh pr checks 7 --watch 2>&1 | cat", true),
        ("glab ci status --live", true),
        ("gh run view 42", false),
        ("cargo test run watch", false),
    ] {
        let expected = if remote {
            REPORT_REMOTE_AFTER
        } else {
            REPORT_AFTER
        };
        assert_eq!(Idle::for_command(script).report_after, expected, "{script}");
    }
}

#[test]
fn programs_leave_out_the_shells_and_filters_around_the_work() {
    let mut idle = Idle::default();
    assert!(idle.programs().is_empty());
    idle.observe(Instant::now(), Duration::from_secs(60), || {
        let names = ["dial", "bash", "bench", "bench", "tail", "sleep", "server"];
        Some(TreeUsage {
            cpu: Duration::ZERO,
            processes: (1..).zip(names.map(String::from)).collect(),
        })
    });
    assert_eq!(idle.programs(), ["bench", "server"]);
}
