use super::*;

#[test]
fn everyday_commands_live_in_visible_sections() {
    for name in EVERYDAY {
        assert!(
            !category(name).advanced(),
            "/{name} is everyday but its section is collapsed"
        );
    }
}

#[test]
fn everyday_menu_stays_short_and_leads_with_one_command_per_area() {
    assert!(EVERYDAY.len() <= 21, "{} everyday commands", EVERYDAY.len());
    for name in START_HERE.iter().chain(STARTERS) {
        assert!(everyday(name), "/{name} is a starter but not everyday");
    }
    for (lead, covered) in [
        (
            "activity",
            &["workers", "processes", "queue", "compute"][..],
        ),
        ("sessions", &["session", "rename", "fork"]),
        ("share", &["export", "dump", "pack", "copy"]),
        ("extensions", &["skills", "mcp", "marketplace", "tools"]),
        ("cost", &["usage", "stats"]),
    ] {
        assert!(everyday(lead), "/{lead}");
        for name in covered {
            assert!(!everyday(name), "/{name} is reached through /{lead}");
            assert!(command_spec(name).is_some(), "/{name} must keep working");
        }
    }
}

#[test]
fn every_category_has_a_palette_tab() {
    let tabs = [
        "Sessions", "Models", "Changes", "Tasks", "Modes", "Context", "Tools", "Settings",
        "Upkeep", "Learn",
    ];
    for c in Category::ALL {
        assert!(tabs.contains(&c.tab()), "{:?}", c);
    }
}

#[test]
fn titles_and_blurbs_are_present_and_distinct() {
    let mut titles = std::collections::HashSet::new();
    for c in Category::ALL {
        assert!(!c.title().is_empty() && !c.blurb().is_empty());
        assert!(titles.insert(c.title()), "duplicate {}", c.title());
    }
}

#[test]
fn availability_uses_known_context_and_preserves_deferred_commands() {
    let idle = AvailabilityContext {
        git: Some(true),
        busy: false,
        session: true,
    };
    let missing = AvailabilityContext {
        git: Some(false),
        busy: true,
        session: false,
    };
    for (name, args, reason) in [
        ("commit", "", "needs a git repository"),
        ("changes", "", "needs a git repository"),
        ("watch", "", "needs an active session"),
        ("pack", "", "needs an active session"),
        (
            "models",
            "restart",
            "needs an idle session; finish or cancel the current turn",
        ),
    ] {
        assert_eq!(unavailable_reason(name, args, idle), None);
        assert_eq!(unavailable_reason(name, args, missing), Some(reason));
    }
    assert_eq!(
        unavailable_reason("commit", "", AvailabilityContext { git: None, ..idle }),
        None
    );
    assert_eq!(unavailable_reason("review", "files", missing), None);
    assert_eq!(unavailable_reason("model", "", missing), None);
    assert_eq!(unavailable_reason("compact", "", missing), None);
}

#[test]
fn every_command_has_a_lowercase_description_and_stop_commands_say_so_while_busy() {
    use super::{AvailabilityContext, COMMANDS, DuringTurn, busy_effect};
    for spec in COMMANDS {
        assert!(
            !spec.description.is_empty(),
            "/{} has no description",
            spec.name
        );
        let first = spec.description.chars().next().unwrap();
        let acronym = spec
            .description
            .chars()
            .nth(1)
            .is_some_and(char::is_uppercase);
        assert!(
            !first.is_uppercase() || acronym,
            "/{}: {}",
            spec.name,
            spec.description
        );
    }
    let busy = AvailabilityContext {
        busy: true,
        ..Default::default()
    };
    let idle = AvailabilityContext::default();
    let stop = COMMANDS
        .iter()
        .find(|spec| spec.during_turn == DuringTurn::Stop)
        .unwrap();
    assert!(busy_effect(stop.name, busy).is_some());
    assert!(busy_effect(stop.name, idle).is_none());
    assert!(busy_effect("help", busy).is_none());
    assert_eq!(category("seance"), Category::Session);
}

#[test]
fn commands_and_their_aliases_are_filed_by_what_they_do() {
    for (name, expected) in [
        ("worker", Category::Work),
        ("workers", Category::Work),
        ("hub", Category::Work),
        ("processes", Category::Work),
        ("jobs", Category::Work),
        ("models", Category::Model),
        ("provider", Category::Model),
        ("evidence", Category::Review),
        ("peers", Category::Integrations),
        ("label", Category::Session),
        ("pack", Category::Session),
        ("changelog", Category::Maintenance),
        ("anonymize", Category::Session),
        ("skills", Category::Integrations),
        ("marketplace", Category::Integrations),
        ("compact", Category::Context),
        ("handoff", Category::Context),
        ("shake", Category::Context),
        ("fresh", Category::Context),
    ] {
        assert_eq!(category(name), expected, "/{name}");
    }
    // "Jobs" means background processes, as it does for the `jobs` tool and RPC `list_jobs`.
    assert_eq!(command_spec("jobs").unwrap().name, "processes");
}
