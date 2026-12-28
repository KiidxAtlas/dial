#[test]
fn updates_refuse_each_nonterminal_service_and_can_retry_when_idle() {
    let idle = Inventory::default();
    for (work, service) in [
        (
            Inventory {
                apps: 1,
                ..idle.clone()
            },
            "App panel",
        ),
        (
            Inventory {
                scheduler: true,
                ..idle.clone()
            },
            "scheduler",
        ),
        (
            Inventory {
                download: true,
                ..idle.clone()
            },
            "Model download",
        ),
        (
            Inventory {
                host_setup: true,
                ..idle.clone()
            },
            "host setup",
        ),
    ] {
        assert!(work.allow_update().unwrap_err().contains(service));
    }
    assert_eq!(idle.allow_update(), Ok(()));
}
#[test]
fn quit_shares_pending_dialog_and_rechecks_work_after_consent() {
    let mut consent = Consent::default();
    let idle = Inventory::default();
    let active = Inventory {
        sessions: 1,
        ..idle.clone()
    };
    assert_eq!(consent.request(&idle), Decision::Exit);
    assert_eq!(consent.request(&active), Decision::Ask);
    assert_eq!(consent.request(&active), Decision::Wait);
    consent = Consent::Granted(active.clone());
    assert_eq!(
        consent.request(&Inventory {
            shells: 1,
            ..active.clone()
        }),
        Decision::Ask
    );
    consent = Consent::Granted(active.clone());
    assert_eq!(consent.request(&active), Decision::Exit);
}
use super::*;
#[test]
fn placement_respects_work_area_and_frame_after_display_changes() {
    let stored = Placement {
        x: Some(4000.),
        y: Some(-10.),
        width: 900.,
        height: 1200.,
        ..Placement::default()
    };
    assert_eq!(stored.fit(1200., 800., 10., 30.), (900., 770., 290., 0.));
    assert_eq!(stored.fit(520., 390., 20., 30.), (500., 360., 0., 0.));
    assert_eq!(
        Placement::default().fit(1920., 1080., 0., 0.),
        (1380., 880., 270., 100.)
    );
}

#[test]
fn background_requires_explicit_close_choice_without_voice() {
    use MessageDialogResult::{Cancel, Custom, No, Yes};
    let active = Inventory {
        sessions: 1,
        ..Inventory::default()
    };
    let voice = Inventory {
        voice_busy: true,
        ..active.clone()
    };
    for (request, work, allowed) in [
        (Request::Close, active.clone(), true),
        (Request::Quit, active.clone(), false),
        (Request::Close, voice, false),
        (Request::Close, Inventory::default(), false),
    ] {
        assert_eq!(request.offers_background(&work), allowed);
        assert_eq!(
            request.choice(&work, Custom(BACKGROUND.into())),
            if allowed {
                Choice::Background
            } else {
                Choice::Cancel
            }
        );
        assert_eq!(request.choice(&work, Custom(QUIT.into())), Choice::Quit);
        for dismissed in [Cancel, Custom("Cancel".into()), Yes, No] {
            assert_eq!(request.choice(&work, dismissed), Choice::Cancel);
        }
    }
}

#[test]
fn detach_requires_the_same_isolated_supervised_turn() {
    let target = DetachTarget {
        tab: 42,
        session: "chat".into(),
        run: "first".into(),
    };
    let active = Inventory {
        sessions: 1,
        detachable: Some(target.clone()),
        ..Inventory::default()
    };
    let detach = || MessageDialogResult::Custom(DETACH.into());
    assert_eq!(Request::Quit.choice(&active, detach()), Choice::Detach);
    let confirmed = || Consent::Detach(active.clone());
    assert!(confirmed().allows_detach(&active));
    assert!(!Consent::Granted(active.clone()).allows_detach(&active));
    for changed in [
        Inventory {
            voice_busy: true,
            ..active.clone()
        },
        Inventory {
            shells: 1,
            ..active.clone()
        },
        Inventory {
            sessions: 2,
            ..active.clone()
        },
        Inventory {
            detachable: None,
            ..active.clone()
        },
    ] {
        assert_eq!(Request::Close.choice(&changed, detach()), Choice::Cancel);
        assert!(!confirmed().allows_detach(&changed));
        assert_eq!(confirmed().request(&changed), Decision::Ask);
    }
    for replacement in [
        DetachTarget {
            tab: 43,
            ..target.clone()
        },
        DetachTarget {
            session: "other".into(),
            ..target.clone()
        },
        DetachTarget {
            run: "next".into(),
            ..target
        },
    ] {
        let changed = Inventory {
            detachable: Some(replacement),
            ..active.clone()
        };
        let mut consent = confirmed();
        assert_eq!(consent.request(&active), Decision::Exit);
        assert!(!consent.allows_detach(&changed));
        assert_eq!(consent.request(&changed), Decision::Ask);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn menu_items_are_unique_and_name_commands_the_page_has() {
    use super::{COMMAND_PREFIX, COMMANDS, menu_command};
    let page = include_str!("../../../../src/commands.ts");
    let mut ids = std::collections::BTreeSet::new();
    let mut keys = std::collections::BTreeSet::from(["Cmd+,", "Cmd+Q"]);
    for (menu, id, label, accelerator) in COMMANDS {
        assert!(["File", "Edit", "View", "Window", "Help"].contains(menu));
        if id.is_empty() {
            continue;
        }
        assert!(ids.insert(*id), "{id} is listed twice");
        assert!(!label.is_empty(), "{id} has no label");
        assert!(
            *id == "palette" || page.contains(&format!("id: \"{id}\"")),
            "commands.ts has no {id}"
        );
        assert!(
            accelerator.is_empty() || keys.insert(accelerator),
            "{accelerator} is used twice"
        );
        // Tauri drops a shortcut it cannot parse without an error. Its menu parser is private, so
        // this uses the global-shortcut one, which reads the same key names.
        assert!(
            accelerator.is_empty()
                || accelerator
                    .parse::<tauri_plugin_global_shortcut::Shortcut>()
                    .is_ok(),
            "{accelerator} is not a shortcut"
        );
        assert_eq!(menu_command(&format!("{COMMAND_PREFIX}{id}")), Some(*id));
    }
    assert!(page.contains("id: \"settings\""));
    assert_eq!(menu_command("dial-quit"), None);
}
