use super::*;

#[test]
fn members_are_the_group_and_all_descendants() {
    let entry = |pid, parent, group| Entry {
        pid,
        parent,
        group,
        ..Entry::default()
    };
    // Children are listed before their parents; 40 left the group, 60 is a detached group member.
    let entries = [
        entry(50, 40, 40),
        entry(40, 11, 40),
        entry(11, 10, 10),
        entry(10, 1, 10),
        entry(60, 1, 10),
        entry(70, 1, 70),
    ];
    assert_eq!(
        members(10, &entries).into_iter().collect::<Vec<_>>(),
        [10, 11, 40, 50, 60]
    );
}

#[test]
fn linux_stat_lines_parse_around_awkward_names() {
    let line = "42 (a) b (c) S 7 9 9 0 -1 4194560 1 2 3 4 150 25 0 0 20 0 1 0 100";
    let (entry, ticks) = parse_stat(line).unwrap();
    assert_eq!((entry.pid, entry.parent, entry.group), (42, 7, 9));
    assert_eq!((entry.name.as_str(), ticks), ("a) b (c", 175));
    assert!(
        parse_stat(&line.replace(") S ", ") Z ")).is_none(),
        "zombie"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_busy_child_accrues_cpu_and_a_sleeping_one_does_not() {
    for (script, busy) in [("while :; do :; done", true), ("sleep 30; :", false)] {
        let mut child = crate::platform::process::spawn(
            std::process::Command::new("/bin/sh").args(["-c", script]),
        )
        .unwrap();
        let settle = std::time::Instant::now() + Duration::from_secs(5);
        // The shell must have started its own child before the idle readings are compared.
        let first = loop {
            let usage = tree_usage(child.id());
            if let Some(usage) = usage
                && (busy || usage.processes.len() == 2)
            {
                break usage;
            }
            assert!(std::time::Instant::now() < settle, "no reading: {script}");
            std::thread::sleep(Duration::from_millis(10));
        };
        std::thread::sleep(Duration::from_millis(600));
        let second = tree_usage(child.id()).unwrap();
        let used = second.cpu.saturating_sub(first.cpu);
        for (pid, _) in &second.processes {
            // SAFETY: these are this test's own live child and grandchild; kill takes scalars.
            unsafe { libc::kill(*pid as i32, libc::SIGKILL) };
        }
        child.wait().unwrap();
        assert_eq!(used > Duration::from_millis(50), busy, "{script}: {used:?}");
        assert!(
            tree_usage(child.id()).is_none(),
            "an exited tree is unknown"
        );
    }
}
