use super::{AccountMode, AccountSummary, render, review_account};
use crate::args::{AccountCommand, AuthCommand, Cli, Command};
use clap::Parser;

fn account(key: &str, label: &str, active: bool, cooling: bool) -> AccountSummary {
    AccountSummary {
        key: key.to_owned(),
        label: label.to_owned(),
        active,
        cooling,
    }
}

fn parse(args: &[&str]) -> Result<(String, Option<AccountCommand>), clap::Error> {
    let cli = Cli::try_parse_from(args)?;
    match cli.command {
        Some(Command::Auth {
            action:
                Some(AuthCommand::Accounts {
                    provider: Some(provider),
                    action,
                    ..
                }),
            ..
        }) => Ok((provider, action)),
        _ => panic!("expected `dial auth accounts`"),
    }
}

#[test]
fn list_marks_the_active_account_and_notes_cooling_ones() {
    let out = render(
        "acme",
        &[
            account("a1", "one@example.com", true, false),
            account("a2", "two", false, true),
        ],
    );
    assert_eq!(out, "* a1  one@example.com\n  a2  two  (cooling down)\n");
}

#[test]
fn empty_list_says_nothing_is_stored() {
    assert_eq!(render("acme", &[]), "no stored acme accounts\n");
}

#[test]
fn control_characters_cannot_split_an_account_line() {
    let out = render(
        "acme",
        &[account("a1", "bad\x1b[2Jname\nline", false, false)],
    );
    assert_eq!(out.lines().count(), 1, "{out:?}");
    assert!(!out.contains('\x1b'), "{out:?}");
}

#[test]
fn bare_accounts_command_has_no_action() {
    let (provider, action) = parse(&["dial", "auth", "accounts", "acme"]).unwrap();
    assert_eq!(provider, "acme");
    assert!(action.is_none());
}

#[test]
fn list_accepts_json() {
    let (provider, action) =
        parse(&["dial", "auth", "accounts", "acme", "list", "--json"]).unwrap();
    assert_eq!(provider, "acme");
    assert!(matches!(action, Some(AccountCommand::List { json: true })));
}

#[test]
fn select_and_remove_take_an_account_key() {
    let (_, select) = parse(&["dial", "auth", "accounts", "acme", "select", "k1"]).unwrap();
    assert!(matches!(select, Some(AccountCommand::Select { ref key }) if key == "k1"));
    let (_, remove) = parse(&["dial", "auth", "accounts", "acme", "remove", "k2"]).unwrap();
    assert!(matches!(remove, Some(AccountCommand::Remove { ref key }) if key == "k2"));
}

#[test]
fn select_and_remove_require_a_key() {
    assert!(parse(&["dial", "auth", "accounts", "acme", "remove"]).is_err());
    assert!(parse(&["dial", "auth", "accounts", "acme", "select"]).is_err());
}

#[test]
fn account_review_requires_valid_index_and_fresh_confirmation() {
    let accounts = [
        account("a1", "one", true, false),
        account("a2", "two", false, false),
    ];
    for mode in [
        AccountMode::Select,
        AccountMode::Remove,
        AccountMode::Reauthenticate,
    ] {
        for (input, expected) in [
            ("2\nyes\n", Some("a2")),
            ("1\nyes\n", Some("a1")),
            ("0\nyes\n", None),
            ("3\nyes\n", None),
            ("1 yes\n", None),
            ("1\n", None),
            ("1\nno\n", None),
        ] {
            let selected =
                review_account(&accounts, mode, &mut input.as_bytes(), &mut Vec::new()).unwrap();
            assert_eq!(
                selected.map(|account| account.key.as_str()),
                expected,
                "{input:?}"
            );
        }
    }
}

#[test]
fn standalone_key_edits_have_no_credential_or_destination_arguments() {
    for action in ["set", "remove"] {
        let args = ["dial", "auth", "key", action];
        assert!(matches!(
            Cli::try_parse_from(args).unwrap().command,
            Some(Command::Auth {
                action: Some(AuthCommand::Key { .. }),
                ..
            })
        ));
        for extra in ["synthetic-token", "https://fixture.invalid/v1"] {
            assert!(
                Cli::try_parse_from(args.into_iter().chain([extra])).is_err(),
                "{action} {extra}"
            );
        }
    }
    assert!(
        parse(&[
            "dial",
            "auth",
            "accounts",
            "openai",
            "reauthenticate",
            "account-id"
        ])
        .is_err()
    );
}
