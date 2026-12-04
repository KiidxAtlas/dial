use super::*;
use dial_protocol::{CommandAliasDescriptor, CommandDuringTurn};

fn sample_commands() -> Vec<CommandDescriptor> {
    vec![
        CommandDescriptor {
            name: "model".into(),
            usage: "/model [id]".into(),
            description: "pick model".into(),
            category: "model".into(),
            aliases: vec![CommandAliasDescriptor {
                name: "switch".into(),
                category: "model".into(),
            }],
            during_turn: CommandDuringTurn::Now,
            availability: CommandAvailability::Always,
            visible: true,
            everyday: true,
            expert_workflow: false,
            cli: Some("--model".into()),
            subcommands: vec![],
            note: None,
        },
        CommandDescriptor {
            name: "commit".into(),
            usage: "/commit".into(),
            description: "commit staged changes".into(),
            category: "review".into(),
            aliases: vec![],
            during_turn: CommandDuringTurn::AfterTurn,
            availability: CommandAvailability::NeedsGit,
            visible: true,
            everyday: false,
            expert_workflow: false,
            cli: None,
            subcommands: vec![],
            note: None,
        },
        CommandDescriptor {
            name: "hidden".into(),
            usage: "/hidden".into(),
            description: "internal".into(),
            category: "maintenance".into(),
            aliases: vec![],
            during_turn: CommandDuringTurn::Now,
            availability: CommandAvailability::Always,
            visible: false,
            everyday: false,
            expert_workflow: true,
            cli: None,
            subcommands: vec![],
            note: None,
        },
    ]
}

#[test]
fn empty_query_returns_visible_everyday_commands() {
    let index = CommandIndex::new(sample_commands());
    let hits = index.search("", LiveCommandContext::default());
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].descriptor.name, "model");
    assert_eq!(hits[0].unavailable_reason, None);
}

#[test]
fn query_matches_aliases_and_reports_live_availability() {
    let index = CommandIndex::new(sample_commands());
    let no_git = LiveCommandContext {
        has_git: Some(false),
        turn_running: false,
        has_session: true,
    };
    let alias_hits = index.search("/swi", no_git);
    assert_eq!(alias_hits.len(), 1);
    assert_eq!(alias_hits[0].descriptor.name, "model");

    let git_hits = index.search("commit", no_git);
    assert_eq!(git_hits.len(), 1);
    assert_eq!(
        git_hits[0].unavailable_reason,
        Some("needs a git repository")
    );
}
