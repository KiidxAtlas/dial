use super::*;
use crate::args::command;

fn words(line: &str) -> Vec<String> {
    line.split('"')
        .enumerate()
        .flat_map(|(at, part)| {
            if at % 2 == 1 {
                vec![part.to_owned()]
            } else {
                part.split_whitespace().map(str::to_owned).collect()
            }
        })
        .collect()
}

#[test]
fn every_command_has_help_and_every_example_parses() {
    let root = command();
    for sub in root.get_subcommands().filter(|sub| !sub.is_hide_set()) {
        let name = sub.get_name();
        assert!(sub.get_about().is_some(), "{name} has no description");
        assert_eq!(
            COMMANDS.iter().filter(|help| help.name == name).count(),
            1,
            "{name} needs one entry in help.rs"
        );
    }
    for help in COMMANDS {
        for name in help.related.iter().chain([&help.name]) {
            assert!(root.find_subcommand(name).is_some(), "{name}");
        }
        assert!(!help.examples.is_empty(), "{} has no example", help.name);
        for (line, _) in help.examples {
            if let Err(error) = command().try_get_matches_from(words(line)) {
                assert_eq!(
                    error.kind(),
                    clap::error::ErrorKind::DisplayHelp,
                    "{line}: {error}"
                );
            }
        }
    }
}

#[test]
fn docs_links_exist_and_topics_do_not_shadow_commands() {
    let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let pages = COMMANDS
        .iter()
        .map(|help| help.docs)
        .chain(TOPICS.iter().map(|(_, page, _)| *page));
    for page in pages {
        assert!(docs.join(format!("{page}.md")).is_file(), "{page}");
    }
    for (name, ..) in TOPICS {
        assert!(command().find_subcommand(name).is_none(), "{name}");
    }
}

#[test]
fn short_help_fits_one_screen() {
    let help = short(&Style {
        color: false,
        ascii: false,
        width: None,
    });
    assert!(help.lines().count() <= 28, "{help}");
    assert!(
        help.lines().all(|line| line.chars().count() <= 80),
        "{help}"
    );
}
