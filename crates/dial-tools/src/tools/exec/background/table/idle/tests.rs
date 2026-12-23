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
}
