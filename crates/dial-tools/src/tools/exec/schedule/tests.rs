use super::*;

fn workspace() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    (dir, ws)
}

#[test]
fn only_literal_finite_builds_take_a_lane() {
    let (_dir, ws) = workspace();
    let cwd = ws.root().to_path_buf();
    for (command, laned) in [
        ("cargo build --release", true),
        ("cargo +nightly check -p dial", true),
        ("npm ci", true),
        ("cargo test", false),
        ("cargo nextest run", false),
        ("cargo run", false),
        ("cargo build --help", false),
        ("cargo build --target-dir other", false),
        ("CARGO_TARGET_DIR=other cargo build", false),
        ("cargo build && ./serve", false),
        ("cargo build | tee log", false),
        ("npm run dev", false),
        ("npm install left-pad", false),
    ] {
        assert_eq!(lane(&ws, &cwd, command).is_some(), laned, "{command}");
    }
}

#[test]
fn a_lane_is_first_come_and_release_or_drop_admits_the_next() {
    let (_dir, ws) = workspace();
    let cwd = ws.root().to_path_buf();
    let first = Ticket::reserve(&ws, &cwd, "cargo build").unwrap();
    // A clone, as a local worker holds, shares the lane.
    let second = Ticket::reserve(&ws.clone(), &cwd, "cargo clippy").unwrap();
    let third = Ticket::reserve(&ws, &cwd, "cargo check").unwrap();
    let other = Ticket::reserve(&ws, &cwd, "npm ci").unwrap();
    assert!(first.ready() && other.ready());
    assert!(!second.ready() && !third.ready());
    // Giving up leaves the queue intact.
    assert!(!second.wait(|| true));
    first.release();
    first.release();
    assert!(second.wait(|| false));
    assert!(!third.ready());
    drop(second);
    assert!(third.ready());
}

#[test]
fn typical_duration_needs_three_samples_of_the_same_command() {
    let (_dir, ws) = workspace();
    let cwd = ws.root().to_path_buf();
    let sample = |secs| {
        let mut timing = Timing::new(&ws, &cwd, "cargo build");
        timing.started = Instant::now() - Duration::from_secs(secs);
        timing.record();
    };
    sample(10);
    sample(90);
    assert_eq!(Timing::new(&ws, &cwd, "cargo build").typical, None);
    sample(20);
    assert_eq!(Timing::new(&ws, &cwd, "cargo build").typical, Some(20));
    assert_eq!(Timing::new(&ws, &cwd, "cargo check").typical, None);
}

#[test]
fn low_space_is_mentioned_once_per_interval() {
    let schedule = Schedule::default();
    assert!(schedule.space_note_due(Duration::from_secs(60)));
    assert!(!schedule.space_note_due(Duration::from_secs(60)));
    assert!(schedule.space_note_due(Duration::ZERO));
}
