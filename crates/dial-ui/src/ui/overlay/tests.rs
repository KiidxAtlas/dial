//! The keys every full-screen panel must agree on. Panel-specific keys are tested beside each panel.
use super::settings::testkit::*;
use super::*;
use crossterm::event::{Event, KeyCode};
use std::{collections::BTreeMap, time::Instant};

type Handle = Box<dyn FnMut(&Event, &Keymap) -> OverlayEvent>;

struct Case {
    name: &'static str,
    open: fn() -> Handle,
    /// Keys that start and fill a search or filter; one cancel must clear it, not close the panel.
    search: Option<&'static str>,
    /// Whether Enter opens an inner editor, which one cancel must leave.
    enter_opens: bool,
    /// Whether F1 opens a key sheet. The panels without one list all their keys in the footer.
    help: bool,
}

macro_rules! panel {
    ($panel:expr) => {
        panel!($panel, handle)
    };
    ($panel:expr, $method:ident) => {{
        let mut panel = $panel;
        Box::new(move |event: &Event, keys: &Keymap| panel.$method(event, keys)) as Handle
    }};
}

/// Every panel `ActiveOverlay` can show that lives in this crate, except Git: it reads a real
/// repository when it opens, so `git/tests.rs` drives it. Activity and Backup models live in
/// `dial-app` and are tested there.
const PANELS: &[Case] = &[
    Case {
        name: "commands",
        open: || {
            panel!(palette::PaletteOverlay::new(
                vec![palette::PaletteEntry {
                    command: crate::ui::composer::CommandEntry {
                        name: "rename".into(),
                        description: "Name this conversation".into(),
                        kind: crate::ui::composer::CommandKind::Builtin,
                        args_hint: Some("<title>".into()),
                    },
                    during_turn: "",
                }],
                false,
            ))
        },
        search: Some("ren"),
        enter_opens: true,
        help: true,
    },
    Case {
        name: "compute",
        open: || panel!(compute::ComputeOverlay::new()),
        search: None,
        enter_opens: false,
        help: false,
    },
    Case {
        name: "improve",
        open: || panel!(improve::ImproveOverlay::new(improve::View::default())),
        search: None,
        enter_opens: false,
        help: false,
    },
    Case {
        name: "extensions",
        open: || panel!(extensions::ExtensionsOverlay::new()),
        search: Some("/abc"),
        enter_opens: false,
        help: true,
    },
    Case {
        name: "stats",
        open: || {
            panel!(stats::StatsOverlay::new(vec![(
                "Session",
                "one\ntwo".into()
            )]))
        },
        search: Some("/two"),
        enter_opens: false,
        help: true,
    },
    Case {
        name: "settings",
        open: || {
            panel!(settings::SettingsOverlay::new(
                toml::Table::new(),
                toml::Table::new(),
                toml::Table::new(),
                Scope::Global,
                vec!["dark".into()],
            ))
        },
        search: Some("theme"),
        enter_opens: false,
        help: true,
    },
    Case {
        name: "model settings",
        open: || {
            panel!(
                model_settings::ModelSettingsOverlay::new(
                    "local".into(),
                    crate::llm::profiles::ModelProfile::minimal("mlx", "m"),
                ),
                event
            )
        },
        search: None,
        enter_opens: false,
        help: false,
    },
    Case {
        name: "image settings",
        open: || {
            panel!(
                image_settings::ImageSettingsOverlay::new(
                    "image".into(),
                    "Server",
                    Default::default(),
                    &["size", "seed"],
                    &[],
                ),
                event
            )
        },
        search: None,
        enter_opens: false,
        help: false,
    },
    Case {
        name: "history search",
        open: || {
            panel!(history_search::HistorySearchOverlay::new(
                "needle".into(),
                vec![],
                false
            ))
        },
        search: Some("/abc"),
        enter_opens: false,
        help: true,
    },
    Case {
        name: "models",
        open: || {
            panel!(models::ModelOverlay::new(
                Some(Default::default()),
                vec![],
                Scope::Global
            ))
        },
        search: Some("qwen"),
        enter_opens: false,
        help: true,
    },
    Case {
        name: "providers",
        open: || {
            panel!(providers::ProviderOverlay::new(
                Some(Default::default()),
                BTreeMap::new(),
                Box::new(|_| false),
                Scope::Global,
            ))
        },
        search: None,
        enter_opens: false,
        help: true,
    },
    Case {
        name: "shortcuts",
        open: || panel!(shortcuts::ShortcutOverlay::new()),
        search: Some("settings"),
        enter_opens: true,
        help: true,
    },
    Case {
        name: "workers",
        open: || panel!(crate::ui::subagent_hub::SubagentHub::new("s1".into())),
        search: Some("/abc"),
        enter_opens: false,
        help: true,
    },
    Case {
        name: "worker",
        open: || {
            let mut viewer = subagent_viewer::SubagentViewer::new(
                "w1".into(),
                "s1".into(),
                None,
                false,
                UiConfig::default(),
                Instant::now(),
            );
            Box::new(move |event, keys| viewer.handle(event, keys, Instant::now()))
        },
        search: None,
        enter_opens: false,
        help: true,
    },
    Case {
        name: "background processes",
        open: || panel!(jobs::JobsOverlay::new()),
        search: None,
        enter_opens: false,
        help: true,
    },
    Case {
        name: "peers",
        open: || panel!(peers::PeersOverlay::new(peers::PeersView::default())),
        search: None,
        enter_opens: false,
        help: true,
    },
];

#[test]
fn cancel_closes_a_panel_only_after_leaving_its_help_editor_and_search() {
    let mut problems = Vec::new();
    for case in PANELS {
        for (keys, cancel) in [
            (Keymap::defaults(), key(KeyCode::Esc)),
            (remapped_keys(), ctrl('g')),
        ] {
            let confirm = if cancel == ctrl('g') {
                ctrl('y')
            } else {
                key(KeyCode::Enter)
            };
            let mut layers = vec![
                ("no layer", vec![], 0),
                ("key release", vec![released(cancel.clone())], 0),
            ];
            if case.help {
                layers.push(("help", vec![key(KeyCode::F(1))], 1));
            }
            if let Some(search) = case.search {
                layers.push(("search", typed(search), 1));
            }
            if case.enter_opens {
                layers.push(("editor", vec![confirm.clone()], 1));
            }
            for (layer, open, inner) in layers {
                let mut panel = (case.open)();
                let mut fail = |what: &str| {
                    problems.push(format!("{}: {layer} with {cancel:?}: {what}", case.name))
                };
                for event in &open {
                    if matches!(panel(event, &keys), OverlayEvent::Close) {
                        fail("closed while opening");
                    }
                }
                for _ in 0..inner {
                    if !matches!(panel(&cancel, &keys), OverlayEvent::None) {
                        fail("cancel did not go back one step");
                    }
                }
                if !matches!(panel(&cancel, &keys), OverlayEvent::Close) {
                    fail("cancel did not close the panel");
                }
            }
            if matches!((case.open)()(&confirm, &keys), OverlayEvent::Close) {
                problems.push(format!("{}: confirm closed the panel", case.name));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
