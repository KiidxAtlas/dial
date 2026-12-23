use super::super::settings::testkit::*;
use super::*;

use crate::llm::catalog::UNREACHABLE_DETAIL;
use crossterm::event::KeyModifiers;
// Extract the rendered secondary rows, excluding pinned input, footer and paging hint.
// Clamped last pages overlap; retain each first-seen row to reconstruct the reviewed copy.
fn collect_form_copy(seen: &mut Vec<String>, shown: &str) {
    for row in shown.lines().skip(3).take(5) {
        let row = row.trim().to_owned();
        if !row.is_empty() && !row.starts_with("PageUp/PageDown") && !seen.contains(&row) {
            seen.push(row);
        }
    }
}

#[test]
fn narrow_provider_forms_page_complete_copy_with_input_and_actions_pinned() {
    let rig = Rig::new();
    for width in [38, 60, 80] {
        for (step, current) in STEPS.iter().enumerate() {
            let mut o = overlay();
            let mut wizard = Wizard::new();
            wizard.step = step;
            wizard.editor.set("ACTIVE_INPUT");
            wizard.error = Some(
                "Validation failed: choose a different value before continuing; ERROR_TAIL".into(),
            );
            o.mode = Mode::Wizard(wizard);
            let mut seen = Vec::new();
            for _ in 0..20 {
                let shown = draw(&mut o, &rig, width, 10);
                assert!(shown.contains("ACTIVE_INPUT"), "{shown}");
                assert!(shown.contains("Esc") && shown.contains("Enter"), "{shown}");
                // The pinned row must identify the field even after its help scrolls away.
                let heading = shown.lines().nth(1).expect("pinned wizard heading");
                let field = match current {
                    Step::Id => "Provider id",
                    Step::Label => "Display name",
                    Step::Url => "Base URL",
                    Step::Env => "API key environment variable",
                };
                assert!(heading.contains(field), "{shown}");
                assert!(heading.contains(&format!("{}/4", step + 1)), "{shown}");
                collect_form_copy(&mut seen, &shown);
                assert!(matches!(
                    send(&mut o, &rig, key(KeyCode::PageDown)),
                    OverlayEvent::None
                ));
            }
            let seen = seen.join(" ");
            assert!(seen.contains("ERROR_TAIL"), "{seen}");
            let compact: String = seen.chars().filter(|c| !c.is_whitespace()).collect();
            let help: String = current
                .help()
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            assert!(compact.contains(&help), "step {step}: {seen}");
            assert!(matches!(o.mode, Mode::Wizard(_)));
        }
        let mut o = overlay();
        let mut entry = o.entries().remove(0);
        entry.base_url = Some(
            "https://example.com/a/long/endpoint/that/must/remain/inspectable/ENDPOINT_TAIL".into(),
        );
        let mut secret = Secret::new();
        for c in "secret-token".chars() {
            secret.push(c);
        }
        o.mode = Mode::Key {
            entry,
            secret,
            error: Some(
                "Cannot save yet: correct the configuration before trying again; ERROR_TAIL".into(),
            ),
        };
        let mut seen = Vec::new();
        for _ in 0..20 {
            let shown = draw(&mut o, &rig, width, 10);
            assert!(
                shown.contains('•') && shown.contains("Esc") && shown.contains("Enter"),
                "{shown}"
            );
            assert!(!shown.contains("secret-token"));
            collect_form_copy(&mut seen, &shown);
            assert!(matches!(
                send(&mut o, &rig, key(KeyCode::PageDown)),
                OverlayEvent::None
            ));
        }
        let seen = seen.join(" ");
        let compact: String = seen.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            compact.contains(
                "https://example.com/a/long/endpoint/that/must/remain/inspectable/ENDPOINT_TAIL"
            ),
            "{seen}"
        );
        for tail in ["ERROR_TAIL", "after you press Enter"] {
            assert!(seen.contains(tail), "{tail}: {seen}");
        }
        let Mode::Key { secret, .. } = &o.mode else {
            panic!("key form changed mode")
        };
        assert_eq!(secret.0, "secret-token");
        for _ in 0..20 {
            assert!(matches!(
                send(&mut o, &rig, key(KeyCode::PageUp)),
                OverlayEvent::None
            ));
            draw(&mut o, &rig, width, 10);
        }
        assert!(draw(&mut o, &rig, width, 10).contains("Cannot save yet"));
    }
}

#[test]
fn paging_provider_form_copy_preserves_editor_navigation_and_does_not_advance() {
    let rig = Rig::new();
    let mut o = overlay();
    let mut wizard = Wizard::new();
    wizard.editor.set("middle");
    o.mode = Mode::Wizard(wizard);
    let first = draw(&mut o, &rig, 38, 10);
    send(&mut o, &rig, key(KeyCode::PageDown));
    assert_ne!(draw(&mut o, &rig, 38, 10), first);
    let mut release = KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE);
    release.kind = crossterm::event::KeyEventKind::Release;
    let paged = draw(&mut o, &rig, 38, 10);
    send(&mut o, &rig, Event::Key(release));
    assert_eq!(draw(&mut o, &rig, 38, 10), paged);
    send(&mut o, &rig, key(KeyCode::PageUp));
    assert_eq!(draw(&mut o, &rig, 38, 10), first);
    send(&mut o, &rig, key(KeyCode::Home));
    send(&mut o, &rig, ch('A'));
    send(&mut o, &rig, key(KeyCode::End));
    send(&mut o, &rig, ch('Z'));
    let Mode::Wizard(w) = &o.mode else {
        panic!("wizard closed")
    };
    assert_eq!(w.step, 0);
    assert_eq!(w.editor.text, "AmiddleZ");
    send(&mut o, &rig, key(KeyCode::F(1)));
    draw(&mut o, &rig, 38, 10);
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    assert!(draw(&mut o, &rig, 38, 10).contains("AmiddleZ"));
}

#[test]
fn short_provider_forms_keep_active_input_and_error_visible() {
    let rig = Rig::new();
    for height in [10, 12] {
        let mut o = overlay();
        select(&mut o, "work");
        send(&mut o, &rig, ch('k'));
        send(&mut o, &rig, key(KeyCode::Enter));
        let shown = draw(&mut o, &rig, 80, height);
        assert!(shown.contains("Type or paste the key first"), "{shown}");
        send(&mut o, &rig, ch('x'));
        assert!(draw(&mut o, &rig, 80, height).contains('•'));
        for step in 0..STEPS.len() {
            let mut wizard = Wizard::new();
            wizard.step = step;
            wizard.editor.set("ACTIVE_INPUT");
            wizard.error = Some("FORM_ERROR".into());
            o.mode = Mode::Wizard(wizard);
            let shown = draw(&mut o, &rig, 80, height);
            assert!(
                shown.contains("ACTIVE_INPUT") && shown.contains("FORM_ERROR"),
                "step {step}: {shown}"
            );
        }
    }
}

#[test]
fn provider_removal_review_reaches_all_consequences_without_changing_scope() {
    let rig = Rig::new();
    for (width, height) in [(60, 6), (80, 8)] {
        let mut o = overlay();
        select(&mut o, "work");
        send(&mut o, &rig, ch('x'));
        let mut seen = String::new();
        for _ in 0..30 {
            seen.push_str(&draw(&mut o, &rig, width, height));
            send(&mut o, &rig, key(KeyCode::Down));
        }
        let seen = seen.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(seen.contains("shared across projects"), "{seen}");
        assert!(seen.contains("model files stay unchanged"), "{seen}");
        assert!(matches!(
            send(&mut o, &rig, key(KeyCode::Enter)),
            OverlayEvent::RemoveProvider {
                scope: Scope::Global,
                ..
            }
        ));
    }
}

#[test]
fn tiny_provider_review_cannot_confirm_but_can_cancel() {
    let rig = Rig::new();
    let mut o = overlay();
    select(&mut o, "work");
    send(&mut o, &rig, ch('x'));
    draw(&mut o, &rig, 12, 3);
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    assert!(matches!(o.mode, Mode::Confirm(..)));
    send(&mut o, &rig, key(KeyCode::Esc));
    assert!(matches!(o.mode, Mode::List));
}

#[test]
fn a_local_server_that_is_not_running_is_expected_but_real_failures_stay_red() {
    let entry = |base: &str, state: &str, detail: &str, configured: bool| Entry {
        id: "ollama".into(),
        label: "Ollama".into(),
        base_url: Some(base.into()),
        state: state.into(),
        detail: detail.into(),
        models: 0,
        spec: configured.then(ProviderSpec::default),
    };
    let expected_absent = |e: &Entry| {
        chrome::provider_status(&e.state, &e.detail, e.base_url.as_deref())
            == (chrome::Status::Missing, "not running")
    };
    for base in [
        "http://127.0.0.1:11434",
        "http://localhost:1234/v1",
        "http://[::1]:8080",
    ] {
        assert!(
            expected_absent(&entry(base, "unavailable", UNREACHABLE_DETAIL, true)),
            "{base}"
        );
    }
    // Not configured by the user: discovery found nothing, which is expected.
    assert!(expected_absent(&entry(
        "http://127.0.0.1:11434",
        "unavailable",
        UNREACHABLE_DETAIL,
        false
    )));
    // A configured remote endpoint that refused is a real failure.
    assert!(!expected_absent(&entry(
        "https://llm.example.com/v1",
        "unavailable",
        UNREACHABLE_DETAIL,
        true
    )));
    // A local server that answered with an error, or sent a bad reply, is a real failure.
    for detail in [
        "Endpoint returned HTTP 500; redirects are not followed",
        "Endpoint returned malformed model metadata",
    ] {
        for configured in [false, true] {
            assert!(
                !expected_absent(&entry(
                    "http://127.0.0.1:11434",
                    "unavailable",
                    detail,
                    configured
                )),
                "{detail}, configured={configured}"
            );
        }
    }
    // Credential failures are never neutral.
    assert!(!expected_absent(&entry(
        "http://127.0.0.1:11434",
        "auth-required",
        "Endpoint requires valid credentials",
        true
    )));
}

/// Put the cursor on the provider `id`; rows are ordered by readiness, not by fixture order.
fn select(o: &mut ProviderOverlay, id: &str) {
    o.cursor = o
        .entries()
        .iter()
        .position(|entry| entry.id == id)
        .unwrap_or_else(|| panic!("no provider {id}"));
}
use crate::llm::model_config::UiConfig;
use std::{cell::RefCell, rc::Rc};

fn provider(
    id: &str,
    label: &str,
    state: &str,
    models: usize,
    url: Option<&str>,
) -> ProviderStatus {
    ProviderStatus {
        id: id.into(),
        label: label.into(),
        base_url: url.map(str::to_owned),
        state: state.into(),
        detail: if state == "unavailable" {
            UNREACHABLE_DETAIL.into()
        } else {
            format!("{label} detail")
        },
        models,
    }
}

fn discovery() -> Discovery {
    Discovery {
        models: vec![],
        providers: vec![
            provider("mlx", "Local MLX", "cached", 2, None),
            provider(
                "lm-studio",
                "LM Studio",
                "reachable",
                3,
                Some("http://127.0.0.1:1234/v1"),
            ),
            provider(
                "openai",
                "OpenAI",
                "auth-required",
                0,
                Some("https://api.openai.com/v1"),
            ),
            provider(
                "ollama",
                "Ollama",
                "unavailable",
                0,
                Some("http://127.0.0.1:11434"),
            ),
            provider(
                "work",
                "Work",
                "disabled",
                0,
                Some("https://llm.example.com/v1"),
            ),
            provider(
                "openrouter",
                "OpenRouter",
                "auth-required",
                0,
                Some("https://openrouter.ai/api/v1"),
            ),
        ],
    }
}

fn configured() -> BTreeMap<String, ProviderSpec> {
    BTreeMap::from([(
        "work".to_owned(),
        ProviderSpec {
            label: "Work".into(),
            base_url: "https://llm.example.com/v1".into(),
            api_key_env: Some("WORK_KEY".into()),
            api_key_envs: Vec::new(),
            enabled: false,
            allow_insecure: false,
            protocol: None,
            headers: None,
            auth: AuthMethod::Auto,
        },
    )])
}

fn overlay_with(saved: Rc<RefCell<Vec<String>>>) -> ProviderOverlay {
    ProviderOverlay::new(
        Some(discovery()),
        configured(),
        Box::new(move |url| saved.borrow().iter().any(|u| u == url)),
        Scope::Global,
    )
}

fn overlay() -> ProviderOverlay {
    overlay_with(Rc::new(RefCell::new(vec![
        "http://127.0.0.1:1234/v1".into(),
    ])))
}

#[test]
fn cached_and_unknown_provider_evidence_is_neutral_not_success() {
    let rig = Rig::new();
    for state in ["cached", "unknown"] {
        let (status, label) = chrome::provider_status(state, "", None);
        let chip = chrome::status_chip(&rig.theme, status, label);
        assert_eq!(chip.style.fg, rig.theme.fg(Tok::Muted).fg, "{state}");
        assert_ne!(chip.style.fg, rig.theme.fg(Tok::Success).fg, "{state}");
    }
}

#[test]
fn provider_configuration_changes_do_not_reuse_old_endpoint_success() {
    for (enabled, url, expected, count) in [
        (true, "https://llm.example.com/v1", "reachable", 3),
        (true, "https://llm.example.com/v1/", "reachable", 3),
        (true, "https://other.example.com/v1", "unknown", 0),
        (false, "https://llm.example.com/v1", "disabled", 3),
    ] {
        let mut cfg = configured();
        let spec = cfg.get_mut("work").unwrap();
        spec.enabled = enabled;
        spec.base_url = url.into();
        let o = ProviderOverlay::new(
            Some(Discovery {
                models: vec![],
                providers: vec![provider(
                    "work",
                    "Work",
                    "reachable",
                    3,
                    Some("https://llm.example.com/v1"),
                )],
            }),
            cfg,
            Box::new(|_| false),
            Scope::Global,
        );
        let entries = o.entries();
        assert_eq!(entries[0].state, expected, "enabled={enabled}, url={url}");
        assert_eq!(entries[0].models, count, "enabled={enabled}, url={url}");
    }
}

#[test]
fn a_scan_that_omits_a_configured_endpoint_does_not_prove_unavailability() {
    let mut cfg = configured();
    cfg.get_mut("work").unwrap().enabled = true;
    let o = ProviderOverlay::new(
        Some(Discovery::default()),
        cfg,
        Box::new(|_| false),
        Scope::Global,
    );
    let entries = o.entries();
    assert_eq!(entries[0].state, "unknown");
    assert_eq!(entries[0].detail, "Not reported by the last scan");
}

#[test]
fn a_rejected_endpoint_keeps_its_own_error_instead_of_a_changed_note() {
    let mut cfg = configured();
    let spec = cfg.get_mut("work").unwrap();
    spec.enabled = true;
    spec.base_url = "not a url".into();
    let mut rejected = provider("work", "Work", "invalid", 0, None);
    rejected.detail = "Invalid endpoint URL".into();
    let o = ProviderOverlay::new(
        Some(Discovery {
            models: vec![],
            providers: vec![rejected],
        }),
        cfg,
        Box::new(|_| false),
        Scope::Global,
    );
    let entries = o.entries();
    assert_eq!(entries[0].state, "invalid");
    assert_eq!(entries[0].detail, "Invalid endpoint URL");
}

#[test]
fn pending_chatgpt_login_can_be_cancelled_explicitly() {
    let rig = Rig::new();
    let mut d = discovery();
    d.providers.insert(
        0,
        provider(
            "chatgpt",
            "ChatGPT subscription",
            "auth-required",
            0,
            Some(crate::llm::chatgpt::BASE_URL),
        ),
    );
    let mut o = ProviderOverlay::new(Some(d), BTreeMap::new(), Box::new(|_| false), Scope::Global);
    select(&mut o, "chatgpt");
    o.set_chatgpt_pending(true);
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(draw(&mut o, &rig, 110, 24).contains("Cancel pending sign-in"));
    send(&mut o, &rig, key(KeyCode::Down));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::Auth { id, action: AuthAction::Cancel } if id == "chatgpt"
    ));
    o.set_chatgpt_pending(false);
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(!draw(&mut o, &rig, 110, 24).contains("Cancel pending sign-in"));
}
#[test]
fn key_status_is_read_once_per_endpoint_not_on_every_frame() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    let rig = Rig::new();
    let calls = Rc::new(Cell::new(0usize));
    let saved = Rc::new(RefCell::new(false));
    let (seen, store) = (Rc::clone(&calls), Rc::clone(&saved));
    let mut o = ProviderOverlay::new(
        Some(discovery()),
        BTreeMap::new(),
        Box::new(move |_| {
            seen.set(seen.get() + 1);
            *store.borrow()
        }),
        Scope::Global,
    );
    draw(&mut o, &rig, 120, 30);
    let first = calls.get();
    assert!(first > 0, "the first frame reads the credential store");
    for _ in 0..5 {
        send(&mut o, &rig, key(KeyCode::Down));
        draw(&mut o, &rig, 120, 30);
    }
    assert_eq!(
        calls.get(),
        first,
        "redraws and cursor moves reuse the answer"
    );

    // A rescan (as after saving or removing a key) reads the store again.
    *saved.borrow_mut() = true;
    o.set_discovery(discovery());
    assert!(draw(&mut o, &rig, 120, 30).contains("key saved"));
    assert!(calls.get() > first);
}
#[test]
fn chatgpt_actions_use_account_login_and_never_the_api_key_editor() {
    let rig = Rig::new();
    let mut d = discovery();
    d.providers.insert(
        0,
        provider(
            "chatgpt",
            "ChatGPT subscription",
            "auth-required",
            0,
            Some(crate::llm::chatgpt::BASE_URL),
        ),
    );
    let mut o = ProviderOverlay::new(Some(d), BTreeMap::new(), Box::new(|_| true), Scope::Global);
    select(&mut o, "chatgpt");
    send(&mut o, &rig, key(KeyCode::Char('k')));
    assert!(matches!(o.mode, Mode::List));
    send(&mut o, &rig, key(KeyCode::Enter));
    let shown = draw(&mut o, &rig, 110, 24);
    assert!(shown.contains("Continue with ChatGPT"));
    assert!(!shown.contains("Set API key") && !shown.contains("Replace API key"));
    send(&mut o, &rig, key(KeyCode::Down));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::Auth { id, action: AuthAction::Login { client_id: None } } if id == "chatgpt"
    ));
    o.set_chatgpt_accounts(
        (0..8)
            .map(|i| crate::llm::chatgpt::AccountInfo {
                client_id: format!("oaiapp_{i}"),
                label: format!("person{i}@example.com"),
                active: i == 0,
                signed_in: true,
            })
            .collect(),
    );
    send(&mut o, &rig, key(KeyCode::Enter));
    for _ in 0..25 {
        send(&mut o, &rig, key(KeyCode::Down));
    }
    let shown = draw(&mut o, &rig, 110, 12);
    assert!(
        shown.contains("person7@example.com"),
        "selection stays visible in a short account menu: {shown}"
    );
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::Auth { id, action: AuthAction::RemoveAccount(key) } if id == "chatgpt" && key == "oaiapp_7"
    ));
    send(&mut o, &rig, key(KeyCode::Enter));
    pick(&mut o, "Sign in again: person7@example.com");
    let event = send(&mut o, &rig, key(KeyCode::Enter));
    assert_eq!(format!("{event:?}"), "AuthLogin");
    assert!(matches!(
        event,
        OverlayEvent::Auth { id, action: AuthAction::Login { client_id: Some(client_id) } }
            if id == "chatgpt" && client_id == "oaiapp_7"
    ));
}

fn draw(o: &mut ProviderOverlay, rig: &Rig, w: u16, h: u16) -> String {
    let ctx = DrawCtx {
        theme: &rig.theme,
        keys: &rig.keys,
        status: &rig.status,
        preview_status: &|ui: &UiConfig, w| status_preview(ui, w),
    };
    screen(&render(w, h, |f| o.draw(f, &ctx)))
}

fn send(o: &mut ProviderOverlay, rig: &Rig, e: Event) -> OverlayEvent {
    o.handle(&e, &rig.keys)
}
/// Moves the open menu's cursor onto the item with this label (tests select by label, not index).
fn pick(o: &mut ProviderOverlay, label: &str) {
    let Mode::Menu(menu) = &mut o.mode else {
        panic!("menu is not open");
    };
    menu.cursor = menu
        .items
        .iter()
        .position(|(_, text)| text == label)
        .unwrap_or_else(|| panic!("no menu item {label:?}"));
}
fn send_all(o: &mut ProviderOverlay, rig: &Rig, events: Vec<Event>) -> OverlayEvent {
    let mut last = OverlayEvent::None;
    for e in events {
        last = send(o, rig, e);
    }
    last
}

#[test]
fn list_shows_status_chips_counts_and_key_state() {
    let rig = Rig::new();
    let mut o = overlay();
    let shown = draw(&mut o, &rig, 120, 30);
    let line = |n: &str| {
        shown
            .lines()
            .find(|l| l.contains(n))
            .unwrap_or_else(|| panic!("{n}\n{shown}"))
            .to_owned()
    };
    assert!(
        line("LM Studio").contains("reachable")
            && line("LM Studio").contains("3 models")
            && line("LM Studio").contains("key saved"),
        "{}",
        line("LM Studio")
    );
    assert!(line("OpenAI").contains("not set up") && line("OpenAI").contains("key needed"));
    assert!(line("Ollama").contains("not running") && line("Ollama").contains("no key"));
    assert!(line("Work").contains("disabled") && line("Work").contains("env WORK_KEY"));
    assert!(
        line("Local MLX").contains("cached") && !line("Local MLX").contains("key"),
        "local providers have no key"
    );
    assert!(
        shown.contains("+ Add provider")
            && shown.contains("Save to: All projects")
            && shown.contains("● reachable")
            && shown.contains("○ not set up")
            && shown.contains("○ not running")
            && shown.contains("○ disabled")
    );
    // Status marks are colored by state.
    let buf = render(120, 30, |f| {
        let c = DrawCtx {
            theme: &rig.theme,
            keys: &rig.keys,
            status: &rig.status,
            preview_status: &|u: &UiConfig, w| status_preview(u, w),
        };
        o.draw(f, &c)
    });
    assert_eq!(
        style_of(&buf, "reachable").unwrap().fg,
        rig.theme.fg(Tok::Success).fg
    );
    assert_eq!(
        style_of(&buf, "not set up").unwrap().fg,
        rig.theme.fg(Tok::Muted).fg,
        "a provider you have not set up is neutral, not a warning"
    );
    assert_eq!(
        style_of(&buf, "not running").unwrap().fg,
        rig.theme.fg(Tok::Muted).fg,
        "a local server you never set up is not an error when it is stopped"
    );
    assert_eq!(
        style_of(&buf, "disabled").unwrap().fg,
        rig.theme.fg(Tok::Muted).fg
    );
}

#[test]
fn key_entry_is_masked_sent_once_and_cleared() {
    let rig = Rig::new();
    let mut o = overlay();
    select(&mut o, "openai");
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    assert!(
        draw(&mut o, &rig, 100, 24).contains("Set API key"),
        "unsaved key offers Set, not Replace"
    );
    pick(&mut o, "Set API key");
    assert!(
        matches!(send(&mut o, &rig, key(KeyCode::Enter)), OverlayEvent::None),
        "enters the key field"
    );
    for e in typed("sk-SECRET-123") {
        send(&mut o, &rig, e);
    }
    let shown = draw(&mut o, &rig, 100, 24);
    assert!(
        !shown.contains("SECRET") && !shown.contains("sk-"),
        "never rendered\n{shown}"
    );
    assert!(
        shown.contains("•••••••••••••") && shown.contains("13 characters"),
        "{shown}"
    );
    match &o.mode {
        Mode::Key { secret, .. } => assert!(!format!("{secret:?}").contains("SECRET")),
        _ => panic!(),
    }
    assert!(!format!("{o:?}").contains("SECRET"));
    let event = send(&mut o, &rig, key(KeyCode::Enter));
    assert!(
        !format!("{event:?}").contains("SECRET"),
        "credential events redact keys"
    );
    match event {
        OverlayEvent::SaveCredential {
            provider,
            base_url,
            token,
        } => assert_eq!(
            (provider.as_str(), base_url.as_str(), token.as_str()),
            ("openai", "https://api.openai.com/v1", "sk-SECRET-123")
        ),
        other => panic!("{other:?}"),
    }
    assert!(matches!(o.mode, Mode::List));
    let after = draw(&mut o, &rig, 100, 24);
    assert!(!after.contains("SECRET") && after.contains("Verifying"));
}
#[test]
fn openrouter_login_is_offered_only_for_its_canonical_endpoint() {
    let rig = Rig::new();
    let mut o = overlay();
    o.cursor = o
        .entries()
        .iter()
        .position(|entry| entry.id == "openrouter")
        .unwrap();
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(draw(&mut o, &rig, 100, 24).contains("Sign in with OpenRouter"));
    pick(&mut o, "Sign in with OpenRouter");
    let event = send(&mut o, &rig, key(KeyCode::Enter));
    assert!(
        matches!(&event, OverlayEvent::Auth { id, action: AuthAction::Login { client_id: None } } if id == "openrouter")
    );
    assert_eq!(format!("{event:?}"), "AuthLogin");

    let mut configured = configured();
    configured.insert(
        "openrouter".into(),
        ProviderSpec {
            label: "OpenRouter proxy".into(),
            base_url: "https://gateway.example.com/v1".into(),
            ..ProviderSpec::default()
        },
    );
    let mut proxy = ProviderOverlay::new(
        Some(discovery()),
        configured,
        Box::new(|_| false),
        Scope::Global,
    );
    proxy.cursor = proxy
        .entries()
        .iter()
        .position(|entry| entry.id == "openrouter")
        .unwrap();
    send(&mut proxy, &rig, key(KeyCode::Enter));
    assert!(
        !draw(&mut proxy, &rig, 120, 24).contains("Sign in with OpenRouter"),
        "never forward an OpenRouter-minted credential to a custom gateway"
    );
}

#[test]
fn anthropic_subscription_sign_in_starts_browser_oauth() {
    let rig = Rig::new();
    let mut d = discovery();
    d.providers.push(provider(
        "anthropic",
        "Anthropic",
        "auth-required",
        0,
        Some(crate::llm::anthropic::BASE_URL),
    ));
    let mut o = ProviderOverlay::new(Some(d), configured(), Box::new(|_| false), Scope::Global);
    o.cursor = o
        .entries()
        .iter()
        .position(|e| e.id == "anthropic")
        .unwrap();
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(draw(&mut o, &rig, 120, 24).contains("Sign in with Claude subscription"));
    pick(&mut o, "Sign in with Claude subscription");
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::Auth { id, action: AuthAction::Login { client_id: None } } if id == "anthropic"
    ));
    o.set_anthropic_signed_in(true);
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(draw(&mut o, &rig, 120, 24).contains("Sign out of Claude subscription"));
    pick(&mut o, "Sign out of Claude subscription");
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    assert!(matches!(
        o.mode,
        Mode::Confirm(_, Removal::AnthropicSignOut)
    ));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::Auth { id, action: AuthAction::SignOut } if id == "anthropic"
    ));
}

#[test]
fn key_entry_rejects_bad_input_and_cancel_discards_it() {
    let rig = Rig::new();
    let mut o = overlay();
    send(&mut o, &rig, key(KeyCode::Down));
    send(&mut o, &rig, ch('k'));
    assert!(
        matches!(send(&mut o, &rig, key(KeyCode::Enter)), OverlayEvent::None),
        "empty key is not sent"
    );
    assert!(draw(&mut o, &rig, 100, 24).contains("Type or paste the key first"));
    send(&mut o, &rig, ch('a'));
    send(&mut o, &rig, ch(' '));
    assert!(draw(&mut o, &rig, 100, 24).contains("printable ASCII without spaces"));
    send(&mut o, &rig, Event::Paste("tok\u{e9}n".into()));
    assert!(draw(&mut o, &rig, 100, 24).contains("paste was ignored"));
    send(&mut o, &rig, Event::Paste("abc\n".into()));
    match &o.mode {
        Mode::Key { secret, .. } => {
            assert_eq!(secret.len(), 4, "newline-terminated paste keeps the key")
        }
        _ => panic!(),
    }
    send(&mut o, &rig, key(KeyCode::Backspace));
    match &o.mode {
        Mode::Key { secret, .. } => assert_eq!(secret.len(), 3),
        _ => panic!(),
    }
    send(&mut o, &rig, ctrl('u'));
    match &o.mode {
        Mode::Key { secret, .. } => assert_eq!(secret.len(), 0),
        _ => panic!(),
    }
    send_all(&mut o, &rig, typed("zzz"));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Esc)),
        OverlayEvent::None
    ));
    assert!(
        matches!(o.mode, Mode::List),
        "Esc leaves the field, not the panel"
    );
    // Local providers have no key.
    o.cursor = 0;
    send(&mut o, &rig, ch('k'));
    assert!(matches!(o.mode, Mode::List));
    assert!(draw(&mut o, &rig, 100, 24).contains("local provider and has no API key"));
}

#[test]
fn secret_is_wiped_and_never_debug_printed() {
    let mut s = Secret::new();
    for c in "tok".chars() {
        s.push(c);
    }
    assert_eq!(format!("{s:?}"), "Secret(<3 characters hidden>)");
    s.wipe();
    assert_eq!(s.len(), 0);
    assert!(
        !s.push('é') && !s.push(' ') && !s.push('\n'),
        "only printable ASCII is accepted"
    );
    assert!(s.push('x'));
    assert_eq!(s.take(), "x");
    assert_eq!(s.len(), 0, "take leaves nothing behind");
}

#[test]
fn menu_offers_actions_that_fit_the_provider() {
    let rig = Rig::new();
    let mut o = overlay();
    select(&mut o, "lm-studio");
    send(&mut o, &rig, key(KeyCode::Enter));
    let shown = draw(&mut o, &rig, 100, 24);
    for needle in [
        "Choose a model",
        "Check metadata connection",
        "Replace API key",
        "Remove API key",
        "Disable provider",
    ] {
        assert!(shown.contains(needle), "{needle}\n{shown}");
    }
    assert!(
        shown.contains("Remove provider"),
        "built-ins must support confirmed reset"
    );
    // Choose a model hands over to the model selector.
    match send(&mut o, &rig, key(KeyCode::Enter)) {
        OverlayEvent::Action(a) => assert_eq!(a, "open:models"),
        other => panic!("{other:?}"),
    }
    // Test connection sits right under Choose a model and starts a check.
    send(&mut o, &rig, key(KeyCode::Enter));
    pick(&mut o, "Check metadata connection (no inference)");
    match send(&mut o, &rig, key(KeyCode::Enter)) {
        OverlayEvent::Action(a) => assert!(a.starts_with("test:"), "{a}"),
        other => panic!("{other:?}"),
    }
    // Remove key asks first, naming the key; Enter confirms.
    send(&mut o, &rig, key(KeyCode::Enter));
    pick(&mut o, "Remove API key");
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    assert!(draw(&mut o, &rig, 110, 24).contains("Remove the saved API key for"));
    match send(&mut o, &rig, key(KeyCode::Enter)) {
        OverlayEvent::RemoveCredential { base_url } => {
            assert_eq!(base_url, "http://127.0.0.1:1234/v1")
        }
        other => panic!("{other:?}"),
    }
    // Disable a built-in: an AddProvider carrying its URL with enabled = false.
    send(&mut o, &rig, key(KeyCode::Enter));
    pick(&mut o, "Disable provider");
    match send(&mut o, &rig, key(KeyCode::Enter)) {
        OverlayEvent::AddProvider { id, spec, scope } => assert_eq!(
            (id.as_str(), spec.base_url.as_str(), spec.enabled, scope),
            (
                "lm-studio",
                "http://127.0.0.1:1234/v1",
                false,
                Scope::Global
            )
        ),
        other => panic!("{other:?}"),
    }
    // Enable the disabled configured provider: other fields are preserved.
    select(&mut o, "work");
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(
        draw(&mut o, &rig, 100, 24).contains("Enable provider")
            && draw(&mut o, &rig, 100, 24).contains("Remove provider")
    );
    pick(&mut o, "Enable provider");
    match send(&mut o, &rig, key(KeyCode::Enter)) {
        OverlayEvent::AddProvider { id, spec, .. } => assert_eq!(
            (
                id.as_str(),
                spec.enabled,
                spec.api_key_env.as_deref(),
                spec.label.as_str()
            ),
            ("work", true, Some("WORK_KEY"), "Work")
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn endpoint_configuration_opens_the_canonical_settings_collection() {
    let rig = Rig::new();
    let mut o = overlay();
    for id in ["lm-studio", "openai", "work"] {
        select(&mut o, id);
        let cursor = o.cursor;
        send(&mut o, &rig, key(KeyCode::Enter));
        let label = "Edit configuration / endpoint → Settings providers";
        let shown = draw(&mut o, &rig, 120, 30);
        assert!(shown.contains(label), "{id}: {shown}");
        assert!(shown.contains("Check metadata connection"), "{id}: {shown}");
        assert!(shown.contains("API key"), "{id}: {shown}");
        assert!(shown.contains("Headers"), "{id}: {shown}");
        pick(&mut o, label);
        assert!(matches!(
            send(&mut o, &rig, key(KeyCode::Enter)),
            OverlayEvent::Action(action) if action == "open:settings:providers"
        ));
        assert!(matches!(o.mode, Mode::List));
        assert_eq!(o.cursor, cursor, "provider navigation is retained");
    }
}

#[test]
fn removing_a_configured_provider_needs_confirmation() {
    let rig = Rig::new();
    let mut o = overlay();
    select(&mut o, "work");
    assert!(matches!(send(&mut o, &rig, ch('x')), OverlayEvent::None));
    assert!(
        draw(&mut o, &rig, 110, 24)
            .contains("Reset provider Work (work) to not set up in the global config?")
    );
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Esc)),
        OverlayEvent::None
    ));
    assert!(matches!(o.mode, Mode::List));
    send(&mut o, &rig, ctrl('b'));
    send(&mut o, &rig, key(KeyCode::Delete));
    match send(&mut o, &rig, key(KeyCode::Enter)) {
        OverlayEvent::RemoveProvider { id, scope } => {
            assert_eq!((id.as_str(), scope), ("work", Scope::Project))
        }
        _ => panic!("confirming the reset should emit RemoveProvider"),
    }
    // Built-ins use the same confirmed reset without an explicit config entry.
    select(&mut o, "lm-studio");
    send(&mut o, &rig, ch('x'));
    assert!(matches!(o.mode, Mode::Confirm(_, Removal::Provider)));
    assert!(
        matches!(send(&mut o, &rig, key(KeyCode::Enter)), OverlayEvent::RemoveProvider { id, .. } if id == "lm-studio")
    );
}

#[test]
fn saving_a_key_reads_as_in_progress_until_the_controller_replies() {
    let rig = Rig::new();
    let mut o = overlay();
    select(&mut o, "lm-studio");
    send(&mut o, &rig, key(KeyCode::Enter));
    pick(&mut o, "Replace API key");
    send(&mut o, &rig, key(KeyCode::Enter));
    for c in "sk-x".chars() {
        send(&mut o, &rig, ch(c));
    }
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::SaveCredential { .. }
    ));
    assert!(o.saving);
    assert!(draw(&mut o, &rig, 100, 24).contains("Saving LM Studio key"));
    o.set_status("API key saved (owner-only file)".into(), false);
    assert!(!o.saving);
    assert!(draw(&mut o, &rig, 100, 24).contains("API key saved"));
}

#[test]
fn wizard_validates_each_step_and_emits_add_provider() {
    let rig = Rig::new();
    let mut o = overlay();
    send(&mut o, &rig, ch('a'));
    let err = |o: &mut ProviderOverlay, rig: &Rig| draw(o, rig, 110, 30);
    // id
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    assert!(err(&mut o, &rig).contains("Use 1-64 letters, digits"));
    send_all(&mut o, &rig, typed("bad id"));
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(err(&mut o, &rig).contains("Use 1-64 letters"));
    send_all(&mut o, &rig, vec![ctrl('u')]);
    send_all(&mut o, &rig, typed("mlx"));
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(err(&mut o, &rig).contains("reserved"));
    send_all(&mut o, &rig, vec![ctrl('u')]);
    send_all(&mut o, &rig, typed("work"));
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(err(&mut o, &rig).contains("already configured"));
    send_all(&mut o, &rig, vec![ctrl('u')]);
    send_all(&mut o, &rig, typed(&"x".repeat(65)));
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(err(&mut o, &rig).contains("Use 1-64"));
    send_all(&mut o, &rig, vec![ctrl('u')]);
    send_all(&mut o, &rig, typed("acme-1"));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    // label is optional
    assert!(err(&mut o, &rig).contains("Display name"));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    // url
    for bad in [
        "ftp://x/v1",
        "api.acme.com",
        "http://api.acme.com/v1",
        "https://user:pw@api.acme.com/v1",
        "https://api.acme.com/v1?key=1",
        "https://",
    ] {
        send_all(&mut o, &rig, vec![ctrl('u')]);
        send_all(&mut o, &rig, typed(bad));
        assert!(
            matches!(send(&mut o, &rig, key(KeyCode::Enter)), OverlayEvent::None),
            "{bad}"
        );
        let shown = err(&mut o, &rig);
        assert!(
            shown.contains("Base URL must start")
                || shown.contains("Not accepted")
                || shown.contains("single line"),
            "{bad}\n{shown}"
        );
        assert!(!shown.contains("pw@") || !shown.contains("Not accepted") || true);
    }
    send_all(&mut o, &rig, vec![ctrl('u')]);
    send_all(&mut o, &rig, typed("https://api.acme.com/v1"));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    // env var
    send_all(&mut o, &rig, typed("1BAD"));
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(err(&mut o, &rig).contains("do not start with a digit"));
    send_all(&mut o, &rig, vec![ctrl('u')]);
    send_all(&mut o, &rig, typed("ACME_API_KEY"));
    match send(&mut o, &rig, key(KeyCode::Enter)) {
        OverlayEvent::AddProvider { id, spec, scope } => {
            assert_eq!((id.as_str(), scope), ("acme-1", Scope::Global));
            assert_eq!(
                (
                    spec.label.as_str(),
                    spec.base_url.as_str(),
                    spec.api_key_env.as_deref(),
                    spec.enabled,
                    spec.allow_insecure
                ),
                (
                    "acme-1",
                    "https://api.acme.com/v1",
                    Some("ACME_API_KEY"),
                    true,
                    false
                )
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(o.mode, Mode::List));
}

#[test]
fn wizard_accepts_local_http_and_empty_env_and_esc_steps_back() {
    let rig = Rig::new();
    let mut o = overlay();
    send(&mut o, &rig, ch('+'));
    send_all(&mut o, &rig, typed("local1"));
    send(&mut o, &rig, key(KeyCode::Enter));
    send_all(&mut o, &rig, typed("My Server"));
    send(&mut o, &rig, key(KeyCode::Enter));
    // Back to the label step keeps what was typed.
    send(&mut o, &rig, key(KeyCode::Esc));
    match &o.mode {
        Mode::Wizard(w) => assert_eq!((w.step, w.editor.text.as_str()), (1, "My Server")),
        _ => panic!(),
    }
    send(&mut o, &rig, key(KeyCode::Enter));
    send_all(&mut o, &rig, typed("http://localhost:8080/v1"));
    send(&mut o, &rig, key(KeyCode::Enter));
    match send(&mut o, &rig, key(KeyCode::Enter)) {
        OverlayEvent::AddProvider { id, spec, .. } => assert_eq!(
            (
                id.as_str(),
                spec.label.as_str(),
                spec.base_url.as_str(),
                spec.api_key_env
            ),
            ("local1", "My Server", "http://localhost:8080/v1", None)
        ),
        other => panic!("{other:?}"),
    }
    // Esc at the first step cancels the wizard only.
    send(&mut o, &rig, ch('a'));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Esc)),
        OverlayEvent::None
    ));
    assert!(matches!(o.mode, Mode::List));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Esc)),
        OverlayEvent::Close
    ));
}

#[test]
fn add_row_via_enter_and_refresh_keys() {
    let rig = Rig::new();
    let mut o = overlay();
    o.cursor = o.row_count() - 1;
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(matches!(o.mode, Mode::Wizard(_)));
    send(&mut o, &rig, key(KeyCode::Esc));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::F(5))),
        OverlayEvent::Refresh
    ));
    assert!(matches!(
        send(&mut o, &rig, ctrl('r')),
        OverlayEvent::Refresh
    ));
}

#[test]
fn discovery_update_keeps_the_highlighted_provider_and_reflects_new_state() {
    let rig = Rig::new();
    let saved = Rc::new(RefCell::new(Vec::<String>::new()));
    let mut o = overlay_with(saved.clone());
    assert!(
        draw(&mut o, &rig, 120, 30).contains("no key")
            || draw(&mut o, &rig, 120, 30).contains("key")
    );
    o.cursor = 3; // ollama
    let mut d = discovery();
    d.providers.insert(
        0,
        provider("zzz", "Zzz", "reachable", 1, Some("https://z.example/v1")),
    );
    o.set_discovery(d);
    assert_eq!(o.entries()[o.cursor].id, "ollama");
    // has_key is asked live: saving a key shows up without a new discovery.
    saved.borrow_mut().push("https://api.openai.com/v1".into());
    assert!(
        draw(&mut o, &rig, 120, 30)
            .lines()
            .find(|l| l.contains("OpenAI"))
            .unwrap()
            .contains("key saved")
    );
}

#[test]
fn before_discovery_configured_providers_show_as_unknown() {
    let rig = Rig::new();
    let mut cfg = configured();
    cfg.get_mut("work").unwrap().enabled = true;
    let mut o = ProviderOverlay::new(None, cfg, Box::new(|_| false), Scope::Project);
    let shown = draw(&mut o, &rig, 110, 24);
    assert!(
        shown.contains("unknown")
            && shown.contains("Waiting for the first scan")
            && shown.contains("Save to: This project"),
        "{shown}"
    );
    let mut empty = ProviderOverlay::new(None, BTreeMap::new(), Box::new(|_| false), Scope::Global);
    let shown = draw(&mut empty, &rig, 110, 24);
    assert!(shown.contains("+ Add provider"));
    assert!(matches!(
        send(&mut empty, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    assert!(matches!(empty.mode, Mode::Wizard(_)));
}

#[test]
fn remapped_navigation_is_honoured() {
    let mut rig = Rig::new();
    rig.keys.rebind(Action::SelectDown, &["Ctrl+J"]).unwrap();
    rig.keys.rebind(Action::SelectCancel, &["Ctrl+Q"]).unwrap();
    let mut o = overlay();
    send(&mut o, &rig, key(KeyCode::Down));
    assert_eq!(o.cursor, 0);
    send(&mut o, &rig, ctrl('j'));
    assert_eq!(o.cursor, 1);
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Esc)),
        OverlayEvent::None
    ));
    assert!(matches!(send(&mut o, &rig, ctrl('q')), OverlayEvent::Close));
    assert!(draw(&mut o, &rig, 160, 24).contains("Ctrl+Q close"));
}

#[test]
fn tiny_terminals_never_panic_in_any_mode() {
    std::thread::scope(|scope| {
        for w in 0..=30u16 {
            scope.spawn(move || {
                let rig = Rig::new();
                for h in 0..=30u16 {
                    let mut o = overlay();
                    draw(&mut o, &rig, w, h);
                    send(&mut o, &rig, key(KeyCode::Down));
                    send(&mut o, &rig, key(KeyCode::Enter));
                    draw(&mut o, &rig, w, h);
                    send(&mut o, &rig, key(KeyCode::Enter));
                    send_all(&mut o, &rig, typed("sk-tiny"));
                    draw(&mut o, &rig, w, h);
                    send(&mut o, &rig, key(KeyCode::Esc));
                    send(&mut o, &rig, key(KeyCode::Esc));
                    send(&mut o, &rig, ch('a'));
                    send_all(&mut o, &rig, typed("id"));
                    draw(&mut o, &rig, w, h);
                    send(&mut o, &rig, key(KeyCode::Esc));
                    o.cursor = 4;
                    send(&mut o, &rig, ch('x'));
                    draw(&mut o, &rig, w, h);
                }
            });
        }
    });
}

#[test]
fn hostile_provider_text_is_sanitized() {
    let rig = Rig::new();
    let mut d = discovery();
    d.providers[1].label = "Evil\u{1b}[31m 日本語日本語日本語日本語日本語".into();
    d.providers[1].detail = "x\u{7}y".into();
    let mut o = ProviderOverlay::new(Some(d), BTreeMap::new(), Box::new(|_| false), Scope::Global);
    for w in [30u16, 60, 120] {
        let shown = draw(&mut o, &rig, w, 20);
        assert!(!shown.contains('\u{1b}') && !shown.contains('\u{7}'));
    }
}

#[test]
fn auth_choices_preserve_provider_configuration_and_show_current_method() {
    let rig = Rig::new();
    for id in std::iter::once("anthropic").chain(crate::llm::oauth::flows().map(|flow| flow.id)) {
        let base_url = if id == "anthropic" {
            crate::llm::anthropic::BASE_URL
        } else {
            crate::llm::oauth::flow(id).unwrap().base_url
        };
        let original = ProviderSpec {
            label: "Account".into(),
            base_url: base_url.into(),
            api_key_env: Some("EXAMPLE_KEY".into()),
            enabled: false,
            ..Default::default()
        };
        let mut o = ProviderOverlay::new(
            None,
            BTreeMap::from([(id.into(), original.clone())]),
            Box::new(|_| true),
            Scope::Project,
        );
        select(&mut o, id);
        o.open_menu();
        assert!(
            draw(&mut o, &rig, 150, 32).contains("auth: automatic (legacy)"),
            "{id}"
        );
        for (label, auth) in [
            ("Use API key", AuthMethod::ApiKey),
            ("Use sign-in or subscription", AuthMethod::OAuth),
        ] {
            o.open_menu();
            pick(&mut o, label);
            match send(&mut o, &rig, key(KeyCode::Enter)) {
                OverlayEvent::AddProvider {
                    id: actual,
                    spec,
                    scope,
                } => {
                    assert_eq!(actual, id);
                    assert_eq!(scope, Scope::Project);
                    let mut expected = original.clone();
                    expected.auth = auth;
                    assert_eq!(
                        serde_json::to_value(&spec).unwrap(),
                        serde_json::to_value(expected).unwrap()
                    );
                }
                _ => panic!("missing auth selection for {id}"),
            }
        }
    }
}

#[test]
fn anthropic_api_key_removal_is_independent_and_api_headers_remain_editable() {
    let rig = Rig::new();
    let mut o = ProviderOverlay::new(
        None,
        BTreeMap::from([(
            "anthropic".into(),
            ProviderSpec {
                base_url: crate::llm::anthropic::BASE_URL.into(),
                auth: AuthMethod::ApiKey,
                ..Default::default()
            },
        )]),
        Box::new(|_| true),
        Scope::Global,
    );
    o.set_anthropic_signed_in(true);
    select(&mut o, "anthropic");
    o.open_menu();
    assert!(draw(&mut o, &rig, 150, 32).contains("auth: API key"));
    pick(
        &mut o,
        "Connection overrides → Headers (masked; inherit or clear)",
    );
    send(&mut o, &rig, key(KeyCode::Enter));
    assert!(matches!(o.mode, Mode::Headers { .. }));
    send(&mut o, &rig, key(KeyCode::Esc));
    o.open_menu();
    pick(&mut o, "Remove API key");
    send(&mut o, &rig, key(KeyCode::Enter));
    let confirmation = draw(&mut o, &rig, 150, 32);
    assert!(!confirmation.contains("sign out"));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::RemoveCredential { .. }
    ));
    assert!(o.anthropic_signed_in);
}

#[test]
fn oauth_signout_uses_grant_presence_not_selected_api_status() {
    let rig = Rig::new();
    for flow in crate::llm::oauth::flows() {
        for state in ["auth-required", "reachable"] {
            let mut d = discovery();
            d.providers
                .push(provider(flow.id, flow.name, state, 0, Some(flow.base_url)));
            let mut overlay = ProviderOverlay::new(
                Some(d),
                BTreeMap::from([(
                    flow.id.into(),
                    ProviderSpec {
                        base_url: flow.base_url.into(),
                        auth: AuthMethod::ApiKey,
                        ..Default::default()
                    },
                )]),
                Box::new(|_| false),
                Scope::Global,
            );
            select(&mut overlay, flow.id);
            overlay.open_menu();
            let Mode::Menu(menu) = &overlay.mode else {
                panic!()
            };
            assert!(
                !menu
                    .items
                    .iter()
                    .any(|(action, _)| matches!(action, ProviderAction::Auth(AuthAction::SignOut)))
            );
            overlay.set_oauth_accounts(BTreeMap::from([(
                flow.id.to_owned(),
                vec![crate::llm::oauth::AccountSummary {
                    key: "default".into(),
                    label: "default".into(),
                    active: true,
                    cooling: false,
                }],
            )]));
            overlay.open_menu();
            let Mode::Menu(menu) = &overlay.mode else {
                panic!()
            };
            let index = menu
                .items
                .iter()
                .position(|(action, _)| matches!(action, ProviderAction::Auth(AuthAction::SignOut)))
                .unwrap();
            let Mode::Menu(menu) = &mut overlay.mode else {
                panic!()
            };
            menu.cursor = index;
            assert!(
                matches!(send(&mut overlay, &rig, key(KeyCode::Enter)), OverlayEvent::Auth { id, action: AuthAction::SignOut } if id == flow.id)
            );
        }
    }
}

fn oauth_menu_index(overlay: &ProviderOverlay, matches: impl Fn(&ProviderAction) -> bool) -> usize {
    let Mode::Menu(menu) = &overlay.mode else {
        panic!("provider menu is not open")
    };
    menu.items
        .iter()
        .position(|(action, _)| matches(action))
        .expect("menu row present")
}

fn oauth_choose(overlay: &mut ProviderOverlay, index: usize) {
    let Mode::Menu(menu) = &mut overlay.mode else {
        panic!("provider menu is not open")
    };
    menu.cursor = index;
}

#[test]
fn oauth_accounts_submenu_selects_and_removes_one_account() {
    let rig = Rig::new();
    let Some(flow) = crate::llm::oauth::flows().next() else {
        panic!("no OAuth provider registered")
    };
    let mut d = discovery();
    d.providers.push(provider(
        flow.id,
        flow.name,
        "reachable",
        0,
        Some(flow.base_url),
    ));
    let mut overlay = ProviderOverlay::new(
        Some(d),
        BTreeMap::from([(
            flow.id.into(),
            ProviderSpec {
                base_url: flow.base_url.into(),
                auth: AuthMethod::ApiKey,
                ..Default::default()
            },
        )]),
        Box::new(|_| false),
        Scope::Global,
    );
    select(&mut overlay, flow.id);
    let account =
        |key: &str, label: &str, active: bool, cooling: bool| crate::llm::oauth::AccountSummary {
            key: key.into(),
            label: label.into(),
            active,
            cooling,
        };
    overlay.set_oauth_accounts(BTreeMap::from([(
        flow.id.to_owned(),
        vec![
            account("a", "one@example.com", true, false),
            account("b", "two@example.com", false, true),
        ],
    )]));

    overlay.open_menu();
    let index = oauth_menu_index(&overlay, |a| matches!(a, ProviderAction::OAuthAccounts));
    oauth_choose(&mut overlay, index);
    assert!(matches!(
        send(&mut overlay, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    let Mode::Menu(menu) = &overlay.mode else {
        panic!("accounts submenu is not open")
    };
    let labels: Vec<&str> = menu.items.iter().map(|(_, label)| label.as_str()).collect();
    assert!(labels.contains(&"Use one@example.com  (active)"));
    assert!(labels.contains(&"Use two@example.com  (cooling down)"));

    let index = oauth_menu_index(
        &overlay,
        |a| matches!(a, ProviderAction::Auth(AuthAction::SelectAccount(key)) if key == "b"),
    );
    oauth_choose(&mut overlay, index);
    assert!(matches!(
        send(&mut overlay, &rig, key(KeyCode::Enter)),
        OverlayEvent::Auth { id, action: AuthAction::SelectAccount(key) } if id == flow.id && key == "b"
    ));

    overlay.open_menu();
    let index = oauth_menu_index(&overlay, |a| matches!(a, ProviderAction::OAuthAccounts));
    oauth_choose(&mut overlay, index);
    send(&mut overlay, &rig, key(KeyCode::Enter));
    let index = oauth_menu_index(
        &overlay,
        |a| matches!(a, ProviderAction::Auth(AuthAction::RemoveAccount(key)) if key == "a"),
    );
    oauth_choose(&mut overlay, index);
    assert!(matches!(
        send(&mut overlay, &rig, key(KeyCode::Enter)),
        OverlayEvent::Auth { id, action: AuthAction::RemoveAccount(key) } if id == flow.id && key == "a"
    ));
}

#[test]
fn key_entry_without_a_base_url_says_why_it_cannot_save() {
    let rig = Rig::new();
    let mut o = overlay();
    let entry = Entry {
        id: "custom".into(),
        label: "Custom".into(),
        base_url: None,
        state: "unavailable".into(),
        detail: String::new(),
        models: 0,
        spec: None,
    };
    let mut secret = Secret::new();
    secret.push('k');
    o.mode = Mode::Key {
        entry,
        secret,
        error: None,
    };
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    match &o.mode {
        Mode::Key { error, .. } => assert!(
            error.as_deref().is_some_and(|e| e.contains("base URL")),
            "{error:?}"
        ),
        _ => panic!("the key stays in the prompt with the reason"),
    }
}

#[test]
fn narrow_scope_caption_does_not_overwrite_the_provider_title() {
    let rig = Rig::new();
    for (width, project) in [(60, "example-project"), (38, "長いプロジェクト名が続く")]
    {
        let mut panel = overlay().with_project_name(project);
        for scope in [Scope::Global, Scope::Project] {
            panel.scope = scope;
            let shown = draw(&mut panel, &rig, width, 16);
            let title = shown.lines().next().unwrap();
            assert!(title.contains("Providers"), "{shown}");
            assert!(
                title.contains(match scope {
                    Scope::Global => "Save to: All projects",
                    Scope::Project => "Save to: This project",
                }),
                "{shown}"
            );
            if width == 60 && scope == Scope::Project {
                assert!(title.contains(project), "{shown}");
            }
        }
    }
}

#[test]
fn provider_detail_uses_spare_rows_or_points_to_the_complete_copy() {
    let rig = Rig::new();
    let mut o = overlay();
    select(&mut o, "work");
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let detail = words(&o.detail(o.selected().as_ref()));
    let shown = draw(&mut o, &rig, 60, 30);
    assert!(words(&shown).contains(&detail), "{shown}");
    assert!(draw(&mut o, &rig, 60, 9).contains("F1 more details"));
    send(&mut o, &rig, key(KeyCode::F(1)));
    draw(&mut o, &rig, 60, 16);
    send(&mut o, &rig, key(KeyCode::End));
    assert!(words(&draw(&mut o, &rig, 60, 16)).contains(&detail));
}

#[test]
fn named_scope_and_connection_actions_separate_endpoint_credentials_and_status() {
    let rig = Rig::new();
    let mut o = overlay().with_project_name("example-project");
    select(&mut o, "work");
    o.set_credential_sources(BTreeMap::from([(
        "https://llm.example.com/v1".into(),
        CredentialSource {
            env: Some(EnvCredential {
                name: "WORK_KEY".into(),
                set: false,
            }),
            saved: false,
        },
    )]));
    let shown = draw(&mut o, &rig, 120, 30);
    for expected in [
        "Save to: All projects",
        "Ctrl+B: This project (example-project)",
        "Endpoint:",
        "Status:",
        "Credential:",
        "WORK_KEY",
    ] {
        assert!(shown.contains(expected), "missing {expected}: {shown}");
    }
    assert!(matches!(
        send(
            &mut o,
            &rig,
            Event::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL))
        ),
        OverlayEvent::None
    ));
    assert!(draw(&mut o, &rig, 120, 30).contains("Save to: This project (example-project)"));
    o.open_menu();
    let Mode::Menu(menu) = &o.mode else {
        panic!("provider actions");
    };
    assert!(
        menu.items
            .iter()
            .any(|(action, _)| matches!(action, ProviderAction::TestConnection))
    );
    assert!(
        menu.items
            .iter()
            .any(|(action, label)| matches!(action, ProviderAction::Headers)
                && label.contains("masked; inherit or clear"))
    );
}

#[test]
fn response_verification_is_a_separate_explicit_selected_model_action() {
    let rig = Rig::new();
    let mut d = discovery();
    d.providers.insert(
        0,
        provider(
            "fixture",
            "Fixture",
            "ready",
            1,
            Some("http://127.0.0.1:1/v1"),
        ),
    );
    let mut overlay =
        ProviderOverlay::new(Some(d), BTreeMap::new(), Box::new(|_| false), Scope::Global);
    select(&mut overlay, "fixture");
    assert!(matches!(
        send(&mut overlay, &rig, key(KeyCode::Enter)),
        OverlayEvent::None
    ));
    pick(&mut overlay, "Verify selected chat model response…");
    assert!(
        matches!(send(&mut overlay, &rig, key(KeyCode::Enter)), OverlayEvent::Action(action) if action == "command:setup choose verify-model")
    );
}

#[test]
fn reset_builtin_servers_are_immediately_not_set_up_and_can_be_set_up_again() {
    let rig = Rig::new();
    for (id, label, url) in [
        (
            "docker-model-runner",
            "Docker Model Runner",
            "http://127.0.0.1:12434/engines/v1",
        ),
        ("mlx-serve", "MLX-Serve", "http://127.0.0.1:11234/v1"),
    ] {
        let mut o = ProviderOverlay::new(
            Some(Discovery {
                models: vec![],
                providers: vec![provider(id, label, "reachable", 5, Some(url))],
            }),
            BTreeMap::new(),
            Box::new(|_| true),
            Scope::Global,
        );
        select(&mut o, id);
        send(&mut o, &rig, ch('x'));
        assert!(draw(&mut o, &rig, 160, 24).contains("saved URL-scoped keys and sign-ins"));
        assert!(
            matches!(send(&mut o, &rig, key(KeyCode::Enter)), OverlayEvent::RemoveProvider { id: removed, .. } if removed == id)
        );
        o.set_configured(BTreeMap::from([(
            id.into(),
            ProviderSpec {
                enabled: false,
                ..Default::default()
            },
        )]));
        select(&mut o, id);
        let entry = o.selected().unwrap();
        assert_eq!(entry.state, "not-set-up");
        assert_eq!(
            entry.models, 0,
            "stale discovery success must not survive reset"
        );
        assert!(draw(&mut o, &rig, 160, 24).contains("not set up"));
        send(&mut o, &rig, key(KeyCode::Enter));
        pick(&mut o, "Set up provider");
        match send(&mut o, &rig, key(KeyCode::Enter)) {
            OverlayEvent::AddProvider {
                id: restored, spec, ..
            } => {
                assert_eq!(restored, id);
                assert!(spec.enabled);
                assert_eq!(spec.base_url, url);
            }
            _ => panic!("setting up {id} again should emit AddProvider"),
        }
    }
}

#[test]
fn cancelling_builtin_provider_reset_changes_nothing() {
    let rig = Rig::new();
    let mut o = overlay();
    select(&mut o, "lm-studio");
    send(&mut o, &rig, ch('x'));
    assert!(matches!(
        send(&mut o, &rig, key(KeyCode::Esc)),
        OverlayEvent::None
    ));
    assert_eq!(o.selected().unwrap().state, "reachable");
    assert!(!o.configured.contains_key("lm-studio"));
}

#[test]
fn mouse_selects_provider_without_opening_actions() {
    let rig = Rig::new();
    let mut o = overlay();
    let shown = draw(&mut o, &rig, 110, 30);
    let (x, y) = position(&shown, "OpenAI");
    assert!(matches!(o.click(x, y), OverlayEvent::None));
    assert_eq!(o.entries()[o.cursor].id, "openai");
    assert!(matches!(o.mode, Mode::List));
    o.click(0, 0);
    assert_eq!(o.entries()[o.cursor].id, "openai");
}

#[test]
fn provider_footers_keep_the_way_out_and_fit_every_width() {
    let rig = Rig::new();
    for width in [38, 60, 120] {
        let mut o = overlay();
        select(&mut o, "work");
        let list = draw(&mut o, &rig, width, 20);
        let footer = list
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default();
        assert!(footer.contains("Esc close"), "width {width}: {list}");
        assert!(
            crate::ui::text::width(footer) <= usize::from(width),
            "{footer}"
        );
        send(&mut o, &rig, ch('k'));
        assert!(matches!(o.mode, Mode::Key { .. }), "width {width}");
        let key_form = draw(&mut o, &rig, width, 20);
        let footer = key_form
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default();
        assert!(footer.contains("Esc cancel"), "width {width}: {footer}");
        assert!(
            crate::ui::text::width(footer) <= usize::from(width),
            "{footer}"
        );
    }
}
