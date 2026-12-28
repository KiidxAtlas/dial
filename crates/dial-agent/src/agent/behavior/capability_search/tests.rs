use super::*;

#[test]
fn capability_denials_are_recognized_in_prose_only() {
    for denial in [
        "I cannot run the game here because this environment has no interactive terminal.",
        "Unfortunately a browser is not available to me.",
        "I don't have a tool for debugging Python.",
        "I’m unable to open a browser here.",
        "Running curses programs is not possible for me without a TTY!",
        "I don't have access to your GitHub account.",
        "I lack the ability to open a GUI.",
    ] {
        assert!(denies_capability(denial), "{denial}");
    }
    for answer in [
        "Fixed the parser; all 12 tests pass.",
        "The function cannot return null, so the guard was removed.",
        "```\nerror: terminal not available\n```\nThe flaky test now passes.",
        // Prose about the project, not about the agent's own abilities.
        "This env var is not available in the test environment.",
        "Running curses programs is not possible without a TTY!",
        // Reflection on the agent itself is an answer, not a missing tool.
        "**I don't have privileged access to my own states**, so I can't settle it.",
        "I cannot assign a probability to that, and this guide does not either.",
        "I can't tell whether neural networks feel anything.",
    ] {
        assert!(!denies_capability(answer), "{answer}");
    }
}

#[test]
fn capability_search_reminds_once_and_never_after_a_search() {
    let denial = "I cannot open an interactive terminal in this environment.";
    let mut search = CapabilitySearch::default();
    assert_eq!(search.reminder(denial, false), None, "nothing to load");
    assert_eq!(search.reminder("Done; tests pass.", true), None);
    assert_eq!(search.reminder(denial, true), Some(REMINDER));
    assert_eq!(
        search.reminder(denial, true),
        None,
        "one reminder per instruction"
    );

    let mut searched = CapabilitySearch::default();
    searched.searched();
    assert_eq!(searched.reminder(denial, true), None);
}
